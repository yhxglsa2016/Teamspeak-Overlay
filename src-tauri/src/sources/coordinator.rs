//! 多数据源统一协调器。
//!
//! 将 TS6 运行时、Mock 引擎与配置变更统一收口到同一个 [`SourceArbiter`]：
//! 所有状态更新、快照/增量提交与会话重置都在同一把互斥锁内串行完成，
//! 仲裁器产生的真实源重同步请求通过非阻塞回调转发给对应适配器，
//! 回调内部禁止再次进入本协调器，避免锁反转与死锁。

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::domain::{
    DataSourceKind, DataSourceMode, DecimalId, SourceStatus, Ts6Status, VoiceDeltaEvent,
    VoiceSnapshot,
};
use crate::sources::arbiter::{
    ArbiterError, ArbiterOutcome, SessionResetTrigger, SourceArbiter, SourceResyncRequest,
};
use crate::sources::status::{PreferredSource, SourceDeltaInput, SourceSnapshotInput};
use crate::voice::{StoreError, VoiceStateStore};

type ResyncHandler = Arc<dyn Fn(SourceResyncRequest) + Send + Sync>;
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct CoordinatorInner {
    arbiter: SourceArbiter,
    resync_handler: Option<ResyncHandler>,
}

/// 统一协调 TS6、Mock 与配置变更的源仲裁入口。
pub struct SourceCoordinator {
    store: Arc<VoiceStateStore>,
    inner: Mutex<CoordinatorInner>,
    clock: Option<Clock>,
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
        Self {
            store,
            inner: Mutex::new(CoordinatorInner {
                arbiter,
                resync_handler: None,
            }),
            clock: None,
        }
    }

    /// 注入可替换时钟（用于确定性测试）。
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = Some(clock);
        self
    }

    /// 注册真实源重同步回调。回调必须非阻塞且不得再次调用本协调器。
    pub fn set_resync_handler(
        &self,
        handler: impl Fn(SourceResyncRequest) + Send + Sync + 'static,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.resync_handler = Some(Arc::new(handler));
        }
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
        self.clock.as_ref().map_or_else(unix_ms, |clock| clock())
    }

    fn dispatch_locked(inner: &CoordinatorInner, outcome: &ArbiterOutcome) {
        let Some(handler) = &inner.resync_handler else {
            return;
        };
        for request in &outcome.resync_requests {
            if request.source != DataSourceKind::Mock && request.source != DataSourceKind::None {
                handler(request.clone());
            }
        }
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
        Self::dispatch_locked(&inner, &outcome);
        Ok(inner.arbiter.status())
    }

    /// 更新数据源切换模式并立即重新仲裁。
    pub fn set_mode(&self, mode: DataSourceMode) -> Result<SourceStatus, StoreError> {
        let now = self.now_ms();
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .set_mode(mode, now)
            .map_err(map_arbiter_error)?;
        Self::dispatch_locked(&inner, &outcome);
        Ok(inner.arbiter.status())
    }

    pub fn set_default_preferred(
        &self,
        default_preferred: PreferredSource,
    ) -> Result<SourceStatus, StoreError> {
        let now = self.now_ms();
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .set_default_preferred(default_preferred, now)
            .map_err(map_arbiter_error)?;
        Self::dispatch_locked(&inner, &outcome);
        Ok(inner.arbiter.status())
    }

    /// 提交 TS6 适配器状态并重新仲裁；触发激活/切换时向 TS6 运行时派发重同步请求。
    pub fn update_ts6_status(&self, status: Ts6Status) -> Result<SourceStatus, StoreError> {
        let now = self.now_ms();
        let mut inner = self.lock()?;
        let outcome = inner
            .arbiter
            .update_ts6_status(status, now)
            .map_err(map_arbiter_error)?;
        Self::dispatch_locked(&inner, &outcome);
        Ok(inner.arbiter.status())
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
        Self::dispatch_locked(&inner, &outcome);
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
        Self::dispatch_locked(&inner, &outcome);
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
        Self::dispatch_locked(&inner, &outcome);
        Ok(outcome.session_id)
    }

    /// 开启（或重启）Mock 临时接管并返回仲裁器分配的 Mock 会话标识。
    ///
    /// `fresh` 为 `true` 时即使 Mock 已启用也会强制建立全新会话，
    /// 确保切换预设/剧本时不残留旧成员与旧动态条。
    pub fn activate_mock(&self, fresh: bool) -> Result<DecimalId, StoreError> {
        self.activate_mock_at(fresh, self.now_ms())
    }

    pub fn activate_mock_at(&self, fresh: bool, now_ms: u64) -> Result<DecimalId, StoreError> {
        let mut inner = self.lock()?;
        let already_mock = inner.arbiter.status().mock_enabled;
        let outcome = if fresh && already_mock {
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
        Self::dispatch_locked(&inner, &outcome);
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
        Self::dispatch_locked(&inner, &outcome);
        Ok(inner.arbiter.status())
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
}
