use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard, Weak,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    domain::{
        ChannelActivityEvent, ChannelMember, DataSourceKind, DecimalId, SourceStatus, SyncState,
        TalkStatus, VoiceDeltaEvent, VoiceDeltaKind, VoiceSnapshot,
    },
    sources::coordinator::SourceCoordinator,
    voice::{MemberChange, StoreError, VoiceEvent, VoiceStateStore},
};

use super::scripts::{
    channel_name_for_count, member_id_at, preset_members, script_channel_name,
    script_definition_for, script_infos, script_initial_members_for, MockPreset, MockScriptId,
    MockScriptStep, MockStepOp, MOCK_CHANNEL_ID, MOCK_CONNECTION_ID, MOCK_SELF_CLIENT_ID,
};

#[derive(Debug, Error)]
pub enum MockError {
    #[error("语音状态存储不可用")]
    Store(#[from] StoreError),
    #[error("Mock 引擎暂不可用")]
    Unavailable,
    #[error("Mock 尚未启用或当前没有有效频道")]
    NotActive,
    #[error("Mock 频道中不存在指定成员")]
    UnknownMember,
    #[error("Mock 频道中已存在指定成员")]
    MemberExists,
    #[error("请先在语音悬浮窗设置中开启多服务器同屏展示")]
    MultiServerDisabled,
    #[error("Mock 会话已失效")]
    SessionLost,
    #[error("无法启动 Mock 模拟线程")]
    ThreadSpawn(#[source] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockRuntimeState {
    pub enabled: bool,
    pub active_preset: Option<MockPreset>,
    pub active_script: Option<MockScriptId>,
    pub script_running: bool,
    pub random_running: bool,
    pub random_seed: Option<u64>,
    pub session_id: Option<DecimalId>,
    pub scripts: Vec<super::scripts::MockScriptInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MockAction {
    LoadPreset5,
    LoadPreset12,
    Member11Interrupt,
    TenTalkingWithPriority,
    ToggleWhisper {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    MemberJoin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nickname: Option<String>,
    },
    MemberLeave {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    ToggleInputMuted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    ToggleOutputMuted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    ToggleHardwareDisabled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    ToggleAway {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    ToggleRecording {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    TogglePrioritySpeaker {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
    },
    Reset,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MockRunTrace {
    pub snapshots: Vec<VoiceSnapshot>,
    pub final_snapshot: VoiceSnapshot,
    pub deltas: Vec<VoiceDeltaEvent>,
    pub activities: Vec<ChannelActivityEvent>,
    pub source_statuses: Vec<SourceStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value
    }

    pub fn range(&mut self, upper: u64) -> u64 {
        if upper <= 1 {
            0
        } else {
            self.next_u64() % upper
        }
    }
}

pub struct RandomSimulator {
    rng: XorShift64,
    guest_counter: u64,
}

impl RandomSimulator {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: XorShift64::new(seed),
            guest_counter: 0,
        }
    }

    pub fn next_delay_ms(&mut self) -> u64 {
        150 + self.rng.range(200)
    }

    pub fn next_op(&mut self, snapshot: &VoiceSnapshot) -> Option<MockStepOp> {
        if snapshot.members.is_empty() {
            return None;
        }
        let index = self.rng.range(snapshot.members.len() as u64) as usize;
        let member = &snapshot.members[index];
        let op = match self.rng.range(12) {
            0..=3 => {
                if member.talk_status == TalkStatus::Silent {
                    if self.rng.range(4) == 0 {
                        MockStepOp::StartWhisper {
                            member_id: member.id.clone(),
                        }
                    } else {
                        MockStepOp::StartTalk {
                            member_id: member.id.clone(),
                        }
                    }
                } else {
                    MockStepOp::StopTalk {
                        member_id: member.id.clone(),
                    }
                }
            }
            4 => MockStepOp::SetInputMuted {
                member_id: member.id.clone(),
                value: !member.input_muted,
            },
            5 => MockStepOp::SetOutputMuted {
                member_id: member.id.clone(),
                value: !member.output_muted,
            },
            6 => MockStepOp::SetHardwareDisabled {
                member_id: member.id.clone(),
                value: !member.input_hardware_disabled,
            },
            7 => MockStepOp::SetAway {
                member_id: member.id.clone(),
                value: !member.away,
            },
            8 => MockStepOp::SetRecording {
                member_id: member.id.clone(),
                value: !member.is_recording,
            },
            9 => MockStepOp::SetPrioritySpeaker {
                member_id: member.id.clone(),
                value: !member.priority_speaker,
            },
            10 => {
                self.guest_counter = self.guest_counter.wrapping_add(1);
                MockStepOp::MemberJoin {
                    member_id: format!("mock:1:{}", 2000 + self.guest_counter),
                    nickname: format!("Guest{}", self.guest_counter),
                }
            }
            _ => {
                let candidates: Vec<&ChannelMember> = snapshot
                    .members
                    .iter()
                    .filter(|item| !item.is_self)
                    .collect();
                if candidates.is_empty() {
                    return None;
                }
                let chosen = candidates[self.rng.range(candidates.len() as u64) as usize];
                MockStepOp::MemberLeave {
                    member_id: chosen.id.clone(),
                    reason: "mock_leave".to_string(),
                }
            }
        };
        Some(op)
    }
}

struct Inner {
    enabled: bool,
    active_preset: Option<MockPreset>,
    active_script: Option<MockScriptId>,
    random_seed: Option<u64>,
    session_id: Option<DecimalId>,
    guest_counter: u64,
    task_generation: u64,
    task: Option<ActiveTask>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            enabled: false,
            active_preset: None,
            active_script: None,
            random_seed: None,
            session_id: None,
            guest_counter: 1,
            task_generation: 0,
            task: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskKind {
    Script,
    Random,
}

struct ActiveTask {
    generation: u64,
    kind: TaskKind,
    cancel: Arc<(Mutex<bool>, Condvar)>,
    handle: JoinHandle<()>,
}

impl ActiveTask {
    fn cancel_and_join(self) {
        match self.cancel.0.lock() {
            Ok(mut cancelled) => {
                *cancelled = true;
            }
            Err(poisoned) => {
                *poisoned.into_inner() = true;
            }
        }
        self.cancel.1.notify_all();
        if self.handle.join().is_err() {
            tracing::warn!("Mock 模拟后台线程异常退出");
        }
    }
}

type MockStateCallback = Arc<dyn Fn(MockRuntimeState) + Send + Sync>;

struct EngineShared {
    inner: Mutex<Inner>,
    current_generation: AtomicU64,
    state_callback: Option<MockStateCallback>,
}

impl EngineShared {
    fn advance_generation(&self, inner: &mut Inner) -> u64 {
        let next = inner.task_generation.wrapping_add(1).max(1);
        inner.task_generation = next;
        self.current_generation.store(next, Ordering::Release);
        next
    }

    fn build_state(&self, inner: &Inner) -> MockRuntimeState {
        let active_task = inner
            .task
            .as_ref()
            .filter(|task| !task.handle.is_finished());
        let script_running = active_task.is_some_and(|task| matches!(task.kind, TaskKind::Script));
        let random_running = active_task.is_some_and(|task| matches!(task.kind, TaskKind::Random));
        MockRuntimeState {
            enabled: inner.enabled,
            active_preset: inner.active_preset,
            active_script: inner.active_script,
            script_running,
            random_running,
            random_seed: inner.random_seed,
            session_id: inner.session_id,
            scripts: script_infos(),
        }
    }

    /// 后台模拟任务自然结束后，仅在当前 `task_generation` 仍匹配时才清除运行态并发送完成通知。
    pub(crate) fn finish_task(&self, generation: u64, expected_kind: TaskKind) {
        let state = {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(poisoned) => poisoned.into_inner(),
            };
            if inner.task_generation != generation {
                return;
            }
            let matches_task = inner
                .task
                .as_ref()
                .is_some_and(|task| task.generation == generation && task.kind == expected_kind);
            if !matches_task {
                return;
            }
            inner.task = None;
            self.build_state(&inner)
        };
        if self.current_generation.load(Ordering::Acquire) != generation {
            return;
        }
        if let Some(callback) = &self.state_callback {
            callback(state);
        }
    }
}

pub struct MockEngine {
    coordinator: Arc<SourceCoordinator>,
    op_lock: Mutex<()>,
    shared: Arc<EngineShared>,
}

impl MockEngine {
    pub fn new(store: Arc<VoiceStateStore>) -> Self {
        Self::with_coordinator(Arc::new(SourceCoordinator::new(store)))
    }

    /// 在独立仲裁器中运行 Mock（供单元测试与离线回放使用）。
    pub fn with_coordinator(coordinator: Arc<SourceCoordinator>) -> Self {
        Self {
            coordinator,
            op_lock: Mutex::new(()),
            shared: Arc::new(EngineShared {
                inner: Mutex::new(Inner::default()),
                current_generation: AtomicU64::new(0),
                state_callback: None,
            }),
        }
    }

    pub fn with_state_callback<F>(store: Arc<VoiceStateStore>, callback: F) -> Self
    where
        F: Fn(MockRuntimeState) + Send + Sync + 'static,
    {
        Self::with_coordinator_and_state_callback(Arc::new(SourceCoordinator::new(store)), callback)
    }

    /// 与 TS6 运行时共享同一个 [`SourceCoordinator`] 的正式入口。
    pub fn with_coordinator_and_state_callback<F>(
        coordinator: Arc<SourceCoordinator>,
        callback: F,
    ) -> Self
    where
        F: Fn(MockRuntimeState) + Send + Sync + 'static,
    {
        Self {
            coordinator,
            op_lock: Mutex::new(()),
            shared: Arc::new(EngineShared {
                inner: Mutex::new(Inner::default()),
                current_generation: AtomicU64::new(0),
                state_callback: Some(Arc::new(callback)),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn current_task_generation(&self) -> u64 {
        self.shared.current_generation.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn simulate_finish_task(&self, generation: u64, kind: TaskKind) {
        self.shared.finish_task(generation, kind);
    }

    fn lock_inner(&self) -> Result<MutexGuard<'_, Inner>, MockError> {
        self.shared.inner.lock().map_err(|_| MockError::Unavailable)
    }

    fn lock_op(&self) -> Result<MutexGuard<'_, ()>, MockError> {
        self.op_lock.lock().map_err(|_| MockError::Unavailable)
    }

    pub fn state(&self) -> Result<MockRuntimeState, MockError> {
        let inner = self.lock_inner()?;
        Ok(self.shared.build_state(&inner))
    }

    pub fn start_preset(&self, preset: MockPreset) -> Result<MockRuntimeState, MockError> {
        let _op = self.lock_op()?;
        self.start_preset_inner(preset, unix_ms())
    }

    pub fn run_script(&self, script_id: MockScriptId) -> Result<MockRuntimeState, MockError> {
        self.run_script_for_max_visible_users(script_id, 8)
    }

    /// 按当前最大显示人数 `N` 启动固定剧本（`S03` 动态跨越 `N ↔ N+1`，其余剧本不受影响）。
    pub fn run_script_for_max_visible_users(
        &self,
        script_id: MockScriptId,
        max_visible_users: u8,
    ) -> Result<MockRuntimeState, MockError> {
        let _op = self.lock_op()?;
        self.run_script_inner(script_id, max_visible_users, unix_ms())
    }

    pub fn start_random(&self, seed: Option<u64>) -> Result<MockRuntimeState, MockError> {
        let _op = self.lock_op()?;
        self.start_random_inner(seed, unix_ms())
    }

    pub fn trigger_action(&self, action: MockAction) -> Result<MockRuntimeState, MockError> {
        let _op = self.lock_op()?;
        let now = unix_ms();
        if self
            .lock_inner()?
            .active_script
            .is_some_and(MockScriptId::is_multi)
            && !matches!(
                action,
                MockAction::Reset | MockAction::LoadPreset5 | MockAction::LoadPreset12
            )
        {
            return Err(MockError::NotActive);
        }
        match action {
            MockAction::Reset => self.stop_inner(now),
            MockAction::LoadPreset5 => self.start_preset_inner(MockPreset::Preset5, now),
            MockAction::LoadPreset12 => self.start_preset_inner(MockPreset::Preset12, now),
            MockAction::Member11Interrupt => self.member11_interrupt_inner(now),
            MockAction::TenTalkingWithPriority => self.ten_talking_inner(now),
            MockAction::ToggleWhisper { member_id } => self.toggle_whisper_inner(member_id, now),
            MockAction::MemberJoin {
                member_id,
                nickname,
            } => self.member_join_inner(member_id, nickname, now),
            MockAction::MemberLeave { member_id } => self.member_leave_inner(member_id, now),
            MockAction::ToggleInputMuted { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.input_muted,
                |member_id, value| MockStepOp::SetInputMuted { member_id, value },
                now,
            ),
            MockAction::ToggleOutputMuted { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.output_muted,
                |member_id, value| MockStepOp::SetOutputMuted { member_id, value },
                now,
            ),
            MockAction::ToggleHardwareDisabled { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.input_hardware_disabled,
                |member_id, value| MockStepOp::SetHardwareDisabled { member_id, value },
                now,
            ),
            MockAction::ToggleAway { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.away,
                |member_id, value| MockStepOp::SetAway { member_id, value },
                now,
            ),
            MockAction::ToggleRecording { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.is_recording,
                |member_id, value| MockStepOp::SetRecording { member_id, value },
                now,
            ),
            MockAction::TogglePrioritySpeaker { member_id } => self.toggle_boolean_inner(
                member_id,
                |member| member.priority_speaker,
                |member_id, value| MockStepOp::SetPrioritySpeaker { member_id, value },
                now,
            ),
        }
    }

    pub fn stop(&self) -> Result<MockRuntimeState, MockError> {
        let _op = self.lock_op()?;
        self.stop_inner(unix_ms())
    }

    fn build_state(&self, inner: &Inner) -> MockRuntimeState {
        self.shared.build_state(inner)
    }

    fn stop_active_task(&self) -> Result<(), MockError> {
        let task = {
            let mut inner = self.lock_inner()?;
            self.shared.advance_generation(&mut inner);
            inner.task.take()
        };
        if let Some(task) = task {
            task.cancel_and_join();
        }
        Ok(())
    }

    fn start_preset_inner(
        &self,
        preset: MockPreset,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let members = preset_members(preset);
        let channel_name = channel_name_for_count(members.len());
        let ready = begin_mock_session(self.coordinator.as_ref(), members, &channel_name, now)?;
        let mut inner = self.lock_inner()?;
        inner.enabled = true;
        inner.active_preset = Some(preset);
        inner.active_script = None;
        inner.random_seed = None;
        inner.session_id = Some(ready.session_id);
        inner.guest_counter = 1;
        inner.task = None;
        Ok(self.build_state(&inner))
    }

    fn run_script_inner(
        &self,
        script_id: MockScriptId,
        max_visible_users: u8,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        if let Some(scenario) = super::multi::definition(script_id) {
            return self.run_multi_script(script_id, scenario, self.coordinator.current_time_ms());
        }
        let definition = script_definition_for(script_id, max_visible_users);
        let members = script_initial_members_for(script_id, max_visible_users);
        let channel_name = script_channel_name(script_id, members.len());
        let ready = begin_mock_session(self.coordinator.as_ref(), members, &channel_name, now)?;
        let cancel = Arc::new((Mutex::new(false), Condvar::new()));
        let mut inner = self.lock_inner()?;
        let generation = self.shared.advance_generation(&mut inner);
        let handle = match spawn_script_thread(
            Arc::clone(&self.coordinator),
            ready.session_id,
            definition.steps,
            Arc::clone(&cancel),
            script_id,
            Arc::downgrade(&self.shared),
            generation,
        ) {
            Ok(handle) => handle,
            Err(error) => {
                drop(inner);
                let _ = invalidate_mock_session(self.coordinator.as_ref(), now);
                return Err(error);
            }
        };
        inner.enabled = true;
        inner.active_preset = definition.initial_preset;
        inner.active_script = Some(script_id);
        inner.random_seed = None;
        inner.session_id = Some(ready.session_id);
        inner.guest_counter = 1;
        inner.task = Some(ActiveTask {
            generation,
            kind: TaskKind::Script,
            cancel,
            handle,
        });
        Ok(self.build_state(&inner))
    }

    fn run_multi_script(
        &self,
        script_id: MockScriptId,
        scenario: super::multi::Scenario,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        let (session, mut keys) = scenario.start(&self.coordinator, now)?;
        let mut inner = self.lock_inner()?;
        inner.enabled = true;
        inner.active_preset = None;
        inner.active_script = Some(script_id);
        inner.random_seed = None;
        inner.session_id = Some(session);
        inner.guest_counter = 1;
        if scenario.steps.is_empty() {
            return Ok(self.build_state(&inner));
        }

        let coordinator = Arc::clone(&self.coordinator);
        let shared = Arc::downgrade(&self.shared);
        let generation = self.shared.advance_generation(&mut inner);
        let cancel = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_cancel = Arc::clone(&cancel);
        let started = Instant::now();
        let handle = thread::Builder::new()
            .name(format!("mock-script-{}", script_id.as_str()))
            .spawn(move || {
                let mut reconnect_after = Duration::ZERO;
                for &(offset, action) in &scenario.steps {
                    let mut scheduled = Duration::from_millis(offset);
                    if matches!(action, super::multi::Action::Reconnect(_)) {
                        scheduled = scheduled.max(reconnect_after);
                    }
                    let wait = scheduled.saturating_sub(started.elapsed());
                    if wait_for_cancel(&worker_cancel, wait) {
                        return;
                    }
                    if let Err(error) = scenario.apply(
                        &coordinator,
                        &mut keys,
                        action,
                        coordinator.current_time_ms(),
                    ) {
                        tracing::warn!(%error, "多服 Mock 剧本步骤执行失败");
                        break;
                    }
                    if matches!(action, super::multi::Action::Disconnect(_)) {
                        reconnect_after = started.elapsed()
                            + Duration::from_millis(crate::domain::RECONNECTING_PLACEHOLDER_TTL_MS);
                    }
                }
                if let Some(shared) = shared.upgrade() {
                    shared.finish_task(generation, TaskKind::Script);
                }
            });
        match handle {
            Ok(handle) => {
                inner.task = Some(ActiveTask {
                    generation,
                    kind: TaskKind::Script,
                    cancel,
                    handle,
                });
                Ok(self.build_state(&inner))
            }
            Err(error) => {
                drop(inner);
                self.stop_inner(now)?;
                Err(MockError::ThreadSpawn(error))
            }
        }
    }

    fn start_random_inner(
        &self,
        seed: Option<u64>,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let members = preset_members(MockPreset::Preset12);
        let channel_name = channel_name_for_count(members.len());
        let ready = begin_mock_session(self.coordinator.as_ref(), members, &channel_name, now)?;
        let actual_seed = seed.unwrap_or_else(|| {
            let raw = unix_ms()
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(0xA5A5_5A5A);
            // 限制在 JavaScript 安全整数 53 位范围内，保证界面展示的 seed 可原样复现。
            (raw & 0x001F_FFFF_FFFF_FFFF).max(1)
        });
        let cancel = Arc::new((Mutex::new(false), Condvar::new()));
        let mut inner = self.lock_inner()?;
        let generation = self.shared.advance_generation(&mut inner);
        let handle = match spawn_random_thread(
            Arc::clone(&self.coordinator),
            ready.session_id,
            actual_seed,
            Arc::clone(&cancel),
            Arc::downgrade(&self.shared),
            generation,
        ) {
            Ok(handle) => handle,
            Err(error) => {
                drop(inner);
                let _ = invalidate_mock_session(self.coordinator.as_ref(), now);
                return Err(error);
            }
        };
        inner.enabled = true;
        inner.active_preset = Some(MockPreset::Preset12);
        inner.active_script = None;
        inner.random_seed = Some(actual_seed);
        inner.session_id = Some(ready.session_id);
        inner.guest_counter = 1;
        inner.task = Some(ActiveTask {
            generation,
            kind: TaskKind::Random,
            cancel,
            handle,
        });
        Ok(self.build_state(&inner))
    }

    fn stop_inner(&self, now: u64) -> Result<MockRuntimeState, MockError> {
        let was_active = {
            let inner = self.lock_inner()?;
            inner.enabled || inner.task.is_some()
        };
        self.stop_active_task()?;
        if was_active {
            invalidate_mock_session(self.coordinator.as_ref(), now)?;
        }
        let mut inner = self.lock_inner()?;
        inner.enabled = false;
        inner.active_preset = None;
        inner.active_script = None;
        inner.random_seed = None;
        inner.session_id = None;
        inner.guest_counter = 1;
        inner.task = None;
        Ok(self.build_state(&inner))
    }

    fn clear_script_runtime(&self) -> Result<(), MockError> {
        let mut inner = self.lock_inner()?;
        inner.active_script = None;
        inner.random_seed = None;
        Ok(())
    }

    fn require_enabled_session(&self) -> Result<VoiceSnapshot, MockError> {
        let session_id = {
            let inner = self.lock_inner()?;
            if !inner.enabled {
                return Err(MockError::NotActive);
            }
            inner.session_id.ok_or(MockError::NotActive)?
        };
        ready_snapshot(self.coordinator.as_ref(), session_id)
    }

    fn ensure_twelve_channel(&self, now: u64) -> Result<VoiceSnapshot, MockError> {
        let existing = {
            let inner = self.lock_inner()?;
            inner
                .enabled
                .then_some(inner.session_id)
                .flatten()
                .and_then(|session_id| ready_snapshot(self.coordinator.as_ref(), session_id).ok())
                .filter(has_standard_twelve_members)
        };
        if let Some(snapshot) = existing {
            return Ok(snapshot);
        }
        let members = preset_members(MockPreset::Preset12);
        let ready = begin_mock_session(
            self.coordinator.as_ref(),
            members,
            &channel_name_for_count(12),
            now,
        )?;
        let mut inner = self.lock_inner()?;
        inner.enabled = true;
        inner.active_preset = Some(MockPreset::Preset12);
        inner.active_script = None;
        inner.random_seed = None;
        inner.session_id = Some(ready.session_id);
        inner.guest_counter = 1;
        Ok(ready)
    }

    fn member11_interrupt_inner(&self, now: u64) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.ensure_twelve_channel(now)?;
        let target_id = member_id_at(10);
        let target = snapshot
            .members
            .iter()
            .find(|member| member.id == target_id)
            .ok_or(MockError::UnknownMember)?;
        let op = if target.talk_status == TalkStatus::Silent {
            MockStepOp::StartTalk {
                member_id: target_id,
            }
        } else {
            MockStepOp::StopTalk {
                member_id: target_id,
            }
        };
        apply_op(self.coordinator.as_ref(), snapshot.session_id, &op, now)?;
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }

    fn ten_talking_inner(&self, now: u64) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.ensure_twelve_channel(now)?;
        let session_id = snapshot.session_id;
        let priority_id = member_id_at(11);
        let target_ids: Vec<String> = (2..=11).map(member_id_at).collect();
        for member in &snapshot.members {
            if member.id != priority_id && member.priority_speaker {
                apply_op(
                    self.coordinator.as_ref(),
                    session_id,
                    &MockStepOp::SetPrioritySpeaker {
                        member_id: member.id.clone(),
                        value: false,
                    },
                    now,
                )?;
            }
            if !target_ids.contains(&member.id) && member.talk_status != TalkStatus::Silent {
                apply_op(
                    self.coordinator.as_ref(),
                    session_id,
                    &MockStepOp::StopTalk {
                        member_id: member.id.clone(),
                    },
                    now,
                )?;
            }
        }
        apply_op(
            self.coordinator.as_ref(),
            session_id,
            &MockStepOp::SetPrioritySpeaker {
                member_id: priority_id,
                value: true,
            },
            now,
        )?;
        for member_id in target_ids {
            apply_op(
                self.coordinator.as_ref(),
                session_id,
                &MockStepOp::StartTalk { member_id },
                now,
            )?;
        }
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }

    fn toggle_whisper_inner(
        &self,
        requested: Option<String>,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.require_enabled_session()?;
        let session_id = snapshot.session_id;
        let member_id = resolve_member_id(&snapshot, requested)?;
        let member = snapshot
            .members
            .iter()
            .find(|item| item.id == member_id)
            .ok_or(MockError::UnknownMember)?;
        let op = if member.talk_status == TalkStatus::Whispering {
            MockStepOp::StopTalk { member_id }
        } else {
            MockStepOp::StartWhisper { member_id }
        };
        apply_op(self.coordinator.as_ref(), session_id, &op, now)?;
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }

    fn toggle_boolean_inner(
        &self,
        requested: Option<String>,
        current: impl FnOnce(&ChannelMember) -> bool,
        make_op: impl FnOnce(String, bool) -> MockStepOp,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.require_enabled_session()?;
        let session_id = snapshot.session_id;
        let member_id = resolve_member_id(&snapshot, requested)?;
        let member = snapshot
            .members
            .iter()
            .find(|item| item.id == member_id)
            .ok_or(MockError::UnknownMember)?;
        let op = make_op(member_id, !current(member));
        apply_op(self.coordinator.as_ref(), session_id, &op, now)?;
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }

    fn member_join_inner(
        &self,
        requested_id: Option<String>,
        requested_nickname: Option<String>,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.require_enabled_session()?;
        let session_id = snapshot.session_id;
        let (member_id, nickname) = if let Some(id) = requested_id {
            (
                id,
                requested_nickname.unwrap_or_else(|| "Guest".to_string()),
            )
        } else {
            let suffix = {
                let mut inner = self.lock_inner()?;
                let suffix = inner.guest_counter;
                inner.guest_counter = inner.guest_counter.wrapping_add(1);
                suffix
            };
            (
                format!("mock:1:{}", 2000 + suffix),
                requested_nickname.unwrap_or_else(|| format!("Guest{suffix}")),
            )
        };
        if snapshot.members.iter().any(|member| member.id == member_id) {
            return Err(MockError::MemberExists);
        }
        apply_op(
            self.coordinator.as_ref(),
            session_id,
            &MockStepOp::MemberJoin {
                member_id,
                nickname,
            },
            now,
        )?;
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }

    fn member_leave_inner(
        &self,
        requested: Option<String>,
        now: u64,
    ) -> Result<MockRuntimeState, MockError> {
        self.stop_active_task()?;
        let snapshot = self.require_enabled_session()?;
        let session_id = snapshot.session_id;
        let member_id = match requested {
            Some(id) => {
                if snapshot.members.iter().any(|member| member.id == id) {
                    id
                } else {
                    return Err(MockError::UnknownMember);
                }
            }
            None => snapshot
                .members
                .iter()
                .rev()
                .find(|member| !member.is_self)
                .or_else(|| snapshot.members.last())
                .map(|member| member.id.clone())
                .ok_or(MockError::NotActive)?,
        };
        apply_op(
            self.coordinator.as_ref(),
            session_id,
            &MockStepOp::MemberLeave {
                member_id,
                reason: "mock_leave".to_string(),
            },
            now,
        )?;
        self.clear_script_runtime()?;
        let inner = self.lock_inner()?;
        Ok(self.build_state(&inner))
    }
}

impl Drop for MockEngine {
    fn drop(&mut self) {
        let (task, multi) = {
            let mut inner = match self.shared.inner.lock() {
                Ok(inner) => inner,
                Err(poisoned) => poisoned.into_inner(),
            };
            self.shared.advance_generation(&mut inner);
            (
                inner.task.take(),
                inner.active_script.is_some_and(MockScriptId::is_multi),
            )
        };
        if let Some(task) = task {
            task.cancel_and_join();
        }
        if multi {
            let _ = self.coordinator.deactivate_mock();
        }
    }
}

fn has_standard_twelve_members(snapshot: &VoiceSnapshot) -> bool {
    (0..12).all(|index| {
        let id = member_id_at(index);
        snapshot.members.iter().any(|member| member.id == id)
    })
}

pub fn run_script_deterministically(
    script_id: MockScriptId,
    base_ts_ms: u64,
) -> Result<MockRunTrace, MockError> {
    run_script_deterministically_for(script_id, 8, base_ts_ms)
}

pub fn run_script_deterministically_for(
    script_id: MockScriptId,
    max_visible_users: u8,
    base_ts_ms: u64,
) -> Result<MockRunTrace, MockError> {
    let events = Arc::new(Mutex::new(Vec::<TraceEvent>::new()));
    let sink = Arc::clone(&events);
    let store = Arc::new(VoiceStateStore::new(move |event| {
        let recorded = match event {
            VoiceEvent::Snapshot { snapshot, .. } => TraceEvent::Snapshot(snapshot.clone()),
            VoiceEvent::Delta { delta, .. } => TraceEvent::Delta(delta.clone()),
            VoiceEvent::Activity(activity) => TraceEvent::Activity(activity.clone()),
            VoiceEvent::SourceStatus(status) => TraceEvent::Status(status.clone()),
        };
        if let Ok(mut guard) = sink.lock() {
            guard.push(recorded);
        }
    }));
    let coordinator = SourceCoordinator::new(Arc::clone(&store));

    let members = script_initial_members_for(script_id, max_visible_users);
    let channel_name = script_channel_name(script_id, members.len());
    let ready = begin_mock_session(&coordinator, members, &channel_name, base_ts_ms)?;
    let mut timestamp_ms = base_ts_ms;
    for step in script_definition_for(script_id, max_visible_users).steps {
        timestamp_ms = timestamp_ms.saturating_add(step.delay_ms);
        apply_op(&coordinator, ready.session_id, &step.op, timestamp_ms)?;
    }

    let final_snapshot = coordinator.snapshot()?;
    let recorded = events.lock().map_err(|_| MockError::Unavailable)?;
    let mut trace = MockRunTrace {
        final_snapshot,
        ..MockRunTrace::default()
    };
    for event in recorded.iter() {
        match event {
            TraceEvent::Snapshot(snapshot) => {
                if snapshot.source != DataSourceKind::None {
                    trace.snapshots.push(snapshot.clone());
                }
            }
            TraceEvent::Delta(delta) => trace.deltas.push(delta.clone()),
            TraceEvent::Activity(activity) => trace.activities.push(activity.clone()),
            TraceEvent::Status(status) => trace.source_statuses.push(status.clone()),
        }
    }
    Ok(trace)
}

enum TraceEvent {
    Snapshot(VoiceSnapshot),
    Delta(VoiceDeltaEvent),
    Activity(ChannelActivityEvent),
    Status(SourceStatus),
}

fn ready_snapshot(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
) -> Result<VoiceSnapshot, MockError> {
    let snapshot = coordinator.snapshot()?;
    if snapshot.session_id != session_id
        || snapshot.source != DataSourceKind::Mock
        || snapshot.sync_state != SyncState::Ready
    {
        return Err(MockError::NotActive);
    }
    Ok(snapshot)
}

fn begin_mock_session(
    coordinator: &SourceCoordinator,
    members: Vec<ChannelMember>,
    channel_name: &str,
    now_ms: u64,
) -> Result<VoiceSnapshot, MockError> {
    let session_id = coordinator.activate_mock_at(true, now_ms)?;
    let snapshot = VoiceSnapshot {
        session_id,
        source: DataSourceKind::Mock,
        connection_id: Some(DecimalId(MOCK_CONNECTION_ID)),
        self_client_id: Some(DecimalId(MOCK_SELF_CLIENT_ID)),
        sync_state: SyncState::Ready,
        revision: 0,
        server_name: Some("TeamSpeak Overlay Mock".to_string()),
        channel_id: Some(DecimalId(MOCK_CHANNEL_ID)),
        channel_name: Some(channel_name.to_string()),
        members,
        updated_at_ms: now_ms,
    };
    let accepted =
        coordinator.submit_snapshot_at(DataSourceKind::Mock, snapshot.clone(), now_ms)?;
    if !accepted {
        return Err(MockError::SessionLost);
    }
    Ok(snapshot)
}

fn invalidate_mock_session(coordinator: &SourceCoordinator, now_ms: u64) -> Result<(), MockError> {
    let _ = coordinator.deactivate_mock_at(now_ms)?;
    Ok(())
}

fn apply_member_change(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
    change: MemberChange,
    now_ms: u64,
) -> Result<bool, MockError> {
    let (kind, member_id, member, patch, reason) = match change {
        MemberChange::Upsert { member, reason } => {
            let member_id = member.id.clone();
            (
                VoiceDeltaKind::MemberUpdated,
                member_id,
                Some(member),
                None,
                Some(reason),
            )
        }
        MemberChange::Remove { member_id, reason } => (
            VoiceDeltaKind::MemberLeft,
            member_id,
            None,
            None,
            Some(reason),
        ),
        MemberChange::Update { member_id, patch } => (
            VoiceDeltaKind::MemberUpdated,
            member_id,
            None,
            Some(patch),
            None,
        ),
    };
    let delta = VoiceDeltaEvent {
        session_id,
        revision: 0,
        sequence: 0,
        kind,
        member_id,
        patch,
        member,
        timestamp_ms: now_ms,
        view_epoch: None,
        collection_revision: None,
        connection_key: None,
        source: None,
        server_label: None,
    };
    Ok(coordinator.submit_delta_at(DataSourceKind::Mock, delta, reason, now_ms)?)
}

fn apply_op(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
    op: &MockStepOp,
    now_ms: u64,
) -> Result<bool, MockError> {
    match op {
        MockStepOp::StartTalk { member_id } => set_talk(
            coordinator,
            session_id,
            member_id,
            TalkStatus::Talking,
            now_ms,
        ),
        MockStepOp::StartWhisper { member_id } => set_talk(
            coordinator,
            session_id,
            member_id,
            TalkStatus::Whispering,
            now_ms,
        ),
        MockStepOp::StopTalk { member_id } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.talk_status == TalkStatus::Silent {
                    return false;
                }
                member.talk_status = TalkStatus::Silent;
                member.talk_started_at_ms = None;
                member.last_talk_ended_at_ms = Some(now_ms);
                true
            })
        }
        MockStepOp::SetInputMuted { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.input_muted == *value {
                    return false;
                }
                member.input_muted = *value;
                true
            })
        }
        MockStepOp::SetOutputMuted { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.output_muted == *value {
                    return false;
                }
                member.output_muted = *value;
                true
            })
        }
        MockStepOp::SetHardwareDisabled { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.input_hardware_disabled == *value {
                    return false;
                }
                member.input_hardware_disabled = *value;
                true
            })
        }
        MockStepOp::SetAway { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.away == *value {
                    return false;
                }
                member.away = *value;
                true
            })
        }
        MockStepOp::SetRecording { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.is_recording == *value {
                    return false;
                }
                member.is_recording = *value;
                true
            })
        }
        MockStepOp::SetPrioritySpeaker { member_id, value } => {
            update_member(coordinator, session_id, member_id, now_ms, |member| {
                if member.priority_speaker == *value {
                    return false;
                }
                member.priority_speaker = *value;
                true
            })
        }
        MockStepOp::MemberJoin {
            member_id,
            nickname,
        } => {
            let snapshot = ready_snapshot(coordinator, session_id)?;
            if snapshot
                .members
                .iter()
                .any(|member| member.id == *member_id)
            {
                return Err(MockError::MemberExists);
            }
            let member = ChannelMember {
                id: member_id.clone(),
                nickname: nickname.clone(),
                is_self: false,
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
            };
            apply_member_change(
                coordinator,
                session_id,
                MemberChange::Upsert {
                    member,
                    reason: "mock_join".to_string(),
                },
                now_ms,
            )
        }
        MockStepOp::MemberLeave { member_id, reason } => {
            let _ = get_member(coordinator, session_id, member_id)?;
            apply_member_change(
                coordinator,
                session_id,
                MemberChange::Remove {
                    member_id: member_id.clone(),
                    reason: reason.clone(),
                },
                now_ms,
            )
        }
    }
}

fn set_talk(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
    member_id: &str,
    status: TalkStatus,
    now_ms: u64,
) -> Result<bool, MockError> {
    update_member(coordinator, session_id, member_id, now_ms, |member| {
        member.talk_status = status;
        member.talk_started_at_ms = Some(now_ms);
        true
    })
}

fn get_member(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
    member_id: &str,
) -> Result<ChannelMember, MockError> {
    let snapshot = ready_snapshot(coordinator, session_id)?;
    snapshot
        .members
        .into_iter()
        .find(|member| member.id == member_id)
        .ok_or(MockError::UnknownMember)
}

fn update_member(
    coordinator: &SourceCoordinator,
    session_id: DecimalId,
    member_id: &str,
    now_ms: u64,
    mutate: impl FnOnce(&mut ChannelMember) -> bool,
) -> Result<bool, MockError> {
    let mut member = get_member(coordinator, session_id, member_id)?;
    if !mutate(&mut member) {
        return Ok(false);
    }
    apply_member_change(
        coordinator,
        session_id,
        MemberChange::Upsert {
            member,
            reason: "mock_update".to_string(),
        },
        now_ms,
    )
}

fn resolve_member_id(
    snapshot: &VoiceSnapshot,
    requested: Option<String>,
) -> Result<String, MockError> {
    match requested {
        Some(member_id) => {
            if snapshot.members.iter().any(|member| member.id == member_id) {
                Ok(member_id)
            } else {
                Err(MockError::UnknownMember)
            }
        }
        None => snapshot
            .members
            .iter()
            .find(|member| !member.is_self)
            .or_else(|| snapshot.members.first())
            .map(|member| member.id.clone())
            .ok_or(MockError::NotActive),
    }
}

fn spawn_script_thread(
    coordinator: Arc<SourceCoordinator>,
    session_id: DecimalId,
    steps: Vec<MockScriptStep>,
    cancel: Arc<(Mutex<bool>, Condvar)>,
    script_id: MockScriptId,
    shared: Weak<EngineShared>,
    generation: u64,
) -> Result<JoinHandle<()>, MockError> {
    thread::Builder::new()
        .name(format!("mock-script-{}", script_id.as_str()))
        .spawn(move || {
            let completed = script_loop(coordinator, session_id, steps, cancel);
            if completed {
                if let Some(shared) = shared.upgrade() {
                    shared.finish_task(generation, TaskKind::Script);
                }
            }
        })
        .map_err(MockError::ThreadSpawn)
}

fn script_loop(
    coordinator: Arc<SourceCoordinator>,
    session_id: DecimalId,
    steps: Vec<MockScriptStep>,
    cancel: Arc<(Mutex<bool>, Condvar)>,
) -> bool {
    for step in steps {
        if wait_for_cancel(&cancel, Duration::from_millis(step.delay_ms)) {
            return false;
        }
        let now = unix_ms();
        match apply_op(&coordinator, session_id, &step.op, now) {
            Ok(_) => {}
            Err(MockError::NotActive) => return false,
            Err(error) => {
                tracing::warn!(%error, "Mock 剧本步骤执行失败");
            }
        }
    }
    true
}

fn spawn_random_thread(
    coordinator: Arc<SourceCoordinator>,
    session_id: DecimalId,
    seed: u64,
    cancel: Arc<(Mutex<bool>, Condvar)>,
    shared: Weak<EngineShared>,
    generation: u64,
) -> Result<JoinHandle<()>, MockError> {
    thread::Builder::new()
        .name("mock-random".to_string())
        .spawn(move || {
            let natural_exit = random_loop(coordinator, session_id, seed, cancel);
            if natural_exit {
                if let Some(shared) = shared.upgrade() {
                    shared.finish_task(generation, TaskKind::Random);
                }
            }
        })
        .map_err(MockError::ThreadSpawn)
}

fn random_loop(
    coordinator: Arc<SourceCoordinator>,
    session_id: DecimalId,
    seed: u64,
    cancel: Arc<(Mutex<bool>, Condvar)>,
) -> bool {
    let mut simulator = RandomSimulator::new(seed);
    loop {
        let delay_ms = simulator.next_delay_ms();
        if wait_for_cancel(&cancel, Duration::from_millis(delay_ms)) {
            return false;
        }
        let snapshot = match coordinator.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return true,
        };
        if snapshot.session_id != session_id
            || snapshot.source != DataSourceKind::Mock
            || snapshot.sync_state != SyncState::Ready
        {
            return true;
        }
        let Some(op) = simulator.next_op(&snapshot) else {
            continue;
        };
        let now = unix_ms();
        match apply_op(&coordinator, session_id, &op, now) {
            Ok(_) => {}
            Err(MockError::NotActive) => return true,
            Err(error) => {
                tracing::warn!(%error, "Mock 随机步骤执行失败");
            }
        }
    }
}

fn wait_for_cancel(cancel: &Arc<(Mutex<bool>, Condvar)>, duration: Duration) -> bool {
    if duration.is_zero() {
        return match cancel.0.lock() {
            Ok(guard) => *guard,
            Err(_) => true,
        };
    }
    let (lock, condvar) = &**cancel;
    let guard = match lock.lock() {
        Ok(guard) => guard,
        Err(_) => return true,
    };
    if *guard {
        return true;
    }
    let deadline = Instant::now() + duration;
    let mut guard = guard;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return *guard;
        }
        let remaining = deadline.saturating_duration_since(now);
        match condvar.wait_timeout(guard, remaining) {
            Ok((next, _)) => {
                guard = next;
                if *guard {
                    return true;
                }
            }
            Err(_) => return true,
        }
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
