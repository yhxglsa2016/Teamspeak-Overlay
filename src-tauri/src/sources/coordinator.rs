//! 多数据源统一协调器。
//!
//! 将 TS6 运行时、Mock 引擎与配置变更统一收口到同一个 [`SourceArbiter`]：
//! 所有状态更新、快照/增量提交与会话重置都在同一把互斥锁内串行完成，
//! 仲裁器产生的真实源重同步请求通过非阻塞回调转发给对应适配器，
//! 回调内部禁止再次进入本协调器，避免锁反转与死锁。

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tokio::{sync::watch, task::JoinHandle};

#[cfg(test)]
use crate::domain::ConnectionSource;
use crate::domain::{
    DataSourceKind, DataSourceMode, DecimalId, MultiServerLayout, SourceStatus, TalkStatus,
    Ts3Status, Ts6Status, VoiceCollectionGroup, VoiceCollectionLayout, VoiceDeltaEvent,
    VoiceSnapshot,
};
use crate::sources::arbiter::{
    ArbiterError, ArbiterOutcome, ResyncReason, SessionResetTrigger, SourceArbiter,
    SourceResyncRequest,
};
use crate::sources::status::{PreferredSource, SourceDeltaInput, SourceSnapshotInput};
use crate::voice::{
    ActivityDelivery, CollectionClock, ConnectionChange, ConnectionSnapshotInput, StoreError,
    Ts3ConnectionUpdate, VoiceStateStore,
};

const DEADLINE_TIMER_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const DEADLINE_TIMER_ABORT_JOIN_TIMEOUT: Duration = Duration::from_millis(50);

type ResyncHandler = Arc<dyn Fn(SourceResyncRequest) + Send + Sync>;
type Clock = CollectionClock;

struct CoordinatorInner {
    collection_configured: bool,
    arbiter: SourceArbiter,
    resync_handlers: Vec<ResyncHandler>,
}

/// 统一协调 TS6、TS3、Mock 与配置变更的源仲裁入口。
pub struct SourceCoordinator {
    store: Arc<VoiceStateStore>,
    inner: Mutex<CoordinatorInner>,
    clock: Clock,
    deadline_tx: watch::Sender<Option<u64>>,
}

/// 轻量可取消的多源仲裁到期重算计时器任务句柄。
pub struct ArbiterDeadlineTimer {
    shutdown_tx: watch::Sender<bool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl ArbiterDeadlineTimer {
    /// 优雅停止到期重算计时器任务（有界超时，绝不阻塞退出）。
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut join) = join {
            if tokio::time::timeout(DEADLINE_TIMER_SHUTDOWN_TIMEOUT, &mut join)
                .await
                .is_err()
            {
                join.abort();
                let _ = tokio::time::timeout(DEADLINE_TIMER_ABORT_JOIN_TIMEOUT, join).await;
            }
        }
    }
}

impl Drop for ArbiterDeadlineTimer {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(join) = join {
            join.abort();
        }
    }
}

fn map_arbiter_error(error: ArbiterError) -> StoreError {
    match error {
        ArbiterError::Store(store_error) => store_error,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl SourceCoordinator {
    /// 使用存储中的当前模式与默认优先源构造协调器。
    pub fn new(store: Arc<VoiceStateStore>) -> Self {
        let status = store.source_status().unwrap_or_default();
        Self::with_options(store, status.mode, PreferredSource::Ts6)
    }

    pub fn with_options(
        store: Arc<VoiceStateStore>,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
    ) -> Self {
        let arbiter = SourceArbiter::with_options(Arc::clone(&store), mode, default_preferred);
        let (deadline_tx, _) = watch::channel(None);
        let epoch_ms = unix_ms();
        let started = Instant::now();
        Self {
            store,
            inner: Mutex::new(CoordinatorInner {
                collection_configured: false,
                arbiter,
                resync_handlers: Vec::new(),
            }),
            clock: Arc::new(move || epoch_ms.saturating_add(started.elapsed().as_millis() as u64)),
            deadline_tx,
        }
    }

    /// 注入可替换时钟（用于确定性测试）。
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// 替换全部真实源重同步回调。回调必须非阻塞且不得再次调用本协调器。
    pub fn set_resync_handler(
        &self,
        handler: impl Fn(SourceResyncRequest) + Send + Sync + 'static,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.resync_handlers = vec![Arc::new(handler)];
        }
    }

    /// 追加真实源重同步回调，允许 TS6 与 TS3 适配器独立监听各自的重同步请求。
    pub fn add_resync_handler(
        &self,
        handler: impl Fn(SourceResyncRequest) + Send + Sync + 'static,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.resync_handlers.push(Arc::new(handler));
        }
    }

    /// 启动轻量级可取消异步计时器，在 `next_arbitration_deadline_ms()` 到期时自动触发重算。
    ///
    /// 无到期时刻时挂起等待状态变更通知（零轮询），任意状态变更或停机时立即取消旧定时。
    pub fn spawn_deadline_timer(self: &Arc<Self>) -> Result<ArbiterDeadlineTimer, StoreError> {
        let handle = tokio::runtime::Handle::try_current().map_err(|_| StoreError::Unavailable)?;
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let mut deadline_rx = self.deadline_tx.subscribe();
        let mut collection_rx = self.store.collection_deadlines();
        let coordinator = Arc::downgrade(self);
        let join = handle.spawn(async move {
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                let legacy_deadline = *deadline_rx.borrow_and_update();
                let collection_deadline = *collection_rx.borrow_and_update();
                let deadline = legacy_deadline.into_iter().chain(collection_deadline).min();
                let Some(current) = coordinator.upgrade() else {
                    break;
                };
                let now = current.now_ms();
                drop(current);
                let sleep = async {
                    match deadline {
                        Some(deadline) => {
                            tokio::time::sleep(Duration::from_millis(deadline.saturating_sub(now)))
                                .await
                        }
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() { break; }
                    }
                    changed = deadline_rx.changed() => {
                        if changed.is_err() { break; }
                    }
                    changed = collection_rx.changed() => {
                        if changed.is_err() { break; }
                    }
                    _ = sleep => {
                        let Some(current) = coordinator.upgrade() else { break };
                        let fire_now = current.now_ms().max(deadline.expect("scheduled timer"));
                        if let Err(error) = current.arbitrate_if_due(fire_now) {
                            tracing::warn!(%error, "多源仲裁到期自动重算失败");
                            break;
                        }
                    }
                }
            }
        });
        Ok(ArbiterDeadlineTimer {
            shutdown_tx,
            join: Mutex::new(Some(join)),
        })
    }

    pub fn store(&self) -> Arc<VoiceStateStore> {
        Arc::clone(&self.store)
    }

    pub fn snapshot(&self) -> Result<VoiceSnapshot, StoreError> {
        self.store.snapshot()
    }

    pub fn source_status(&self) -> Result<SourceStatus, StoreError> {
        self.store.source_status()
    }

    fn lock(&self) -> Result<MutexGuard<'_, CoordinatorInner>, StoreError> {
        self.inner.lock().map_err(|_| StoreError::Unavailable)
    }

    fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    pub(crate) fn current_time_ms(&self) -> u64 {
        self.now_ms()
    }

    fn after_arbiter_locked(&self, inner: &CoordinatorInner, outcome: &ArbiterOutcome) {
        for request in &outcome.resync_requests {
            if request.source != DataSourceKind::Mock && request.source != DataSourceKind::None {
                for handler in &inner.resync_handlers {
                    handler(request.clone());
                }
            }
        }
        let next_deadline = inner.arbiter.next_recompute_deadline_ms();
        self.deadline_tx.send_if_modified(|slot| {
            if *slot != next_deadline {
                *slot = next_deadline;
                true
            } else {
                false
            }
        });
    }

    /// 应用启动或重启时强制开启新会话并清空旧状态。
    pub fn initialize(&self) -> Result<SourceStatus, StoreError> {
        self.initialize_at(self.now_ms())
    }

    pub fn initialize_at(&self, now_ms: u64) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .initialize(now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    /// 在同一次加锁内原子更新数据源切换模式与默认优先源，仅执行一次仲裁提交。
    pub fn apply_data_source_config(
        &self,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
    ) -> Result<SourceStatus, StoreError> {
        self.apply_data_source_config_at(mode, default_preferred, self.now_ms())
    }

    pub fn apply_data_source_config_at(
        &self,
        mode: DataSourceMode,
        default_preferred: PreferredSource,
        now_ms: u64,
    ) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .apply_data_source_config(mode, default_preferred, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    pub(crate) fn apply_voice_config(
        &self,
        mode: DataSourceMode,
        preferred: PreferredSource,
        layout: VoiceCollectionLayout,
    ) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .apply_voice_config(
                mode,
                preferred,
                layout,
                Arc::clone(&self.clock),
                self.now_ms(),
            )
            .map_err(map_arbiter_error)?;
        inner.collection_configured = true;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    pub(crate) fn collection_configured(&self) -> Result<bool, StoreError> {
        Ok(self.lock()?.collection_configured)
    }

    /// 更新数据源切换模式并立即重新仲裁。
    pub fn set_mode(&self, mode: DataSourceMode) -> Result<SourceStatus, StoreError> {
        let now = self.now_ms();
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .set_mode(mode, now)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    pub fn set_default_preferred(
        &self,
        default_preferred: PreferredSource,
    ) -> Result<SourceStatus, StoreError> {
        self.set_default_preferred_at(default_preferred, self.now_ms())
    }

    pub fn set_default_preferred_at(
        &self,
        default_preferred: PreferredSource,
        now_ms: u64,
    ) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .set_default_preferred(default_preferred, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    #[cfg(test)]
    pub(crate) fn sync_current_ts6(
        &self,
        snapshot: Option<VoiceSnapshot>,
        now: u64,
    ) -> Result<(), StoreError> {
        let _guard = self.lock()?;
        self.store
            .sync_legacy_voice_baseline(ConnectionSource::Ts6, snapshot, now)
    }

    #[cfg(test)]
    pub(crate) fn update_current_ts6(
        &self,
        delta: &VoiceDeltaEvent,
        reason: &str,
    ) -> Result<(), StoreError> {
        let _guard = self.lock()?;
        if let Some(change) = super::arbiter::legacy_member_change(delta, Some(reason)) {
            self.store.apply_legacy_voice_change(
                ConnectionSource::Ts6,
                change,
                delta.timestamp_ms,
            )?;
        }
        Ok(())
    }

    /// 提交 TS6 适配器状态并重新仲裁；触发激活/切换时向 TS6 运行时派发重同步请求。
    pub fn update_ts6_status(&self, status: Ts6Status) -> Result<SourceStatus, StoreError> {
        self.update_ts6_status_at(status, self.now_ms())
    }

    pub fn update_ts6_status_at(
        &self,
        status: Ts6Status,
        now_ms: u64,
    ) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .update_ts6_status(status, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    /// 提交 TS3 适配器状态并重新仲裁；触发激活/切换时向对应适配器派发重同步请求。
    pub fn update_ts3_status(&self, status: Ts3Status) -> Result<SourceStatus, StoreError> {
        self.update_ts3_status_at(status, self.now_ms())
    }

    pub fn update_ts3_status_at(
        &self,
        status: Ts3Status,
        now_ms: u64,
    ) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .update_ts3_status(status, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }

    pub(crate) fn apply_ts3_connections(
        &self,
        status: Ts3Status,
        changes: Vec<(u64, Ts3ConnectionUpdate)>,
        focus: Option<Option<u64>>,
        disconnect: bool,
    ) -> Result<(), StoreError> {
        let mut inner = self.lock()?;
        self.store
            .apply_ts3_connections(status.clone(), changes, focus, disconnect)?;
        inner.arbiter.set_ts3_collection_status(status);
        Ok(())
    }

    pub(crate) fn apply_ts3_connection_delta(
        &self,
        id: u64,
        change: impl FnOnce(u64, u64) -> Option<ConnectionChange>,
        timestamp_ms: u64,
    ) -> Result<(), StoreError> {
        let _guard = self.lock()?;
        if let Some(group) = self.store.ts3_connection_baseline(id)? {
            if let Some(change) = group
                .snapshot
                .self_client_id
                .and_then(|client| change(group.key.connection_id.0, client.0))
            {
                self.store.apply_connection_delta(
                    &group.key,
                    group.cursor(),
                    change,
                    timestamp_ms,
                    ActivityDelivery::Immediate,
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn accept_ts3_snapshot(
        &self,
        status: Ts3Status,
        snapshot: VoiceSnapshot,
        reset: Option<ResyncReason>,
    ) -> Result<(), StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .accept_ts3_snapshot(status, snapshot, reset, self.now_ms())
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(())
    }

    pub(crate) fn mark_ts3_synchronizing(&self, status: Ts3Status) -> Result<(), StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .mark_ts3_synchronizing(status, self.now_ms())
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(())
    }

    pub(crate) fn accept_ts3_delta(
        &self,
        delta: VoiceDeltaEvent,
        reason: Option<String>,
    ) -> Result<(), StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .accept_ts3_delta(delta, reason, self.now_ms())
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(())
    }
    /// 上报真实数据源当前连接的自身真实发言（即使该源当前不是活动源也能触发抢占）。
    pub fn report_self_talk(
        &self,
        source: DataSourceKind,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        self.report_self_talk_status(source, TalkStatus::Talking, now_ms)
    }

    pub fn report_self_talk_status(
        &self,
        source: DataSourceKind,
        status: TalkStatus,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .report_self_talk(source, status, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(outcome.input_accepted)
    }

    /// 返回下一次需要到期重算仲裁的精确时刻（毫秒时间戳），无需定时重算时为 `None`。
    pub fn next_arbitration_deadline_ms(&self) -> Result<Option<u64>, StoreError> {
        let inner = self.lock()?;
        Ok(inner
            .arbiter
            .next_recompute_deadline_ms()
            .into_iter()
            .chain(*self.store.collection_deadlines().borrow())
            .min())
    }

    /// 若已到达或超过下一次重算时刻，立即触发一次仲裁重算并派发必要的重同步请求。
    pub fn arbitrate_if_due(&self, now_ms: u64) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        if inner
            .arbiter
            .next_recompute_deadline_ms()
            .is_some_and(|deadline| now_ms >= deadline)
        {
            let outcome = inner.arbiter.arbitrate(now_ms).map_err(map_arbiter_error)?;
            self.after_arbiter_locked(&inner, &outcome);
        }
        self.store.arbitrate_collection_if_due(now_ms)?;
        self.store.source_status()
    }

    /// 提交当前活动数据源的完整快照。
    pub fn submit_snapshot(
        &self,
        source: DataSourceKind,
        snapshot: VoiceSnapshot,
    ) -> Result<bool, StoreError> {
        self.submit_snapshot_at(source, snapshot, self.now_ms())
    }

    pub fn submit_snapshot_at(
        &self,
        source: DataSourceKind,
        snapshot: VoiceSnapshot,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .submit_snapshot(SourceSnapshotInput::new(source, snapshot), now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(outcome.input_accepted)
    }

    /// 提交当前活动数据源的增量事件。
    pub fn submit_delta(
        &self,
        source: DataSourceKind,
        delta: VoiceDeltaEvent,
        reason: Option<String>,
    ) -> Result<bool, StoreError> {
        self.submit_delta_at(source, delta, reason, self.now_ms())
    }

    pub fn submit_delta_at(
        &self,
        source: DataSourceKind,
        delta: VoiceDeltaEvent,
        reason: Option<String>,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        let mut inner = self.lock()?;
        let mut input = SourceDeltaInput::new(source, delta);
        if let Some(reason) = reason {
            input = input.with_reason(reason);
        }
        let outcome = inner
            .arbiter
            .submit_delta(input, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(outcome.input_accepted)
    }

    /// 统一会话重置入口（自己切频道 / Tab 切换 / 重连 / 客户端断开）。
    pub fn notify_session_reset(
        &self,
        source: DataSourceKind,
        trigger: SessionResetTrigger,
    ) -> Result<DecimalId, StoreError> {
        let now = self.now_ms();
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .notify_session_reset(source, trigger, now)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok(outcome.session_id)
    }

    /// 开启（或重启）Mock 临时接管并返回仲裁器分配的 Mock 会话标识。
    ///
    /// `fresh` 为 `true` 时即使 Mock 已启用也会强制建立全新会话，
    /// 确保切换预设/剧本时不残留旧成员与旧动态条。
    pub(crate) fn activate_multi_mock(
        &self,
        layout: MultiServerLayout,
        inputs: Vec<ConnectionSnapshotInput>,
        now: u64,
    ) -> Result<(DecimalId, Vec<VoiceCollectionGroup>), StoreError> {
        let mut inner = self.lock()?;
        let groups = self.store.stage_mock_connections(layout, inputs)?;
        let outcome = inner
            .arbiter
            .set_mock_enabled(true, now)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        Ok((outcome.session_id, groups))
    }

    pub fn activate_mock(&self, fresh: bool) -> Result<DecimalId, StoreError> {
        self.activate_mock_at(fresh, self.now_ms())
    }

    pub fn activate_mock_at(&self, fresh: bool, now_ms: u64) -> Result<DecimalId, StoreError> {
        let mut inner = self.lock()?;
        let already_mock = inner.arbiter.status().mock_enabled;
        let outcome = if fresh && already_mock {
            self.store.clear_mock_connections()?;
            inner
                .arbiter
                .notify_self_channel_changed(DataSourceKind::Mock, now_ms)
                .map_err(map_arbiter_error)?
        } else {
            inner
                .arbiter
                .set_mock_enabled(true, now_ms)
                .map_err(map_arbiter_error)?
        };
        self.after_arbiter_locked(&inner, &outcome);
        if outcome.active_source != DataSourceKind::Mock {
            return Err(StoreError::Unavailable);
        }
        Ok(outcome.session_id)
    }

    /// 关闭 Mock 接管并恢复原仲裁模式；若真实源已就绪会向对应适配器派发重同步请求。
    pub fn deactivate_mock(&self) -> Result<SourceStatus, StoreError> {
        self.deactivate_mock_at(self.now_ms())
    }

    pub fn deactivate_mock_at(&self, now_ms: u64) -> Result<SourceStatus, StoreError> {
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .set_mock_enabled(false, now_ms)
            .map_err(map_arbiter_error)?;
        self.after_arbiter_locked(&inner, &outcome);
        self.store.source_status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{SyncState, Ts6AuthState};
    use crate::sources::arbiter::ResyncReason;
    use crate::voice::VoiceEvent;
    use std::sync::{Arc, Mutex};

    fn ready_ts6() -> Ts6Status {
        Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            syncing: false,
            last_error: None,
        }
    }

    #[test]
    fn coordinator_routes_resync_requests_and_mode_changes_to_single_store() {
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&events);
        let store = Arc::new(VoiceStateStore::new(move |event| {
            let label = match event {
                VoiceEvent::Snapshot { snapshot, .. } => {
                    format!("snapshot:{:?}:{:?}", snapshot.source, snapshot.sync_state)
                }
                VoiceEvent::Delta { delta, .. } => format!("delta:{}", delta.member_id),
                VoiceEvent::Activity(activity) => format!("activity:{}", activity.member_id),
                VoiceEvent::SourceStatus(status) => format!("status:{:?}", status.active_source),
            };
            if let Ok(mut guard) = sink.lock() {
                guard.push(label);
            }
        }));
        let coordinator = SourceCoordinator::with_options(
            Arc::clone(&store),
            DataSourceMode::Auto,
            PreferredSource::Ts6,
        );
        let resyncs = Arc::new(Mutex::new(Vec::new()));
        let sink_resyncs = Arc::clone(&resyncs);
        coordinator.set_resync_handler(move |request| {
            if let Ok(mut guard) = sink_resyncs.lock() {
                guard.push(request);
            }
        });
        coordinator.initialize().unwrap();
        let status = coordinator.update_ts6_status(ready_ts6()).unwrap();
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        let requests = resyncs.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].source, DataSourceKind::Ts6);
        assert_eq!(requests[0].reason, ResyncReason::SourceActivated);

        let session_id = requests[0].session_id;
        let snapshot = VoiceSnapshot {
            session_id,
            source: DataSourceKind::Ts6,
            sync_state: SyncState::Ready,
            ..VoiceSnapshot::default()
        };
        assert!(coordinator
            .submit_snapshot(DataSourceKind::Ts6, snapshot)
            .unwrap());

        let status = coordinator.set_mode(DataSourceMode::Ts3).unwrap();
        assert_eq!(status.active_source, DataSourceKind::None);
        assert_eq!(coordinator.snapshot().unwrap().source, DataSourceKind::None);

        let status = coordinator.set_mode(DataSourceMode::Auto).unwrap();
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        let requests = resyncs.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].session_id > session_id);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|item| item.starts_with("status:")));
    }

    #[test]
    fn coordinator_mock_activation_is_fresh_and_deactivation_restores_ts6() {
        let store = Arc::new(VoiceStateStore::new(|_| {}));
        let coordinator = SourceCoordinator::new(Arc::clone(&store));
        let resyncs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&resyncs);
        coordinator.set_resync_handler(move |request| {
            sink.lock().unwrap().push(request);
        });
        coordinator.update_ts6_status(ready_ts6()).unwrap();
        let first_session = coordinator.activate_mock(true).unwrap();
        let second_session = coordinator.activate_mock(true).unwrap();
        assert!(second_session > first_session);
        let raw: Arc<Mutex<Vec<SourceResyncRequest>>> = Arc::clone(&resyncs);
        let requests = raw.lock().unwrap();
        assert!(requests
            .iter()
            .all(|request| request.source == DataSourceKind::Ts6));
        drop(requests);
        coordinator.deactivate_mock().unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts6
        );
        let requests = resyncs.lock().unwrap().clone();
        assert_eq!(requests.last().unwrap().source, DataSourceKind::Ts6);
        assert_eq!(requests.last().unwrap().reason, ResyncReason::MockDisabled);
    }

    fn ready_ts3() -> Ts3Status {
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

    #[test]
    fn p106_apply_data_source_config_updates_mode_and_preferred_in_single_arbitration() {
        let now = Arc::new(std::sync::atomic::AtomicU64::new(1_000));
        let clock = Arc::clone(&now);
        let store = Arc::new(VoiceStateStore::new(|_| {}));
        let coordinator = SourceCoordinator::with_options(
            Arc::clone(&store),
            DataSourceMode::Ts6,
            PreferredSource::Ts6,
        )
        .with_clock(Arc::new(move || {
            clock.load(std::sync::atomic::Ordering::Acquire)
        }));
        let resyncs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&resyncs);
        coordinator.set_resync_handler(move |request| {
            sink.lock().unwrap().push(request);
        });
        coordinator.initialize_at(1_000).unwrap();
        coordinator
            .update_ts6_status_at(ready_ts6(), 1_000)
            .unwrap();
        coordinator
            .update_ts3_status_at(ready_ts3(), 1_000)
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts6
        );
        resyncs.lock().unwrap().clear();

        // 超过 10s 保持期后，在单次加锁内同时切换 mode=Auto 与 defaultPreferred=Ts3，
        // 应一次仲裁直接切至 TS3 且仅产生 1 条重同步请求。
        let status = coordinator
            .apply_data_source_config_at(DataSourceMode::Auto, PreferredSource::Ts3, 12_000)
            .unwrap();
        assert_eq!(status.mode, DataSourceMode::Auto);
        assert_eq!(status.active_source, DataSourceKind::Ts3);
        let requests = resyncs.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].source, DataSourceKind::Ts3);
    }

    #[tokio::test]
    async fn p107_dual_source_self_talk_preemption_deadline_timer_and_disconnect_clear() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let now = Arc::new(AtomicU64::new(1_000));
        let clock = Arc::clone(&now);
        let store = Arc::new(VoiceStateStore::new(|_| {}));
        let coordinator = Arc::new(
            SourceCoordinator::with_options(
                Arc::clone(&store),
                DataSourceMode::Auto,
                PreferredSource::Ts3,
            )
            .with_clock(Arc::new(move || clock.load(Ordering::Acquire))),
        );
        let resyncs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&resyncs);
        coordinator.add_resync_handler(move |request| {
            sink.lock().unwrap().push(request);
        });
        coordinator.initialize_at(1_000).unwrap();

        // 双源 Ready，默认优先 TS3，TS3 成为活动源。
        coordinator
            .update_ts3_status_at(ready_ts3(), 1_000)
            .unwrap();
        coordinator
            .update_ts6_status_at(ready_ts6(), 1_000)
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3
        );
        assert_eq!(coordinator.next_arbitration_deadline_ms().unwrap(), None);

        // 1) 在 10s 保持期内，非活动源 TS6 自身发言通过 report_self_talk 立即抢占！
        assert!(coordinator
            .report_self_talk(DataSourceKind::Ts6, 3_000)
            .unwrap());
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts6
        );
        assert_eq!(
            resyncs.lock().unwrap().last().unwrap().source,
            DataSourceKind::Ts6
        );
        // TS6 发言窗口在 3_000 + 30_000 + 1 = 33_001ms 到期后会切回默认优先 TS3。
        assert_eq!(
            coordinator.next_arbitration_deadline_ms().unwrap(),
            Some(33_001)
        );

        // 2) 普通断线 ready=false 立即清除 TS6 的 last_self_talk_ms，短时间重连后旧发言不再参与仲裁。
        coordinator
            .update_ts6_status_at(
                Ts6Status {
                    auth_state: Ts6AuthState::Disconnected,
                    in_server: false,
                    ready: false,
                    ready_connection_count: 0,
                    syncing: false,
                    last_error: None,
                },
                5_000,
            )
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3
        );
        coordinator
            .update_ts6_status_at(ready_ts6(), 6_000)
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3,
            "普通断线重连后不得用旧发言历史抢占 TS3"
        );

        // 3) 修改 defaultPreferred -> Ts6：10s 保持期内维持 TS3，到达 15_000ms 时到期重算自动切至 TS6。
        coordinator
            .set_default_preferred_at(PreferredSource::Ts6, 7_000)
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3
        );
        assert_eq!(
            coordinator.next_arbitration_deadline_ms().unwrap(),
            Some(15_000)
        );
        // 到期前 1ms 保持不变。
        assert_eq!(
            coordinator.arbitrate_if_due(14_999).unwrap().active_source,
            DataSourceKind::Ts3
        );
        // 到达精确到期时刻自动切至新默认优先源 TS6。
        assert_eq!(
            coordinator.arbitrate_if_due(15_000).unwrap().active_source,
            DataSourceKind::Ts6
        );
        assert_eq!(coordinator.next_arbitration_deadline_ms().unwrap(), None);

        // 4) 验证异步 ArbiterDeadlineTimer 真实到期自动触发与退出干净停止。
        now.store(15_000, Ordering::Release);
        let timer = coordinator.spawn_deadline_timer().unwrap();
        // 先推进虚拟时钟至即将到期前 30ms，再修改默认优先源为 TS3，触发真实短延迟定时切回 TS3。
        now.store(24_970, Ordering::Release);
        coordinator
            .set_default_preferred_at(PreferredSource::Ts3, 24_970)
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts6
        );
        assert_eq!(
            coordinator.next_arbitration_deadline_ms().unwrap(),
            Some(25_000)
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while coordinator.source_status().unwrap().active_source != DataSourceKind::Ts3 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "ArbiterDeadlineTimer 应在到期后自动切换至 TS3"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(coordinator.next_arbitration_deadline_ms().unwrap(), None);
        tokio::time::timeout(Duration::from_secs(1), timer.shutdown())
            .await
            .expect("ArbiterDeadlineTimer 应在 1s 内干净停止");
    }
}

#[cfg(test)]
#[path = "coordinator/collection_tests.rs"]
mod collection_tests;
