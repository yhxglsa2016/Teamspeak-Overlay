//! Source Arbiter 与跨源会话隔离。
//!
//! 仲裁器统一维护数据源就绪状态、活动源选择、会话标识分配与输入过滤，
//! 并将仲裁结果同步提交至 [`VoiceStateStore`]。所有时间相关判断均使用外部传入的
//! `now_ms`，不读取系统时钟，便于确定性测试全部时间边界。

pub(crate) mod collection;

use std::sync::Arc;

use thiserror::Error;

use crate::domain::{
    ChannelActivityEvent, ConnectionSource, DataSourceKind, DataSourceMode, DecimalId,
    SourceStatus, SyncState, TalkStatus, Ts3Status, Ts6Status, VoiceCollectionLayout,
    VoiceDeltaEvent, VoiceDeltaKind, VoiceSnapshot,
};
use crate::voice::{CollectionClock, MemberChange, SessionReset, StoreError, VoiceStateStore};

use super::status::{
    delta_self_talk_status, is_actual_talk, is_real_source, snapshot_self_talking, PreferredSource,
    SourceActivityInput, SourceDeltaInput, SourceInput, SourceSnapshotInput, SourceStatusUpdate,
    ACTIVE_SOURCE_HOLD_MS, SELF_TALK_WINDOW_MS,
};

/// 仲裁器错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArbiterError {
    #[error("语音状态存储不可用")]
    Store(#[from] StoreError),
}

/// 需要数据源执行完整快照重同步的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResyncReason {
    SourceActivated,
    SourceSwitched,
    MockDisabled,
    SelfChannelChanged,
    ServerTabChanged,
    Reconnected,
}

/// 仲裁器要求数据源提交完整快照的请求。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceResyncRequest {
    pub source: DataSourceKind,
    /// 新会话标识，数据源提交的快照必须携带该 `session_id`。
    pub session_id: DecimalId,
    pub reason: ResyncReason,
}

/// 会话强制重置触发场景（对应 PRD §3.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionResetTrigger {
    /// 自己切换频道。
    SelfChannelChanged,
    /// 当前服务器 Tab 切换。
    ServerTabChanged,
    /// WebSocket 或 TCP 断线重连。
    DisconnectedReconnect,
    /// 客户端断开服务器。
    ClientDisconnected,
}

/// 一次仲裁操作的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArbiterOutcome {
    pub active_source: DataSourceKind,
    pub session_id: DecimalId,
    /// 本次操作需要数据源执行的重同步请求列表。
    pub resync_requests: Vec<SourceResyncRequest>,
    /// `submit_*` / `report_self_talk` 输入是否通过校验并被接受。
    pub input_accepted: bool,
    /// 通过校验的进出频道动态事件（供调用方按需转发）。
    pub accepted_activity: Option<ChannelActivityEvent>,
}

impl ArbiterOutcome {
    fn empty(active_source: DataSourceKind, session_id: DecimalId) -> Self {
        Self {
            active_source,
            session_id,
            resync_requests: Vec::new(),
            input_accepted: false,
            accepted_activity: None,
        }
    }

    pub fn resync_request(&self) -> Option<&SourceResyncRequest> {
        self.resync_requests.first()
    }
}

#[derive(Default)]
struct SelfTalkTracker {
    ts6: Option<u64>,
    ts3: Option<u64>,
}

impl SelfTalkTracker {
    fn last(&self, source: DataSourceKind) -> Option<u64> {
        match source {
            DataSourceKind::Ts6 => self.ts6,
            DataSourceKind::Ts3 => self.ts3,
            DataSourceKind::Mock | DataSourceKind::None => None,
        }
    }

    fn record(&mut self, source: DataSourceKind, now_ms: u64) {
        match source {
            DataSourceKind::Ts6 => self.ts6 = Some(now_ms),
            DataSourceKind::Ts3 => self.ts3 = Some(now_ms),
            DataSourceKind::Mock | DataSourceKind::None => {}
        }
    }

    fn clear(&mut self, source: DataSourceKind) {
        match source {
            DataSourceKind::Ts6 => self.ts6 = None,
            DataSourceKind::Ts3 => self.ts3 = None,
            DataSourceKind::Mock | DataSourceKind::None => {}
        }
    }

    fn clear_all(&mut self) {
        self.ts6 = None;
        self.ts3 = None;
    }

    fn within_window(&self, source: DataSourceKind, now_ms: u64) -> Option<u64> {
        let last = self.last(source)?;
        (now_ms >= last && now_ms - last <= SELF_TALK_WINDOW_MS).then_some(last)
    }
}

/// 多源仲裁器。
pub struct SourceArbiter {
    store: Arc<VoiceStateStore>,
    initialized: bool,
    mode: DataSourceMode,
    default_preferred: PreferredSource,
    ts6: Ts6Status,
    ts3: Ts3Status,
    ts3_snapshot: Option<VoiceSnapshot>,
    mock_enabled: bool,
    active_source: DataSourceKind,
    session_id: DecimalId,
    session_ready: bool,
    /// 最近一次真实源活跃信息；Mock 接管期间保留，关闭后恢复仲裁使用。
    real_active_source: Option<DataSourceKind>,
    real_active_since_ms: Option<u64>,
    last_self_talk_ms: SelfTalkTracker,
    last_evaluated_ms: u64,
    collection: Option<(VoiceCollectionLayout, CollectionClock)>,
}

impl SourceArbiter {
    pub fn new(store: Arc<VoiceStateStore>) -> Self {
        let status = store.source_status().unwrap_or_default();
        let snapshot = store.snapshot().ok();
        Self {
            store,
            initialized: false,
            mode: status.mode,
            default_preferred: PreferredSource::Ts6,
            ts6: status.ts6,
            ts3: status.ts3,
            ts3_snapshot: None,
            mock_enabled: status.mock_enabled,
            active_source: status.active_source,
            session_id: snapshot
                .as_ref()
                .map_or(DecimalId(0), |snapshot| snapshot.session_id),
            session_ready: snapshot.is_some_and(|snapshot| {
                snapshot.sync_state == SyncState::Ready && snapshot.source != DataSourceKind::None
            }),
            real_active_source: None,
            real_active_since_ms: None,
            last_self_talk_ms: SelfTalkTracker::default(),
            last_evaluated_ms: 0,
            collection: None,
        }
    }

    pub fn with_options(
        store: Arc<VoiceStateStore>,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
    ) -> Self {
        let mut arbiter = Self::new(store);
        arbiter.mode = mode;
        arbiter.default_preferred = default_preferred;
        arbiter
    }

    pub fn active_source(&self) -> DataSourceKind {
        self.active_source
    }

    pub fn session_id(&self) -> DecimalId {
        self.session_id
    }

    pub fn session_ready(&self) -> bool {
        self.session_ready
    }

    pub fn default_preferred(&self) -> PreferredSource {
        self.default_preferred
    }

    pub fn status(&self) -> SourceStatus {
        self.build_status()
    }

    /// 应用启动（或重新启动仲裁器）时强制开启全新会话并清空旧状态。
    pub fn initialize(&mut self, now_ms: u64) -> Result<ArbiterOutcome, ArbiterError> {
        self.initialized = false;
        self.ensure_initialized(now_ms)?;
        self.reconcile(now_ms)
    }

    fn ensure_initialized(&mut self, now_ms: u64) -> Result<(), ArbiterError> {
        if self.initialized {
            return Ok(());
        }
        let snapshot = self
            .store
            .reset_session(SessionReset::Invalidated, now_ms)?;
        self.initialized = true;
        self.session_id = snapshot.session_id;
        self.session_ready = false;
        self.active_source = DataSourceKind::None;
        self.real_active_source = None;
        self.real_active_since_ms = None;
        self.last_self_talk_ms.clear_all();
        self.last_evaluated_ms = now_ms;
        Ok(())
    }

    fn build_status(&self) -> SourceStatus {
        let active_sources = if self.active_source == DataSourceKind::None {
            Vec::new()
        } else {
            vec![self.active_source]
        };
        SourceStatus {
            mode: self.mode,
            active_source: self.active_source,
            active_sources,
            ts6: self.ts6.clone(),
            ts3: self.ts3.clone(),
            mock_enabled: self.mock_enabled,
        }
    }

    fn push_status(&self, now: u64) -> Result<(), ArbiterError> {
        let status = self.build_status();
        if let Some((layout, clock)) = &self.collection {
            self.store
                .configure_collection(status, layout, self.default_preferred, clock, now)?;
        } else {
            self.store.update_source_status(status)?;
        }
        Ok(())
    }

    fn is_ready(&self, source: DataSourceKind) -> bool {
        match source {
            DataSourceKind::Ts6 => self.ts6.ready,
            DataSourceKind::Ts3 => self.ts3.ready,
            DataSourceKind::Mock => self.mock_enabled,
            DataSourceKind::None => false,
        }
    }

    fn accepts_source(&self, source: DataSourceKind) -> bool {
        source != DataSourceKind::None && source == self.active_source && self.is_ready(source)
    }

    fn dropped_outcome(&self) -> ArbiterOutcome {
        ArbiterOutcome::empty(self.active_source, self.session_id)
    }

    /// 应用单条数据源状态更新并重新仲裁。
    pub fn apply_status_update(
        &mut self,
        update: SourceStatusUpdate,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.apply_updates(std::slice::from_ref(&update), now_ms)
    }

    /// 原子应用多条数据源状态更新后再统一仲裁，避免双源同时就绪被顺序事件拆开。
    pub fn apply_updates(
        &mut self,
        updates: &[SourceStatusUpdate],
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        for update in updates {
            self.apply_update_in_place(update);
        }
        self.reconcile(now_ms)
    }

    fn apply_update_in_place(&mut self, update: &SourceStatusUpdate) {
        match update {
            SourceStatusUpdate::Mode(mode) => self.mode = *mode,
            SourceStatusUpdate::Ts6(status) => {
                if !status.ready {
                    self.last_self_talk_ms.clear(DataSourceKind::Ts6);
                }
                self.ts6 = status.clone();
            }
            SourceStatusUpdate::Ts3(status) => {
                if !status.ready {
                    self.last_self_talk_ms.clear(DataSourceKind::Ts3);
                    self.ts3_snapshot = None;
                }
                self.ts3 = status.clone();
            }
            SourceStatusUpdate::MockEnabled(enabled) => self.mock_enabled = *enabled,
        }
    }

    /// 在单次仲裁内原子更新数据源切换模式与默认优先源。
    pub fn apply_data_source_config(
        &mut self,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        self.mode = mode;
        self.default_preferred = default_preferred;
        self.reconcile(now_ms)
    }

    pub(crate) fn apply_voice_config(
        &mut self,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
        layout: VoiceCollectionLayout,
        clock: CollectionClock,
        now: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.collection = Some((layout, clock));
        self.apply_data_source_config(mode, default_preferred, now)
    }

    pub fn set_mode(
        &mut self,
        mode: DataSourceMode,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.apply_status_update(SourceStatusUpdate::Mode(mode), now_ms)
    }

    pub fn set_default_preferred(
        &mut self,
        default_preferred: PreferredSource,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        self.default_preferred = default_preferred;
        self.reconcile(now_ms)
    }

    pub fn update_ts6_status(
        &mut self,
        status: Ts6Status,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.apply_status_update(SourceStatusUpdate::Ts6(status), now_ms)
    }

    // Bridge v2 readiness is driven by the collection arbiter. Its lifecycle
    // must not switch or request resync on the legacy single-source path.
    pub(crate) fn set_ts3_collection_status(&mut self, status: Ts3Status) {
        self.ts3 = status;
    }

    pub fn update_ts3_status(
        &mut self,
        status: Ts3Status,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        if !status.in_server {
            self.store
                .sync_legacy_voice_baseline(ConnectionSource::Ts3, None, now_ms)?;
        } else if !status.ready {
            self.store
                .mark_legacy_voice_syncing(ConnectionSource::Ts3, now_ms)?;
        }
        self.apply_status_update(SourceStatusUpdate::Ts3(status), now_ms)
    }

    pub fn set_mock_enabled(
        &mut self,
        enabled: bool,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.apply_status_update(SourceStatusUpdate::MockEnabled(enabled), now_ms)
    }

    /// 按当前时间重新执行仲裁（用于 30 秒发言窗口与 10 秒保持期的到期判定）。
    pub fn arbitrate(&mut self, now_ms: u64) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        self.reconcile(now_ms)
    }

    /// 计算下一次仅因时间推进就需要重新仲裁的精确时间戳（毫秒）。
    ///
    /// 仅在自动模式、未被 Mock 接管且 TS6/TS3 同时就绪时返回下一次会改变活动源的
    /// 到期时刻（涵盖 `10_000ms` 保持期与含边界的 `30_000ms` 自身发言窗口）。
    pub fn next_recompute_deadline_ms(&self) -> Option<u64> {
        if self.mock_enabled
            || self.mode != DataSourceMode::Auto
            || !self.ts6.ready
            || !self.ts3.ready
        {
            return None;
        }
        let mut candidates = Vec::with_capacity(3);
        if let Some(last) = self.last_self_talk_ms.last(DataSourceKind::Ts6) {
            let expiry = last.saturating_add(SELF_TALK_WINDOW_MS).saturating_add(1);
            if expiry > self.last_evaluated_ms {
                candidates.push(expiry);
            }
        }
        if let Some(last) = self.last_self_talk_ms.last(DataSourceKind::Ts3) {
            let expiry = last.saturating_add(SELF_TALK_WINDOW_MS).saturating_add(1);
            if expiry > self.last_evaluated_ms {
                candidates.push(expiry);
            }
        }
        if let (Some(active), Some(since)) = (self.real_active_source, self.real_active_since_ms) {
            if is_real_source(active) && self.is_ready(active) {
                let expiry = since.saturating_add(ACTIVE_SOURCE_HOLD_MS);
                if expiry > self.last_evaluated_ms {
                    candidates.push(expiry);
                }
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        candidates
            .into_iter()
            .find(|&deadline| self.decide_both_ready(deadline) != self.active_source)
    }

    fn decide_active(&self, now_ms: u64) -> DataSourceKind {
        if self.mock_enabled {
            return DataSourceKind::Mock;
        }
        match self.mode {
            DataSourceMode::Ts6 => {
                if self.ts6.ready {
                    DataSourceKind::Ts6
                } else {
                    DataSourceKind::None
                }
            }
            DataSourceMode::Ts3 => {
                if self.ts3.ready {
                    DataSourceKind::Ts3
                } else {
                    DataSourceKind::None
                }
            }
            DataSourceMode::Auto => match (self.ts6.ready, self.ts3.ready) {
                (false, false) => DataSourceKind::None,
                (true, false) => DataSourceKind::Ts6,
                (false, true) => DataSourceKind::Ts3,
                (true, true) => self.decide_both_ready(now_ms),
            },
        }
    }

    fn decide_both_ready(&self, now_ms: u64) -> DataSourceKind {
        // 1. 自己最近 30 秒内实际发言的数据源优先，两端均有效时取最近一次发言更晚者。
        let ts6_talk = self
            .last_self_talk_ms
            .within_window(DataSourceKind::Ts6, now_ms);
        let ts3_talk = self
            .last_self_talk_ms
            .within_window(DataSourceKind::Ts3, now_ms);
        match (ts6_talk, ts3_talk) {
            (Some(ts6_ms), Some(ts3_ms)) => {
                if ts6_ms > ts3_ms {
                    return DataSourceKind::Ts6;
                }
                if ts3_ms > ts6_ms {
                    return DataSourceKind::Ts3;
                }
            }
            (Some(_), None) => return DataSourceKind::Ts6,
            (None, Some(_)) => return DataSourceKind::Ts3,
            (None, None) => {}
        }

        // 2. 当前仍然有效的活动数据源（最短保持 10 秒，达到边界后解除保持）。
        if let Some(active) = self.real_active_source {
            if is_real_source(active)
                && self.is_ready(active)
                && self
                    .real_active_since_ms
                    .is_some_and(|since| now_ms >= since && now_ms - since < ACTIVE_SOURCE_HOLD_MS)
            {
                return active;
            }
        }

        // 3. 设置页配置的默认优先源。
        self.default_preferred.as_kind()
    }

    fn reconcile(&mut self, now_ms: u64) -> Result<ArbiterOutcome, ArbiterError> {
        self.last_evaluated_ms = now_ms;
        let decision = self.decide_active(now_ms);
        if decision != self.active_source {
            let previous = self.active_source;
            let reason = if previous == DataSourceKind::Mock && !self.mock_enabled {
                ResyncReason::MockDisabled
            } else if previous == DataSourceKind::None {
                ResyncReason::SourceActivated
            } else {
                ResyncReason::SourceSwitched
            };
            return self.switch_active(decision, now_ms, reason);
        }
        self.push_status(now_ms)?;
        Ok(ArbiterOutcome::empty(self.active_source, self.session_id))
    }

    fn switch_active(
        &mut self,
        new_source: DataSourceKind,
        now_ms: u64,
        reason: ResyncReason,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        let session = if new_source == DataSourceKind::None {
            self.store
                .reset_session(SessionReset::Invalidated, now_ms)?
        } else {
            self.store
                .reset_session(SessionReset::Syncing(new_source), now_ms)?
        };
        self.session_id = session.session_id;
        self.session_ready = false;
        self.active_source = new_source;
        match new_source {
            DataSourceKind::Ts6 | DataSourceKind::Ts3 => {
                self.real_active_source = Some(new_source);
                self.real_active_since_ms = Some(now_ms);
            }
            DataSourceKind::None => {
                self.real_active_source = None;
                self.real_active_since_ms = None;
            }
            DataSourceKind::Mock => {}
        }
        self.push_status(now_ms)?;
        self.restore_ts3_snapshot(now_ms)?;

        let mut resync_requests = Vec::new();
        if new_source != DataSourceKind::None {
            resync_requests.push(SourceResyncRequest {
                source: new_source,
                session_id: self.session_id,
                reason,
            });
        }
        Ok(ArbiterOutcome {
            active_source: self.active_source,
            session_id: self.session_id,
            resync_requests,
            input_accepted: false,
            accepted_activity: None,
        })
    }

    /// TS3 持续同步，即使手动指定了另一数据源或 Mock 正在接管。
    pub(crate) fn accept_ts3_snapshot(
        &mut self,
        status: Ts3Status,
        snapshot: VoiceSnapshot,
        reset: Option<ResyncReason>,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if reset.is_some() {
            self.last_self_talk_ms.clear(DataSourceKind::Ts3);
        }
        let previous_self = self
            .ts3_snapshot
            .as_ref()
            .and_then(|previous| previous.members.iter().find(|member| member.is_self));
        let new_self_talk = snapshot.members.iter().any(|member| {
            member.is_self
                && is_actual_talk(member.talk_status)
                && (reset.is_some()
                    || previous_self.is_none_or(|old| {
                        old.id != member.id
                            || !is_actual_talk(old.talk_status)
                            || member
                                .talk_started_at_ms
                                .zip(old.talk_started_at_ms)
                                .is_some_and(|(new, previous)| new > previous)
                    }))
        });
        if new_self_talk {
            self.last_self_talk_ms.record(DataSourceKind::Ts3, now_ms);
        }
        if self.collection.is_some() {
            self.store.sync_legacy_voice_baseline(
                ConnectionSource::Ts3,
                Some(snapshot.clone()),
                now_ms,
            )?;
        }
        self.ts3_snapshot = Some(snapshot);
        self.ts3 = status;
        let previous_session = self.session_id;
        let outcome = self.reconcile(now_ms)?;
        if self.session_id == previous_session {
            if let Some(reason) = reset.filter(|_| self.active_source == DataSourceKind::Ts3) {
                return self.rebuild_active_session(DataSourceKind::Ts3, reason, now_ms);
            }
            self.restore_ts3_snapshot(now_ms)?;
        }
        Ok(outcome)
    }

    pub(crate) fn mark_ts3_synchronizing(
        &mut self,
        status: Ts3Status,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        // 分片同步可能沿用原语音会话。缓存仅用于比较发言轮次，TS3 未就绪时不会参与仲裁。
        self.store
            .mark_legacy_voice_syncing(ConnectionSource::Ts3, now_ms)?;
        self.ts3 = status;
        self.reconcile(now_ms)
    }

    fn restore_ts3_snapshot(&mut self, now_ms: u64) -> Result<(), ArbiterError> {
        if self.active_source == DataSourceKind::Ts3 {
            if let Some(mut snapshot) = self.ts3_snapshot.clone() {
                snapshot.session_id = self.session_id;
                if let Some(stored) = self.store.replace_snapshot(snapshot)? {
                    self.session_ready = stored.sync_state == SyncState::Ready;
                }
                self.last_evaluated_ms = self.last_evaluated_ms.max(now_ms);
            }
        }
        Ok(())
    }

    pub(crate) fn accept_ts3_delta(
        &mut self,
        mut delta: VoiceDeltaEvent,
        reason: Option<String>,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        let Some(snapshot) = &mut self.ts3_snapshot else {
            return Ok(self.dropped_outcome());
        };
        let index = snapshot
            .members
            .iter()
            .position(|member| member.id == delta.member_id);
        let mut self_talk = None;
        match (delta.kind, index) {
            (VoiceDeltaKind::MemberJoined, None) => {
                let Some(member) = &delta.member else {
                    return Ok(self.dropped_outcome());
                };
                snapshot.members.push(member.clone());
            }
            (VoiceDeltaKind::MemberLeft, Some(index)) if !snapshot.members[index].is_self => {
                snapshot.members.remove(index);
            }
            (VoiceDeltaKind::TalkChanged | VoiceDeltaKind::MemberUpdated, Some(index)) => {
                let Some(patch) = &delta.patch else {
                    return Ok(self.dropped_outcome());
                };
                let member = &mut snapshot.members[index];
                if member.is_self {
                    self_talk = patch.talk_status.filter(|status| is_actual_talk(*status));
                }
                patch.clone().apply(member);
            }
            _ => return Ok(self.dropped_outcome()),
        }
        snapshot.updated_at_ms = now_ms;
        if let Some(change) = legacy_member_change(&delta, reason.as_deref()) {
            self.store
                .apply_legacy_voice_change(ConnectionSource::Ts3, change, now_ms)?;
        }
        if let Some(status) = self_talk {
            let outcome = self.report_self_talk(DataSourceKind::Ts3, status, now_ms)?;
            if !outcome.resync_requests.is_empty() {
                // 抢占时新会话已从包含此次发言的缓存快照恢复。
                return Ok(outcome);
            }
        }
        delta.session_id = self.session_id;
        let mut input = SourceDeltaInput::new(DataSourceKind::Ts3, delta);
        if let Some(reason) = reason {
            input = input.with_reason(reason);
        }
        self.submit_delta(input, now_ms)
    }

    /// 提交数据源完整快照。
    ///
    /// 仅接受当前活动源、当前会话标识且源类型一致的快照；其余一律丢弃。
    pub fn submit_snapshot(
        &mut self,
        input: SourceSnapshotInput,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if !self.accepts_source(input.source)
            || input.snapshot.session_id != self.session_id
            || input.snapshot.source != input.source
            || input.snapshot.sync_state == SyncState::Invalidated
        {
            return Ok(self.dropped_outcome());
        }
        let Some(stored) = self.store.replace_snapshot(input.snapshot)? else {
            return Ok(self.dropped_outcome());
        };
        self.session_ready = stored.sync_state == SyncState::Ready;
        if input.source == DataSourceKind::Mock && self.collection.is_some() {
            self.store.sync_legacy_voice_baseline(
                ConnectionSource::Mock,
                Some(stored.clone()),
                now_ms,
            )?;
        }
        if self.session_ready && is_real_source(input.source) && snapshot_self_talking(&stored) {
            self.last_self_talk_ms.record(input.source, now_ms);
            self.last_evaluated_ms = self.last_evaluated_ms.max(now_ms);
        }
        let mut outcome = ArbiterOutcome::empty(self.active_source, self.session_id);
        outcome.input_accepted = true;
        Ok(outcome)
    }

    /// 提交数据源增量事件。
    ///
    /// 仅在活动源就绪且会话已完成完整同步后接受，并校验源与会话标识。
    pub fn submit_delta(
        &mut self,
        input: SourceDeltaInput,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if !self.accepts_source(input.source)
            || !self.session_ready
            || input.delta.session_id != self.session_id
        {
            return Ok(self.dropped_outcome());
        }

        let current = self.store.snapshot()?;
        let Some(change) = legacy_member_change(&input.delta, input.reason.as_deref()) else {
            return Ok(self.dropped_outcome());
        };
        let mock_change = (input.source == DataSourceKind::Mock).then(|| change.clone());

        let self_talk = delta_self_talk_status(&input.delta, Some(&current));
        if self
            .store
            .apply_delta(self.session_id, change, now_ms)?
            .is_none()
        {
            return Ok(self.dropped_outcome());
        }
        if let Some(change) = mock_change {
            self.store
                .apply_legacy_voice_change(ConnectionSource::Mock, change, now_ms)?;
        }
        if let Some(status) = self_talk {
            if is_real_source(input.source) && is_actual_talk(status) {
                self.last_self_talk_ms.record(input.source, now_ms);
                self.last_evaluated_ms = self.last_evaluated_ms.max(now_ms);
            }
        }
        let mut outcome = ArbiterOutcome::empty(self.active_source, self.session_id);
        outcome.input_accepted = true;
        Ok(outcome)
    }

    /// 提交数据源进出频道动态事件。
    ///
    /// 仅接受活动源、已完成完整同步的会话；过期或跨源动态事件直接丢弃。
    pub fn submit_activity(
        &mut self,
        input: SourceActivityInput,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if !self.accepts_source(input.source)
            || !self.session_ready
            || input.activity.session_id != self.session_id
            || input.activity.source != input.source
        {
            return Ok(self.dropped_outcome());
        }
        let mut outcome = ArbiterOutcome::empty(self.active_source, self.session_id);
        outcome.input_accepted = true;
        outcome.accepted_activity = Some(input.activity);
        Ok(outcome)
    }

    /// 统一输入入口，按输入类型分派到对应提交方法。
    pub fn submit_input(
        &mut self,
        input: SourceInput,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        match input {
            SourceInput::Snapshot(input) => self.submit_snapshot(input, now_ms),
            SourceInput::Delta(input) => self.submit_delta(input, now_ms),
            SourceInput::Activity(input) => self.submit_activity(input, now_ms),
        }
    }

    /// 上报真实数据源“自己实际发言”状态，用于自动仲裁抢占。
    ///
    /// 该信号独立于快照/增量提交，因此非活动但已就绪的数据源也能立即触发抢占。
    pub fn report_self_talk(
        &mut self,
        source: DataSourceKind,
        status: TalkStatus,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if !is_real_source(source) || !self.is_ready(source) || !is_actual_talk(status) {
            return Ok(self.dropped_outcome());
        }
        self.last_self_talk_ms.record(source, now_ms);
        let mut outcome = self.reconcile(now_ms)?;
        outcome.input_accepted = true;
        Ok(outcome)
    }

    /// 统一会话重置入口（自己切频道 / 服务器 Tab 切换 / 断线重连 / 客户端断开）。
    pub fn notify_session_reset(
        &mut self,
        source: DataSourceKind,
        trigger: SessionResetTrigger,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.ensure_initialized(now_ms)?;
        if source == DataSourceKind::None {
            return Ok(self.dropped_outcome());
        }
        match trigger {
            SessionResetTrigger::SelfChannelChanged => {
                self.reset_source_session(source, ResyncReason::SelfChannelChanged, now_ms)
            }
            SessionResetTrigger::ServerTabChanged => {
                self.reset_source_session(source, ResyncReason::ServerTabChanged, now_ms)
            }
            SessionResetTrigger::DisconnectedReconnect => {
                self.reset_source_session(source, ResyncReason::Reconnected, now_ms)
            }
            SessionResetTrigger::ClientDisconnected => {
                self.handle_client_disconnected(source, now_ms)
            }
        }
    }

    pub fn notify_self_channel_changed(
        &mut self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.notify_session_reset(source, SessionResetTrigger::SelfChannelChanged, now_ms)
    }

    pub fn notify_server_tab_changed(
        &mut self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.notify_session_reset(source, SessionResetTrigger::ServerTabChanged, now_ms)
    }

    pub fn notify_reconnected(
        &mut self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.notify_session_reset(source, SessionResetTrigger::DisconnectedReconnect, now_ms)
    }

    pub fn notify_client_disconnected(
        &mut self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        self.notify_session_reset(source, SessionResetTrigger::ClientDisconnected, now_ms)
    }

    fn reset_source_session(
        &mut self,
        source: DataSourceKind,
        reason: ResyncReason,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        if is_real_source(source) {
            self.last_self_talk_ms.clear(source);
        }
        let force_active_reset = source == self.active_source && self.is_ready(source);
        if !force_active_reset {
            return self.reconcile(now_ms);
        }
        self.rebuild_active_session(source, reason, now_ms)
    }

    fn rebuild_active_session(
        &mut self,
        source: DataSourceKind,
        reason: ResyncReason,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        let session = self
            .store
            .reset_session(SessionReset::Syncing(source), now_ms)?;
        self.session_id = session.session_id;
        self.session_ready = false;
        self.push_status(now_ms)?;
        self.restore_ts3_snapshot(now_ms)?;
        let mut outcome = ArbiterOutcome::empty(self.active_source, self.session_id);
        outcome.resync_requests.push(SourceResyncRequest {
            source,
            session_id: self.session_id,
            reason,
        });
        Ok(outcome)
    }

    fn handle_client_disconnected(
        &mut self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<ArbiterOutcome, ArbiterError> {
        if is_real_source(source) {
            self.last_self_talk_ms.clear(source);
        }
        match source {
            DataSourceKind::Ts6 => {
                self.ts6.in_server = false;
                self.ts6.ready = false;
            }
            DataSourceKind::Ts3 => {
                self.ts3.in_server = false;
                self.ts3.ready = false;
            }
            DataSourceKind::Mock | DataSourceKind::None => {}
        }
        self.reconcile(now_ms)
    }
}

pub(crate) fn legacy_member_change(
    delta: &VoiceDeltaEvent,
    reason: Option<&str>,
) -> Option<MemberChange> {
    let reason = |fallback: &str| reason.unwrap_or(fallback).to_owned();
    let change = match delta.kind {
        VoiceDeltaKind::MemberJoined => MemberChange::Upsert {
            member: delta.member.clone()?,
            reason: reason("member_joined"),
        },
        VoiceDeltaKind::MemberLeft => MemberChange::Remove {
            member_id: delta.member_id.clone(),
            reason: reason("member_left"),
        },
        VoiceDeltaKind::TalkChanged | VoiceDeltaKind::MemberUpdated => {
            if let Some(patch) = delta.patch.clone() {
                MemberChange::Update {
                    member_id: delta.member_id.clone(),
                    patch,
                }
            } else {
                MemberChange::Upsert {
                    member: delta.member.clone()?,
                    reason: reason("member_updated"),
                }
            }
        }
    };
    Some(change)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::domain::{
        ActivityKind, ChannelActivityEvent, ChannelMember, Ts6AuthState, VoiceDeltaEvent,
        VoiceMemberPatch, VoiceSnapshot,
    };
    use crate::voice::VoiceEvent;

    #[derive(Clone, Debug)]
    enum Recorded {
        Snapshot,
        Delta,
        Activity(Box<ChannelActivityEvent>),
        Status,
    }

    struct Harness {
        store: Arc<VoiceStateStore>,
        arbiter: SourceArbiter,
        events: Arc<Mutex<Vec<Recorded>>>,
    }

    impl Harness {
        fn new(mode: DataSourceMode, pref: PreferredSource) -> Self {
            let events = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&events);
            let store = Arc::new(VoiceStateStore::new(move |event| {
                let recorded = match event {
                    VoiceEvent::Snapshot { .. } => Recorded::Snapshot,
                    VoiceEvent::Delta { .. } => Recorded::Delta,
                    VoiceEvent::Activity(activity) => {
                        Recorded::Activity(Box::new(activity.clone()))
                    }
                    VoiceEvent::SourceStatus(_) => Recorded::Status,
                };
                if let Ok(mut guard) = sink.lock() {
                    guard.push(recorded);
                }
            }));
            let mut arbiter = SourceArbiter::with_options(Arc::clone(&store), mode, pref);
            let outcome = arbiter.initialize(0).unwrap();
            assert!(outcome.resync_requests.is_empty());
            Self {
                store,
                arbiter,
                events,
            }
        }

        fn snapshot(&self) -> VoiceSnapshot {
            self.store.snapshot().unwrap()
        }

        fn status(&self) -> SourceStatus {
            self.store.source_status().unwrap()
        }

        fn activities(&self) -> Vec<ChannelActivityEvent> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    Recorded::Activity(activity) => Some((**activity).clone()),
                    _ => None,
                })
                .collect()
        }

        fn submit_ready_snapshot(
            &mut self,
            source: DataSourceKind,
            session_id: DecimalId,
            channel_id: u64,
            members: Vec<ChannelMember>,
            now_ms: u64,
        ) -> ArbiterOutcome {
            let snapshot = snapshot(source, session_id, channel_id, members);
            self.arbiter
                .submit_snapshot(SourceSnapshotInput::new(source, snapshot), now_ms)
                .unwrap()
        }
    }

    fn ts6_ready() -> Ts6Status {
        Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            syncing: false,
            last_error: None,
        }
    }

    fn ts3_ready() -> Ts3Status {
        Ts3Status {
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            port: Some(23579),
            syncing: false,
            plugin_version: Some("1.0.0".into()),
            bridge_protocol_version: None,
            last_error: None,
        }
    }

    fn member(id: &str, nickname: &str, is_self: bool) -> ChannelMember {
        ChannelMember {
            id: id.into(),
            nickname: nickname.into(),
            is_self,
            talk_status: TalkStatus::Silent,
            input_muted: false,
            output_muted: false,
            input_hardware_disabled: false,
            away: false,
            is_recording: false,
            priority_speaker: false,
            talk_started_at_ms: None,
            last_talk_ended_at_ms: None,
            avatar_hash: None,
            avatar_url: None,
        }
    }

    fn snapshot(
        source: DataSourceKind,
        session_id: DecimalId,
        channel_id: u64,
        members: Vec<ChannelMember>,
    ) -> VoiceSnapshot {
        VoiceSnapshot {
            session_id,
            source,
            connection_id: Some(DecimalId(1)),
            self_client_id: Some(DecimalId(42)),
            sync_state: SyncState::Ready,
            revision: 0,
            server_name: Some("Test Server".into()),
            channel_id: Some(DecimalId(channel_id)),
            channel_name: Some(format!("Channel {channel_id}")),
            members,
            updated_at_ms: 0,
        }
    }

    fn delta_event(
        session_id: DecimalId,
        kind: VoiceDeltaKind,
        member_id: &str,
        timestamp_ms: u64,
    ) -> VoiceDeltaEvent {
        VoiceDeltaEvent {
            session_id,
            revision: 0,
            sequence: 0,
            kind,
            member_id: member_id.into(),
            patch: None,
            member: None,
            timestamp_ms,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            source: None,
            server_label: None,
        }
    }

    fn talk_delta(
        session_id: DecimalId,
        member_id: &str,
        status: TalkStatus,
        timestamp_ms: u64,
    ) -> VoiceDeltaEvent {
        VoiceDeltaEvent {
            patch: Some(VoiceMemberPatch {
                talk_status: Some(status),
                ..VoiceMemberPatch::default()
            }),
            ..delta_event(
                session_id,
                VoiceDeltaKind::TalkChanged,
                member_id,
                timestamp_ms,
            )
        }
    }

    fn join_delta(
        session_id: DecimalId,
        new_member: ChannelMember,
        timestamp_ms: u64,
    ) -> VoiceDeltaEvent {
        let member_id = new_member.id.clone();
        VoiceDeltaEvent {
            member: Some(new_member),
            ..delta_event(
                session_id,
                VoiceDeltaKind::MemberJoined,
                &member_id,
                timestamp_ms,
            )
        }
    }

    fn leave_delta(session_id: DecimalId, member_id: &str, timestamp_ms: u64) -> VoiceDeltaEvent {
        delta_event(
            session_id,
            VoiceDeltaKind::MemberLeft,
            member_id,
            timestamp_ms,
        )
    }

    fn activity_event(
        source: DataSourceKind,
        session_id: DecimalId,
        member_id: &str,
        kind: ActivityKind,
        timestamp_ms: u64,
    ) -> ChannelActivityEvent {
        ChannelActivityEvent {
            event_id: format!("evt-{timestamp_ms}"),
            session_id,
            source,
            kind,
            member_id: member_id.into(),
            nickname: "Guest".into(),
            reason: "test".into(),
            timestamp_ms,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            revision: None,
            sequence: None,
            server_label: None,
        }
    }

    fn ready_ts6_only(h: &mut Harness, now_ms: u64, members: Vec<ChannelMember>) -> DecimalId {
        let outcome = h.arbiter.update_ts6_status(ts6_ready(), now_ms).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        let session_id = outcome.session_id;
        let snapshot_outcome =
            h.submit_ready_snapshot(DataSourceKind::Ts6, session_id, 1, members, now_ms);
        assert!(snapshot_outcome.input_accepted);
        session_id
    }

    fn ready_ts3_only(h: &mut Harness, now_ms: u64, members: Vec<ChannelMember>) -> DecimalId {
        let outcome = h.arbiter.update_ts3_status(ts3_ready(), now_ms).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts3);
        let session_id = outcome.session_id;
        let snapshot_outcome =
            h.submit_ready_snapshot(DataSourceKind::Ts3, session_id, 1, members, now_ms);
        assert!(snapshot_outcome.input_accepted);
        session_id
    }

    /// 通过一次性批量更新让两个真实源在同一仲裁点同时就绪。
    fn ready_both(h: &mut Harness, now_ms: u64) -> ArbiterOutcome {
        h.arbiter
            .apply_updates(
                &[
                    SourceStatusUpdate::Ts6(ts6_ready()),
                    SourceStatusUpdate::Ts3(ts3_ready()),
                ],
                now_ms,
            )
            .unwrap()
    }

    #[test]
    fn startup_creates_empty_invalidated_session_and_bumps_on_restart() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let snapshot = h.snapshot();
        assert_eq!(snapshot.session_id, DecimalId(1));
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
        let status = h.status();
        assert_eq!(status.mode, DataSourceMode::Auto);
        assert_eq!(status.active_source, DataSourceKind::None);
        assert!(!status.mock_enabled);

        let outcome = h.arbiter.initialize(50).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);
        assert!(outcome.resync_requests.is_empty());
        let restarted = h.snapshot();
        assert_eq!(restarted.session_id, DecimalId(2));
        assert_eq!(restarted.sync_state, SyncState::Invalidated);
        assert!(restarted.members.is_empty());
    }

    #[test]
    fn selects_single_ready_source_and_clears_when_none_ready() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let initial_session = h.snapshot().session_id;

        let outcome = h.arbiter.update_ts6_status(ts6_ready(), 1).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        assert_eq!(outcome.resync_requests.len(), 1);
        assert_eq!(outcome.resync_requests[0].source, DataSourceKind::Ts6);
        assert_eq!(
            outcome.resync_requests[0].reason,
            ResyncReason::SourceActivated
        );
        let session = outcome.session_id;
        assert!(session > initial_session);
        let syncing = h.snapshot();
        assert_eq!(syncing.session_id, session);
        assert_eq!(syncing.source, DataSourceKind::Ts6);
        assert_eq!(syncing.sync_state, SyncState::Syncing);
        assert!(syncing.members.is_empty());
        let status = h.status();
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        assert!(status.ts6.ready);

        let accepted = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            session,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:43", "Alice", false),
            ],
            2,
        );
        assert!(accepted.input_accepted);
        assert_eq!(h.snapshot().members.len(), 2);
        assert!(h.arbiter.session_ready());

        let cleared = h
            .arbiter
            .update_ts6_status(Ts6Status::default(), 3)
            .unwrap();
        assert_eq!(cleared.active_source, DataSourceKind::None);
        assert!(cleared.resync_requests.is_empty());
        assert!(cleared.session_id > session);
        let empty = h.snapshot();
        assert_eq!(empty.session_id, cleared.session_id);
        assert_eq!(empty.source, DataSourceKind::None);
        assert_eq!(empty.sync_state, SyncState::Invalidated);
        assert!(empty.members.is_empty());
        assert_eq!(h.status().active_source, DataSourceKind::None);

        let ts3_outcome = h.arbiter.update_ts3_status(ts3_ready(), 4).unwrap();
        assert_eq!(ts3_outcome.active_source, DataSourceKind::Ts3);
        assert_eq!(ts3_outcome.resync_requests.len(), 1);
        assert_eq!(ts3_outcome.resync_requests[0].source, DataSourceKind::Ts3);
        assert!(ts3_outcome.session_id > cleared.session_id);
        h.submit_ready_snapshot(
            DataSourceKind::Ts3,
            ts3_outcome.session_id,
            2,
            vec![member("ts3:1:7", "Bob", false)],
            5,
        );
        assert_eq!(h.snapshot().members[0].id, "ts3:1:7");
    }

    #[test]
    fn only_ready_sources_participate_in_arbitration() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let ts6_not_ready = Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: false,
            ready_connection_count: 0,
            syncing: false,
            last_error: None,
        };
        let ts3_not_ready = Ts3Status {
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: true,
            ready: false,
            ready_connection_count: 0,
            port: Some(23579),
            syncing: false,
            plugin_version: Some("1.0.0".into()),
            bridge_protocol_version: None,
            last_error: None,
        };
        let outcome = h
            .arbiter
            .apply_updates(
                &[
                    SourceStatusUpdate::Ts6(ts6_not_ready),
                    SourceStatusUpdate::Ts3(ts3_not_ready),
                ],
                1,
            )
            .unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);
        assert!(outcome.resync_requests.is_empty());
        assert_eq!(h.snapshot().sync_state, SyncState::Invalidated);
        assert!(h.snapshot().members.is_empty());

        let ts6 = h.arbiter.update_ts6_status(ts6_ready(), 2).unwrap();
        assert_eq!(ts6.active_source, DataSourceKind::Ts6);
        assert_eq!(ts6.resync_requests.len(), 1);
        assert_eq!(ts6.resync_requests[0].source, DataSourceKind::Ts6);
    }

    #[test]
    fn auto_chooses_configured_default_preferred_when_both_ready_together() {
        let mut h_ts6 = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let outcome = ready_both(&mut h_ts6, 10);
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        assert_eq!(outcome.resync_requests[0].source, DataSourceKind::Ts6);
        assert_eq!(h_ts6.status().active_source, DataSourceKind::Ts6);

        let mut h_ts3 = Harness::new(DataSourceMode::Auto, PreferredSource::Ts3);
        let outcome = ready_both(&mut h_ts3, 10);
        assert_eq!(outcome.active_source, DataSourceKind::Ts3);
        assert_eq!(outcome.resync_requests[0].source, DataSourceKind::Ts3);
        assert_eq!(h_ts3.status().active_source, DataSourceKind::Ts3);
        assert_eq!(h_ts3.snapshot().source, DataSourceKind::Ts3);
    }

    #[test]
    fn manual_mode_never_falls_back_to_other_ready_source() {
        let mut h = Harness::new(DataSourceMode::Ts6, PreferredSource::Ts6);
        let outcome = h.arbiter.update_ts3_status(ts3_ready(), 1).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);
        assert!(outcome.resync_requests.is_empty());
        let snapshot = h.snapshot();
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
        assert_eq!(h.status().active_source, DataSourceKind::None);
        assert!(h.status().ts3.ready);

        let mut h_ts3 = Harness::new(DataSourceMode::Ts3, PreferredSource::Ts6);
        let outcome = h_ts3.arbiter.update_ts6_status(ts6_ready(), 1).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);
        assert!(outcome.resync_requests.is_empty());
        assert_eq!(h_ts3.snapshot().source, DataSourceKind::None);

        // 从已就绪的 TS6 切换到手动锁定 TS3，而 TS3 未就绪：清空并保持空快照。
        let mut h_switch = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        ready_ts6_only(&mut h_switch, 1, vec![member("ts6:1:42", "Self", true)]);
        let outcome = h_switch.arbiter.set_mode(DataSourceMode::Ts3, 2).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);
        assert!(outcome.resync_requests.is_empty());
        let snapshot = h_switch.snapshot();
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
        assert_eq!(h_switch.status().mode, DataSourceMode::Ts3);
        assert_eq!(h_switch.status().active_source, DataSourceKind::None);

        // 即使等待新的仲裁时点也不会回退到仍就绪的 TS6。
        let later = h_switch.arbiter.arbitrate(50_000).unwrap();
        assert_eq!(later.active_source, DataSourceKind::None);
        assert_eq!(h_switch.snapshot().members.len(), 0);
    }

    #[test]
    fn manual_mode_switches_between_locked_ready_sources() {
        let mut h = Harness::new(DataSourceMode::Ts6, PreferredSource::Ts6);
        let outcome = h
            .arbiter
            .apply_updates(
                &[
                    SourceStatusUpdate::Ts6(ts6_ready()),
                    SourceStatusUpdate::Ts3(ts3_ready()),
                ],
                1,
            )
            .unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            outcome.session_id,
            1,
            vec![member("ts6:1:42", "Self", true)],
            2,
        );

        let switched = h.arbiter.set_mode(DataSourceMode::Ts3, 3).unwrap();
        assert_eq!(switched.active_source, DataSourceKind::Ts3);
        assert_eq!(switched.resync_requests.len(), 1);
        assert_eq!(
            switched.resync_requests[0].reason,
            ResyncReason::SourceSwitched
        );
        assert!(switched.session_id > outcome.session_id);
        assert!(h.snapshot().members.is_empty());
        assert_eq!(h.status().mode, DataSourceMode::Ts3);
    }

    #[test]
    fn auto_self_talk_window_boundaries_are_inclusive_at_30_seconds() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let outcome = ready_both(&mut h, 0);
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        let ts6_session = outcome.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts6_session,
            1,
            vec![member("ts6:1:42", "Self", true)],
            0,
        );

        // TS3 上的自己发言立即抢占 TS6 的 10 秒保持。
        let preempt = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts3, TalkStatus::Talking, 0)
            .unwrap();
        assert!(preempt.input_accepted);
        assert_eq!(preempt.active_source, DataSourceKind::Ts3);
        assert_eq!(preempt.resync_requests[0].source, DataSourceKind::Ts3);
        assert!(preempt.session_id > ts6_session);
        let ts3_active_session = preempt.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts3,
            ts3_active_session,
            2,
            vec![member("ts3:1:7", "Self3", true)],
            1,
        );

        let at_29_999 = h.arbiter.arbitrate(29_999).unwrap();
        assert_eq!(at_29_999.active_source, DataSourceKind::Ts3);
        assert!(at_29_999.resync_requests.is_empty());

        let at_30_000 = h.arbiter.arbitrate(30_000).unwrap();
        assert_eq!(at_30_000.active_source, DataSourceKind::Ts3);
        assert!(at_30_000.resync_requests.is_empty());

        let at_30_001 = h.arbiter.arbitrate(30_001).unwrap();
        assert_eq!(at_30_001.active_source, DataSourceKind::Ts6);
        assert_eq!(at_30_001.resync_requests.len(), 1);
        assert_eq!(at_30_001.resync_requests[0].source, DataSourceKind::Ts6);
        assert!(at_30_001.session_id > ts3_active_session);
        assert_eq!(h.status().active_source, DataSourceKind::Ts6);
    }

    #[test]
    fn more_recent_self_talk_wins_and_whispering_counts_as_talk() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let outcome = ready_both(&mut h, 0);
        let ts6_session = outcome.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts6_session,
            1,
            vec![member("ts6:1:42", "Self", true)],
            0,
        );

        let same = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts6, TalkStatus::Talking, 1_000)
            .unwrap();
        assert!(same.input_accepted);
        assert_eq!(same.active_source, DataSourceKind::Ts6);
        assert!(same.resync_requests.is_empty());

        let whisper = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts3, TalkStatus::Whispering, 2_000)
            .unwrap();
        assert_eq!(whisper.active_source, DataSourceKind::Ts3);
        assert_eq!(whisper.resync_requests[0].source, DataSourceKind::Ts3);
        let ts3_session = whisper.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts3,
            ts3_session,
            2,
            vec![member("ts3:1:7", "Self3", true)],
            2_001,
        );

        // 更晚的 TS6 发言立即反抢，即使 TS3 刚刚成为活动源。
        let back = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts6, TalkStatus::Talking, 3_000)
            .unwrap();
        assert_eq!(back.active_source, DataSourceKind::Ts6);
        assert_eq!(back.resync_requests[0].source, DataSourceKind::Ts6);
        assert!(back.session_id > ts3_session);
    }

    #[test]
    fn active_source_hold_boundaries_are_exact() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let outcome = ready_both(&mut h, 0);
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        let ts6_session = outcome.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts6_session,
            1,
            vec![member("ts6:1:42", "Self", true)],
            0,
        );

        let preferred_change = h
            .arbiter
            .set_default_preferred(PreferredSource::Ts3, 1_000)
            .unwrap();
        assert_eq!(preferred_change.active_source, DataSourceKind::Ts6);
        assert!(preferred_change.resync_requests.is_empty());

        let at_9_999 = h.arbiter.arbitrate(9_999).unwrap();
        assert_eq!(at_9_999.active_source, DataSourceKind::Ts6);
        assert!(at_9_999.resync_requests.is_empty());

        let at_10_000 = h.arbiter.arbitrate(10_000).unwrap();
        assert_eq!(at_10_000.active_source, DataSourceKind::Ts3);
        assert_eq!(at_10_000.resync_requests.len(), 1);
        assert_eq!(at_10_000.resync_requests[0].source, DataSourceKind::Ts3);
        assert_eq!(
            at_10_000.resync_requests[0].reason,
            ResyncReason::SourceSwitched
        );
        assert!(at_10_000.session_id > ts6_session);
        assert_eq!(h.status().active_source, DataSourceKind::Ts3);
    }

    #[test]
    fn hold_is_interrupted_immediately_by_other_self_talk_or_invalidation() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let outcome = ready_both(&mut h, 0);
        let ts6_session = outcome.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts6_session,
            1,
            vec![member("ts6:1:42", "Self", true)],
            0,
        );

        let preempt = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts3, TalkStatus::Talking, 2_000)
            .unwrap();
        assert_eq!(preempt.active_source, DataSourceKind::Ts3);
        assert!(preempt.session_id > ts6_session);
        let ts3_session = preempt.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts3,
            ts3_session,
            2,
            vec![member("ts3:1:7", "Self3", true)],
            2_001,
        );

        // 当前活动源失效（就绪撤回）立即切换到仍就绪的 TS6，不受保持期阻挡。
        let invalidated = h
            .arbiter
            .update_ts3_status(Ts3Status::default(), 2_500)
            .unwrap();
        assert_eq!(invalidated.active_source, DataSourceKind::Ts6);
        assert_eq!(invalidated.resync_requests[0].source, DataSourceKind::Ts6);
        assert!(invalidated.session_id > ts3_session);

        // 唯一就绪源失效后回到空快照。
        let none = h
            .arbiter
            .update_ts6_status(Ts6Status::default(), 3_000)
            .unwrap();
        assert_eq!(none.active_source, DataSourceKind::None);
        let snapshot = h.snapshot();
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
    }

    #[test]
    fn active_source_delta_self_talk_keeps_priority_over_preferred() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts3);
        let outcome = h.arbiter.update_ts6_status(ts6_ready(), 0).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        let ts6_session = outcome.session_id;
        h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts6_session,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:43", "Alice", false),
            ],
            0,
        );

        let delta = talk_delta(ts6_session, "ts6:1:42", TalkStatus::Talking, 500);
        let accepted = h
            .arbiter
            .submit_delta(SourceDeltaInput::new(DataSourceKind::Ts6, delta), 500)
            .unwrap();
        assert!(accepted.input_accepted);
        assert_eq!(h.snapshot().members[0].talk_status, TalkStatus::Talking);

        // 两端同时就绪，默认优先源是 TS3，但 TS6 刚刚有自己真实发言，因此保持 TS6。
        let both = h.arbiter.update_ts3_status(ts3_ready(), 600).unwrap();
        assert_eq!(both.active_source, DataSourceKind::Ts6);
        assert!(both.resync_requests.is_empty());

        // 30 秒窗口过期后按默认优先源切换到 TS3。
        let before_expiry = h.arbiter.arbitrate(30_500).unwrap();
        assert_eq!(before_expiry.active_source, DataSourceKind::Ts6);
        let after_expiry = h.arbiter.arbitrate(30_501).unwrap();
        assert_eq!(after_expiry.active_source, DataSourceKind::Ts3);
        assert_eq!(after_expiry.resync_requests[0].source, DataSourceKind::Ts3);
    }

    #[test]
    fn mock_takeover_covers_auto_and_manual_modes_and_restores_with_resync() {
        for (mode, pref) in [
            (DataSourceMode::Auto, PreferredSource::Ts6),
            (DataSourceMode::Auto, PreferredSource::Ts3),
            (DataSourceMode::Ts6, PreferredSource::Ts6),
            (DataSourceMode::Ts3, PreferredSource::Ts6),
        ] {
            let mut h = Harness::new(mode, pref);
            let real_outcome = h
                .arbiter
                .apply_updates(
                    &[
                        SourceStatusUpdate::Ts6(ts6_ready()),
                        SourceStatusUpdate::Ts3(ts3_ready()),
                    ],
                    1,
                )
                .unwrap();
            let real_source = real_outcome.active_source;
            let expected_restore = if mode == DataSourceMode::Auto {
                pref.as_kind()
            } else {
                mode_source(mode)
            };
            assert_eq!(real_source, expected_restore);
            let real_session = real_outcome.session_id;
            h.submit_ready_snapshot(
                real_source,
                real_session,
                1,
                vec![
                    member(&format!("{real_source:?}:1:42"), "Self", true),
                    member(&format!("{real_source:?}:1:43"), "Real", false),
                ],
                1,
            );

            let mock_on = h.arbiter.set_mock_enabled(true, 2).unwrap();
            assert_eq!(mock_on.active_source, DataSourceKind::Mock);
            assert_eq!(mock_on.resync_requests.len(), 1);
            assert_eq!(mock_on.resync_requests[0].source, DataSourceKind::Mock);
            assert!(mock_on.session_id > real_session);
            let mock_session = mock_on.session_id;
            let syncing = h.snapshot();
            assert_eq!(syncing.source, DataSourceKind::Mock);
            assert_eq!(syncing.sync_state, SyncState::Syncing);
            assert!(syncing.members.is_empty());
            assert!(h.status().mock_enabled);
            assert_eq!(h.status().active_source, DataSourceKind::Mock);

            let mock_snapshot = h.submit_ready_snapshot(
                DataSourceKind::Mock,
                mock_session,
                99,
                vec![member("mock:1:1001", "MockUser", false)],
                3,
            );
            assert!(mock_snapshot.input_accepted);
            assert_eq!(h.snapshot().members.len(), 1);
            assert_eq!(h.snapshot().members[0].id, "mock:1:1001");

            // 过期真实源增量与动态事件在 Mock 接管期间被拦截，不污染状态。
            let stale_delta = h
                .arbiter
                .submit_delta(
                    SourceDeltaInput::new(real_source, leave_delta(real_session, "real-stale", 4)),
                    4,
                )
                .unwrap();
            assert!(!stale_delta.input_accepted);
            let stale_activity = h
                .arbiter
                .submit_activity(
                    SourceActivityInput::new(
                        real_source,
                        activity_event(
                            real_source,
                            real_session,
                            "real-stale",
                            ActivityKind::Leave,
                            4,
                        ),
                    ),
                    4,
                )
                .unwrap();
            assert!(!stale_activity.input_accepted);
            assert!(stale_activity.accepted_activity.is_none());
            assert_eq!(h.snapshot().members[0].id, "mock:1:1001");

            let mock_off = h.arbiter.set_mock_enabled(false, 5).unwrap();
            assert_eq!(mock_off.active_source, expected_restore);
            assert_eq!(mock_off.resync_requests.len(), 1);
            assert_eq!(mock_off.resync_requests[0].source, expected_restore);
            assert_eq!(
                mock_off.resync_requests[0].reason,
                ResyncReason::MockDisabled
            );
            assert!(mock_off.session_id > mock_session);
            let restored = h.snapshot();
            assert_eq!(restored.source, expected_restore);
            assert_eq!(restored.sync_state, SyncState::Syncing);
            assert!(restored.members.is_empty());
            assert!(!h.status().mock_enabled);
            assert_eq!(h.status().active_source, expected_restore);

            // 旧 Mock 增量/动态事件被拦截。
            let stale_mock_delta = h
                .arbiter
                .submit_delta(
                    SourceDeltaInput::new(
                        DataSourceKind::Mock,
                        leave_delta(mock_session, "mock:1:1001", 6),
                    ),
                    6,
                )
                .unwrap();
            assert!(!stale_mock_delta.input_accepted);
            let stale_mock_activity = h
                .arbiter
                .submit_activity(
                    SourceActivityInput::new(
                        DataSourceKind::Mock,
                        activity_event(
                            DataSourceKind::Mock,
                            mock_session,
                            "mock:1:1001",
                            ActivityKind::Leave,
                            6,
                        ),
                    ),
                    6,
                )
                .unwrap();
            assert!(!stale_mock_activity.input_accepted);

            // 旧真实源会话快照也被拦截。
            let stale_real_snapshot = h.submit_ready_snapshot(
                real_source,
                real_session,
                1,
                vec![member("stale", "Stale", false)],
                6,
            );
            assert!(!stale_real_snapshot.input_accepted);

            let fresh = h.submit_ready_snapshot(
                expected_restore,
                mock_off.session_id,
                2,
                vec![member("fresh:1:1", "Fresh", false)],
                7,
            );
            assert!(fresh.input_accepted);
            assert_eq!(h.snapshot().members.len(), 1);
            assert_eq!(h.snapshot().members[0].id, "fresh:1:1");
            assert!(h.activities().is_empty());
        }
    }

    #[test]
    fn mock_repeated_toggle_a01_leaves_no_residue() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let mut last_session = ready_ts6_only(
            &mut h,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:43", "Alice", false),
            ],
        );
        let mut previous_real_session = last_session;

        for cycle in 0..4_u64 {
            let base = 10 + cycle * 10;
            let mock_on = h.arbiter.set_mock_enabled(true, base).unwrap();
            assert_eq!(mock_on.active_source, DataSourceKind::Mock);
            assert!(mock_on.session_id > last_session);
            let mock_session = mock_on.session_id;
            assert!(h.snapshot().members.is_empty());
            let mock_outcome = h.submit_ready_snapshot(
                DataSourceKind::Mock,
                mock_session,
                100,
                vec![member(
                    &format!("mock:1:{}", 2000 + cycle),
                    "MockGuest",
                    false,
                )],
                base + 1,
            );
            assert!(mock_outcome.input_accepted);
            assert_eq!(h.snapshot().members[0].nickname, "MockGuest");

            // 过期真实源事件无法污染 Mock 会话。
            let stale_real_delta = h
                .arbiter
                .submit_delta(
                    SourceDeltaInput::new(
                        DataSourceKind::Ts6,
                        join_delta(
                            previous_real_session,
                            member("stale", "Stale", false),
                            base + 1,
                        ),
                    ),
                    base + 1,
                )
                .unwrap();
            assert!(!stale_real_delta.input_accepted);
            assert_eq!(h.snapshot().members.len(), 1);

            let mock_off = h.arbiter.set_mock_enabled(false, base + 2).unwrap();
            assert_eq!(mock_off.active_source, DataSourceKind::Ts6);
            assert_eq!(mock_off.resync_requests.len(), 1);
            assert_eq!(mock_off.resync_requests[0].source, DataSourceKind::Ts6);
            assert_eq!(
                mock_off.resync_requests[0].reason,
                ResyncReason::MockDisabled
            );
            assert!(mock_off.session_id > mock_session);
            assert!(h.snapshot().members.is_empty());
            assert_eq!(h.snapshot().source, DataSourceKind::Ts6);
            assert_eq!(h.snapshot().sync_state, SyncState::Syncing);

            // 旧 Mock 增量被拦截。
            let stale_mock_delta = h
                .arbiter
                .submit_delta(
                    SourceDeltaInput::new(
                        DataSourceKind::Mock,
                        leave_delta(mock_session, "mock:1", base + 2),
                    ),
                    base + 2,
                )
                .unwrap();
            assert!(!stale_mock_delta.input_accepted);

            let fresh_session = mock_off.session_id;
            let fresh = h.submit_ready_snapshot(
                DataSourceKind::Ts6,
                fresh_session,
                1,
                vec![
                    member("ts6:1:42", "Self", true),
                    member("ts6:1:43", "Alice", false),
                ],
                base + 3,
            );
            assert!(fresh.input_accepted);
            assert_eq!(h.snapshot().members.len(), 2);
            assert_eq!(h.snapshot().members[1].nickname, "Alice");
            assert_eq!(h.snapshot().session_id, fresh_session);
            previous_real_session = fresh_session;
            last_session = fresh_session;
        }
        assert!(h.activities().is_empty());
    }

    #[test]
    fn mock_disable_with_locked_source_unready_shows_empty_not_other_source() {
        let mut h = Harness::new(DataSourceMode::Ts6, PreferredSource::Ts6);
        let outcome = h.arbiter.update_ts3_status(ts3_ready(), 1).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::None);

        let mock_on = h.arbiter.set_mock_enabled(true, 2).unwrap();
        assert_eq!(mock_on.active_source, DataSourceKind::Mock);
        h.submit_ready_snapshot(
            DataSourceKind::Mock,
            mock_on.session_id,
            5,
            vec![member("mock:1:1", "Mock", false)],
            3,
        );

        let mock_off = h.arbiter.set_mock_enabled(false, 4).unwrap();
        assert_eq!(mock_off.active_source, DataSourceKind::None);
        assert!(mock_off.resync_requests.is_empty());
        let snapshot = h.snapshot();
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
        assert_eq!(h.status().mode, DataSourceMode::Ts6);
        assert_eq!(h.status().active_source, DataSourceKind::None);
    }

    fn mode_source(mode: DataSourceMode) -> DataSourceKind {
        match mode {
            DataSourceMode::Auto => DataSourceKind::None,
            DataSourceMode::Ts6 => DataSourceKind::Ts6,
            DataSourceMode::Ts3 => DataSourceKind::Ts3,
        }
    }

    #[test]
    fn self_channel_change_and_reconnect_reset_sessions_and_drop_stale_events() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let session = ready_ts6_only(
            &mut h,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:43", "Alice", false),
            ],
        );

        let joined = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    join_delta(session, member("ts6:1:44", "Bob", false), 2),
                )
                .with_reason("entered"),
                2,
            )
            .unwrap();
        assert!(joined.input_accepted);
        assert_eq!(h.snapshot().members.len(), 3);
        assert_eq!(h.activities().len(), 1);

        let reset = h
            .arbiter
            .notify_self_channel_changed(DataSourceKind::Ts6, 3)
            .unwrap();
        assert_eq!(reset.active_source, DataSourceKind::Ts6);
        assert_eq!(reset.resync_requests.len(), 1);
        assert_eq!(reset.resync_requests[0].source, DataSourceKind::Ts6);
        assert_eq!(
            reset.resync_requests[0].reason,
            ResyncReason::SelfChannelChanged
        );
        assert!(reset.session_id > session);
        let channel_session = reset.session_id;
        let syncing = h.snapshot();
        assert_eq!(syncing.session_id, channel_session);
        assert_eq!(syncing.sync_state, SyncState::Syncing);
        assert!(syncing.members.is_empty());

        // 旧会话的增量/快照/动态事件全部被拦截，不生成虚假动态条。
        let stale_delta = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(DataSourceKind::Ts6, leave_delta(session, "ts6:1:43", 4)),
                4,
            )
            .unwrap();
        assert!(!stale_delta.input_accepted);
        let stale_activity = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts6,
                        session,
                        "ts6:1:43",
                        ActivityKind::Leave,
                        4,
                    ),
                ),
                4,
            )
            .unwrap();
        assert!(!stale_activity.input_accepted);
        let stale_snapshot = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            session,
            1,
            vec![member("stale", "Stale", false)],
            4,
        );
        assert!(!stale_snapshot.input_accepted);
        assert_eq!(h.activities().len(), 1);
        assert!(h.snapshot().members.is_empty());

        let channel_ready = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            channel_session,
            2,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:2:50", "Carol", false),
            ],
            5,
        );
        assert!(channel_ready.input_accepted);
        assert_eq!(h.snapshot().members.len(), 2);
        assert_eq!(h.snapshot().members[1].nickname, "Carol");

        let reconnect = h
            .arbiter
            .notify_reconnected(DataSourceKind::Ts6, 6)
            .unwrap();
        assert_eq!(reconnect.resync_requests.len(), 1);
        assert_eq!(
            reconnect.resync_requests[0].reason,
            ResyncReason::Reconnected
        );
        assert!(reconnect.session_id > channel_session);
        let reconnect_session = reconnect.session_id;
        assert_eq!(h.snapshot().sync_state, SyncState::Syncing);
        assert!(h.snapshot().members.is_empty());

        let stale_after_reconnect = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    talk_delta(channel_session, "ts6:2:50", TalkStatus::Talking, 7),
                ),
                7,
            )
            .unwrap();
        assert!(!stale_after_reconnect.input_accepted);

        let recovered = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            reconnect_session,
            2,
            vec![member("ts6:2:50", "Carol", false)],
            8,
        );
        assert!(recovered.input_accepted);
        assert_eq!(h.snapshot().members.len(), 1);
        assert_eq!(h.activities().len(), 1);
    }

    #[test]
    fn server_tab_switch_t604_isolates_sessions_and_blocks_stale_events() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let session_a = ready_ts6_only(
            &mut h,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:50", "ServerA", false),
            ],
        );

        let tab_switch = h
            .arbiter
            .notify_server_tab_changed(DataSourceKind::Ts6, 2)
            .unwrap();
        assert_eq!(tab_switch.active_source, DataSourceKind::Ts6);
        assert_eq!(tab_switch.resync_requests.len(), 1);
        assert_eq!(
            tab_switch.resync_requests[0].reason,
            ResyncReason::ServerTabChanged
        );
        assert!(tab_switch.session_id > session_a);
        let session_b = tab_switch.session_id;

        // 旧服务器的增量、动态事件、快照全部被拦截。
        let stale_delta = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    join_delta(session_a, member("ts6:1:51", "ReusedId", false), 3),
                ),
                3,
            )
            .unwrap();
        assert!(!stale_delta.input_accepted);
        let stale_activity = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts6,
                        session_a,
                        "ts6:1:50",
                        ActivityKind::Leave,
                        3,
                    ),
                ),
                3,
            )
            .unwrap();
        assert!(!stale_activity.input_accepted);
        assert!(stale_activity.accepted_activity.is_none());
        let stale_snapshot = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            session_a,
            1,
            vec![member("ts6:1:50", "ServerA", false)],
            3,
        );
        assert!(!stale_snapshot.input_accepted);
        assert!(h.snapshot().members.is_empty());
        assert_eq!(h.snapshot().session_id, session_b);
        assert!(h.activities().is_empty());

        let server_b_snapshot = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            session_b,
            7,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:7:99", "ServerB", false),
            ],
            4,
        );
        assert!(server_b_snapshot.input_accepted);
        let ready = h.snapshot();
        assert_eq!(ready.channel_id, Some(DecimalId(7)));
        assert_eq!(ready.members.len(), 2);
        assert!(ready.members.iter().all(|item| item.nickname != "ServerA"));

        // 新会话内正常增量仍可进入且旧会话标识增量继续被拦截。
        let old_again = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    join_delta(session_a, member("ts6:1:50", "ServerA", false), 5),
                ),
                5,
            )
            .unwrap();
        assert!(!old_again.input_accepted);
        let new_delta = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    talk_delta(session_b, "ts6:7:99", TalkStatus::Talking, 6),
                ),
                6,
            )
            .unwrap();
        assert!(new_delta.input_accepted);
        assert_eq!(h.snapshot().members[1].talk_status, TalkStatus::Talking);
        assert!(h.activities().is_empty());
    }

    #[test]
    fn client_disconnect_clears_session_and_blocks_old_events() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let session = ready_ts6_only(
            &mut h,
            1,
            vec![
                member("ts6:1:42", "Self", true),
                member("ts6:1:43", "Alice", false),
            ],
        );

        let disconnected = h
            .arbiter
            .notify_client_disconnected(DataSourceKind::Ts6, 2)
            .unwrap();
        assert_eq!(disconnected.active_source, DataSourceKind::None);
        assert!(disconnected.resync_requests.is_empty());
        assert!(disconnected.session_id > session);
        let snapshot = h.snapshot();
        assert_eq!(snapshot.source, DataSourceKind::None);
        assert_eq!(snapshot.sync_state, SyncState::Invalidated);
        assert!(snapshot.members.is_empty());
        let status = h.status();
        assert_eq!(status.active_source, DataSourceKind::None);
        assert!(!status.ts6.in_server);
        assert!(!status.ts6.ready);

        let stale_delta = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(DataSourceKind::Ts6, leave_delta(session, "ts6:1:43", 3)),
                3,
            )
            .unwrap();
        assert!(!stale_delta.input_accepted);
        let stale_activity = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts6,
                        session,
                        "ts6:1:43",
                        ActivityKind::Leave,
                        3,
                    ),
                ),
                3,
            )
            .unwrap();
        assert!(!stale_activity.input_accepted);
        assert!(h.snapshot().members.is_empty());
        assert!(h.activities().is_empty());

        // 另一真实源随后就绪即可正常接管。
        let ts3_session = ready_ts3_only(&mut h, 4, vec![member("ts3:1:7", "Bob", false)]);
        assert_eq!(h.status().active_source, DataSourceKind::Ts3);
        assert_eq!(h.snapshot().session_id, ts3_session);
        assert_eq!(h.snapshot().members[0].nickname, "Bob");
    }

    #[test]
    fn source_switch_blocks_events_and_snapshots_from_inactive_source() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let ts6_session = ready_ts6_only(&mut h, 1, vec![member("ts6:1:42", "Self", true)]);

        let to_ts3 = h.arbiter.set_mode(DataSourceMode::Ts3, 2).unwrap();
        // TS3 尚未就绪：锁定源未就绪不放行，先保持空快照。
        assert_eq!(to_ts3.active_source, DataSourceKind::None);
        let ts3_ready_outcome = h.arbiter.update_ts3_status(ts3_ready(), 3).unwrap();
        assert_eq!(ts3_ready_outcome.active_source, DataSourceKind::Ts3);
        let ts3_session = ts3_ready_outcome.session_id;
        assert!(ts3_session > ts6_session);
        let accepted = h.submit_ready_snapshot(
            DataSourceKind::Ts3,
            ts3_session,
            2,
            vec![member("ts3:1:7", "Ts3Self", true)],
            4,
        );
        assert!(accepted.input_accepted);

        // 非活动源 TS6 的快照/增量/动态事件即使伪造当前会话标识也被拦截。
        let inactive_delta = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    join_delta(ts3_session, member("ts6:1:99", "Intruder", false), 5),
                ),
                5,
            )
            .unwrap();
        assert!(!inactive_delta.input_accepted);
        let inactive_snapshot = h.submit_ready_snapshot(
            DataSourceKind::Ts6,
            ts3_session,
            2,
            vec![member("ts6:1:99", "Intruder", false)],
            5,
        );
        assert!(!inactive_snapshot.input_accepted);
        let inactive_activity = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts6,
                        ts3_session,
                        "ts6:1:99",
                        ActivityKind::Join,
                        5,
                    ),
                ),
                5,
            )
            .unwrap();
        assert!(!inactive_activity.input_accepted);
        let inactive_input = h
            .arbiter
            .submit_input(
                SourceInput::Snapshot(SourceSnapshotInput::new(
                    DataSourceKind::Ts6,
                    snapshot(
                        DataSourceKind::Ts6,
                        ts3_session,
                        2,
                        vec![member("ts6:1:99", "Intruder", false)],
                    ),
                )),
                5,
            )
            .unwrap();
        assert!(!inactive_input.input_accepted);

        let current = h.snapshot();
        assert_eq!(current.source, DataSourceKind::Ts3);
        assert_eq!(current.members.len(), 1);
        assert_eq!(current.members[0].id, "ts3:1:7");
        assert!(h.activities().is_empty());
    }

    #[test]
    fn status_and_snapshot_stay_synchronized_with_store() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let mut ts6 = ts6_ready();
        ts6.last_error = Some("retry".into());
        let outcome = h.arbiter.update_ts6_status(ts6.clone(), 1).unwrap();
        assert_eq!(outcome.active_source, DataSourceKind::Ts6);
        assert_eq!(h.status().ts6, ts6);
        assert_eq!(h.status().active_source, DataSourceKind::Ts6);
        assert_eq!(h.snapshot().source, DataSourceKind::Ts6);
        assert_eq!(h.snapshot().session_id, outcome.session_id);
        assert_eq!(h.arbiter.status(), h.status());

        let mock = h.arbiter.set_mock_enabled(true, 2).unwrap();
        assert_eq!(mock.active_source, DataSourceKind::Mock);
        assert_eq!(h.status().active_source, DataSourceKind::Mock);
        assert_eq!(h.snapshot().source, DataSourceKind::Mock);
        assert!(h.status().mock_enabled);
        assert_eq!(h.arbiter.status(), h.status());

        let status_events = h
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event, Recorded::Status))
            .count();
        assert!(status_events >= 2);
    }

    #[test]
    fn activity_validation_and_submit_input_dispatch() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let session = ready_ts6_only(&mut h, 1, vec![member("ts6:1:42", "Self", true)]);

        let valid_activity = SourceActivityInput::new(
            DataSourceKind::Ts6,
            activity_event(
                DataSourceKind::Ts6,
                session,
                "ts6:1:43",
                ActivityKind::Join,
                2,
            ),
        );
        let accepted = h
            .arbiter
            .submit_activity(valid_activity.clone(), 2)
            .unwrap();
        assert!(accepted.input_accepted);
        assert_eq!(
            accepted.accepted_activity,
            Some(valid_activity.activity.clone())
        );
        assert_eq!(accepted.active_source, DataSourceKind::Ts6);
        assert_eq!(accepted.session_id, session);

        let stale = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts6,
                        DecimalId(session.0 - 1),
                        "ts6:1:43",
                        ActivityKind::Join,
                        2,
                    ),
                ),
                2,
            )
            .unwrap();
        assert!(!stale.input_accepted);
        assert!(stale.accepted_activity.is_none());

        let wrong_source = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts3,
                    activity_event(
                        DataSourceKind::Ts3,
                        session,
                        "ts3:1:7",
                        ActivityKind::Join,
                        2,
                    ),
                ),
                2,
            )
            .unwrap();
        assert!(!wrong_source.input_accepted);

        let mismatched_activity_source = h
            .arbiter
            .submit_activity(
                SourceActivityInput::new(
                    DataSourceKind::Ts6,
                    activity_event(
                        DataSourceKind::Ts3,
                        session,
                        "ts3:1:7",
                        ActivityKind::Join,
                        2,
                    ),
                ),
                2,
            )
            .unwrap();
        assert!(!mismatched_activity_source.input_accepted);

        // submit_input 分派：过期会话增量被拒绝，合法动态事件被接受。
        let stale_delta = leave_delta(DecimalId(session.0 - 1), "ts6:1:42", 3);
        let dispatched = h
            .arbiter
            .submit_input(
                SourceInput::Delta(SourceDeltaInput::new(DataSourceKind::Ts6, stale_delta)),
                3,
            )
            .unwrap();
        assert!(!dispatched.input_accepted);
        let dispatched_activity = h
            .arbiter
            .submit_input(SourceInput::Activity(valid_activity), 3)
            .unwrap();
        assert!(dispatched_activity.input_accepted);
    }

    #[test]
    fn invalid_transition_inputs_are_dropped_without_panicking() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts6);
        let session = ready_ts6_only(&mut h, 1, vec![member("ts6:1:42", "Self", true)]);

        // 缺少 member 的 MemberJoined 被拒绝。
        let bad_join = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    delta_event(session, VoiceDeltaKind::MemberJoined, "x", 2),
                ),
                2,
            )
            .unwrap();
        assert!(!bad_join.input_accepted);

        // 缺少 patch 与 member 的 MemberUpdated 被拒绝。
        let bad_update = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    delta_event(session, VoiceDeltaKind::MemberUpdated, "ts6:1:42", 2),
                ),
                2,
            )
            .unwrap();
        assert!(!bad_update.input_accepted);

        // 未知成员离开由 Store 返回 None，不污染状态。
        let unknown_leave = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(DataSourceKind::Ts6, leave_delta(session, "ts6:1:404", 2)),
                2,
            )
            .unwrap();
        assert!(!unknown_leave.input_accepted);

        // 重同步期间提交增量被拒绝。
        let reset = h
            .arbiter
            .notify_reconnected(DataSourceKind::Ts6, 3)
            .unwrap();
        let during_sync = h
            .arbiter
            .submit_delta(
                SourceDeltaInput::new(
                    DataSourceKind::Ts6,
                    talk_delta(reset.session_id, "ts6:1:42", TalkStatus::Talking, 4),
                ),
                4,
            )
            .unwrap();
        assert!(!during_sync.input_accepted);
        assert!(h.snapshot().members.is_empty());
        assert_eq!(h.snapshot().sync_state, SyncState::Syncing);
    }

    #[test]
    fn p107_disconnect_ready_false_clears_last_self_talk_and_deadline_matches_boundaries() {
        let mut h = Harness::new(DataSourceMode::Auto, PreferredSource::Ts3);
        let ts3 = Ts3Status {
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            port: Some(23579),
            syncing: false,
            plugin_version: Some("1.0.0".into()),
            bridge_protocol_version: None,
            last_error: None,
        };
        h.arbiter.update_ts3_status(ts3, 1_000).unwrap();
        h.arbiter.update_ts6_status(ts6_ready(), 1_000).unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts3);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), None);

        // TS6 自身发言抢占后，下一次到期时刻为 2_000 + 30_000 + 1 = 32_001ms。
        let outcome = h
            .arbiter
            .report_self_talk(DataSourceKind::Ts6, TalkStatus::Talking, 2_000)
            .unwrap();
        assert!(outcome.input_accepted);
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts6);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), Some(32_001));

        // TS6 普通断线（ready = false）立即清空 last_self_talk_ms。
        h.arbiter
            .update_ts6_status(
                Ts6Status {
                    auth_state: Ts6AuthState::Disconnected,
                    in_server: false,
                    ready: false,
                    ready_connection_count: 0,
                    syncing: false,
                    last_error: None,
                },
                3_000,
            )
            .unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts3);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), None);

        // 短时间重连（仍在原 30s 内），旧发言历史已被清空，不应抢占 TS3。
        h.arbiter.update_ts6_status(ts6_ready(), 4_000).unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts3);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), None);

        // 修改 default_preferred 为 TS6：保持期截止 3_000 + 10_000 = 13_000ms。
        h.arbiter
            .set_default_preferred(PreferredSource::Ts6, 5_000)
            .unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts3);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), Some(13_000));
        h.arbiter.arbitrate(12_999).unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts3);
        h.arbiter.arbitrate(13_000).unwrap();
        assert_eq!(h.arbiter.active_source(), DataSourceKind::Ts6);
        assert_eq!(h.arbiter.next_recompute_deadline_ms(), None);
    }
}
