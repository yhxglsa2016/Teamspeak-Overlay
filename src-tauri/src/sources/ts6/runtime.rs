//! TS6 运行时适配器：把认证监督器、协议会话与统一仲裁器连接成完整后端链路。
//!
//! 设计要点：
//! - 认证任务与协议会话任务通过通道协作，任何同步锁都不跨越 `.await`；
//! - 所有快照/增量都携带仲裁器分配的 `session_id` 提交给 [`SourceCoordinator`]，
//!   由 [`SourceArbiter`](crate::sources::arbiter::SourceArbiter) 完成跨源过滤与静默重同步；
//! - 断连、重新配对与端口切换会重置 [`Ts6Session`] 并向仲裁器提交 `ready = false`；
//! - 仲裁器派发的重同步请求以非阻塞通道命令方式回到本任务，避免回调重入死锁。

use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use thiserror::Error;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    domain::{
        ConnectionKey, ConnectionSource, DataSourceKind, DecimalId, DecimalU64, MicEvidence,
        SyncState, TalkStatus, Ts6AuthState, Ts6Status, VoiceGroupCursor,
    },
    security::Ts6ApiKeyStore,
    sources::{
        arbiter::{SessionResetTrigger, SourceResyncRequest},
        coordinator::SourceCoordinator,
        status::is_actual_talk,
    },
    voice::{
        ActivityDelivery, ConnectionChange, ConnectionSnapshotInput, MemberChange, StoreError,
    },
};

use super::{
    auth::{AuthError, AuthStatus, Ts6AuthClient, Ts6AuthConfig, Ts6AuthEvent, Ts6Frame},
    session::{ConnectionOutput, FrameOutput, SessionOutput, Ts6Session},
};

const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const RUNTIME_ABORT_JOIN_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum Ts6RuntimeError {
    #[error("当前没有可用的异步运行时")]
    NoRuntime,
    #[error("TS6 端口无效")]
    InvalidPort,
    #[error("TS6 运行时适配器已停止")]
    Unavailable,
    #[error("正在等待 TS6 客户端授权确认，请先在 TS6 弹窗中处理当前请求")]
    AwaitingApproval,
    #[error("正在执行重新配对，请勿重复操作")]
    RepairInProgress,
    #[error("清除本地 TS6 授权密钥失败，未发起重新配对")]
    KeyClearFailed,
    #[error("切换 TS6 端口失败：{0}")]
    PortSwitchFailed(String),
}

enum RuntimeCommand {
    Repair {
        reply: oneshot::Sender<Result<(), Ts6RuntimeError>>,
    },
    Configure {
        enabled: bool,
        port: u16,
        reply: oneshot::Sender<Result<(), Ts6RuntimeError>>,
    },
    Resync(SourceResyncRequest),
    Stop,
}

struct RepairFlightGuard<'a>(&'a AtomicBool);

impl Drop for RepairFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Ts6Runtime {
    commands: mpsc::UnboundedSender<RuntimeCommand>,
    applied_port: Arc<AtomicU16>,
    repair_in_flight: AtomicBool,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Ts6Runtime {
    /// 启动 TS6 运行时适配器，要求当前处于 Tokio 运行时上下文中。
    pub fn spawn(
        coordinator: Arc<SourceCoordinator>,
        config: Ts6AuthConfig,
        key_store: Ts6ApiKeyStore,
    ) -> Result<Self, Ts6RuntimeError> {
        Self::spawn_with_mode(coordinator, config, key_store, true)
    }

    pub fn spawn_with_mode(
        coordinator: Arc<SourceCoordinator>,
        config: Ts6AuthConfig,
        key_store: Ts6ApiKeyStore,
        enabled: bool,
    ) -> Result<Self, Ts6RuntimeError> {
        if config.port == 0 {
            return Err(Ts6RuntimeError::InvalidPort);
        }
        let handle =
            tokio::runtime::Handle::try_current().map_err(|_| Ts6RuntimeError::NoRuntime)?;
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let resync_tx = command_tx.clone();
        coordinator.add_resync_handler(move |request| {
            if request.source == DataSourceKind::Ts6 {
                let _ = resync_tx.send(RuntimeCommand::Resync(request));
            }
        });
        let applied_port = Arc::new(AtomicU16::new(config.port));
        let task = handle.spawn(run_supervisor(
            coordinator,
            config,
            key_store,
            Arc::clone(&applied_port),
            command_rx,
            enabled,
        ));
        Ok(Self {
            commands: command_tx,
            applied_port,
            repair_in_flight: AtomicBool::new(false),
            join: Mutex::new(Some(task)),
        })
    }

    /// 返回后台适配器最近一次已实际生效的 Remote Apps 端口。
    pub fn port(&self) -> u16 {
        self.applied_port.load(Ordering::Acquire)
    }

    /// 主动重新配对：等待后端关闭旧连接并清除本地 DPAPI 密钥后，以空密钥立即重连。
    ///
    /// 若当前处于 `AwaitingApproval` 等待授权态或已有配对正在进行，将直接拒绝重复请求；
    /// 若本地密钥清除失败，返回明确中文错误且不会假装已清钥继续重连。
    pub async fn repair(&self) -> Result<(), Ts6RuntimeError> {
        if self
            .repair_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Ts6RuntimeError::RepairInProgress);
        }
        let _guard = RepairFlightGuard(&self.repair_in_flight);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Repair { reply: reply_tx })
            .map_err(|_| Ts6RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| Ts6RuntimeError::Unavailable)?
    }

    /// 运行中切换 Remote Apps 端口：等待后台任务完成端口应用后再更新已生效端口。
    ///
    /// 若运行时已停止或通道已关闭，明确返回 [`Ts6RuntimeError::Unavailable`]，绝不静默成功。
    pub async fn set_port(&self, port: u16) -> Result<(), Ts6RuntimeError> {
        self.configure(port, true).await
    }

    pub async fn configure(&self, port: u16, enabled: bool) -> Result<(), Ts6RuntimeError> {
        if port == 0 {
            return Err(Ts6RuntimeError::InvalidPort);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Configure {
                enabled,
                port,
                reply: reply_tx,
            })
            .map_err(|_| Ts6RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| Ts6RuntimeError::Unavailable)?
    }

    /// 优雅停止认证与协议任务，带总体有界超时保护，绝不永久阻塞调用线程。
    pub async fn shutdown(&self) {
        let _ = self.commands.send(RuntimeCommand::Stop);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut join) = join {
            if tokio::time::timeout(RUNTIME_SHUTDOWN_TIMEOUT, &mut join)
                .await
                .is_err()
            {
                tracing::warn!("等待 TS6 运行时优雅退出超时，强制中止后台任务");
                join.abort();
                let _ = tokio::time::timeout(RUNTIME_ABORT_JOIN_TIMEOUT, join).await;
            }
        }
    }
}

impl Drop for Ts6Runtime {
    fn drop(&mut self) {
        let _ = self.commands.send(RuntimeCommand::Stop);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(join) = join {
            join.abort();
        }
    }
}

fn is_post_auth_state(state: Ts6AuthState) -> bool {
    matches!(
        state,
        Ts6AuthState::Authenticated | Ts6AuthState::Synchronizing | Ts6AuthState::Ready
    )
}

fn is_terminal_auth_state(state: Ts6AuthState) -> bool {
    matches!(
        state,
        Ts6AuthState::Disconnected | Ts6AuthState::Rejected | Ts6AuthState::Incompatible
    )
}

fn detect_self_talk_in_outputs(outputs: &[SessionOutput]) -> Option<TalkStatus> {
    let mut detected = None;
    for output in outputs {
        match output {
            SessionOutput::Reset(view) | SessionOutput::Snapshot(view) => {
                if view.sync_state == SyncState::Ready {
                    if let Some(member) = view
                        .members
                        .iter()
                        .find(|member| member.is_self && is_actual_talk(member.talk_status))
                    {
                        detected = Some(member.talk_status);
                    }
                }
            }
            SessionOutput::MemberJoined { member, .. }
            | SessionOutput::MemberUpdated { member, .. } => {
                if member.is_self && is_actual_talk(member.talk_status) {
                    detected = Some(member.talk_status);
                }
            }
            SessionOutput::MemberLeft { .. } => {}
        }
    }
    detected
}

fn rekey_member(id: &mut String, key: &ConnectionKey) {
    if let Some((_, client_id)) = id.rsplit_once(':') {
        *id = format!("ts6:{}:{client_id}", key.connection_id.0);
    }
}

struct PublishedConnection {
    key: ConnectionKey,
    cursor: VoiceGroupCursor,
    mic: MicEvidence,
}

struct Driver {
    coordinator: Arc<SourceCoordinator>,
    key_store: Ts6ApiKeyStore,
    config: Ts6AuthConfig,
    applied_port: Arc<AtomicU16>,
    session: Ts6Session,
    connections: BTreeMap<u64, PublishedConnection>,
    projected_current: Option<ConnectionKey>,
    client: Option<Ts6AuthClient>,
    events_open: bool,
    auth_rx: Option<watch::Receiver<AuthStatus>>,
    auth_state: AuthStatus,
    active_gen: Option<u64>,
    min_accepted_gen: u64,
    arbiter_session_id: Option<DecimalId>,
    last_status: Option<Ts6Status>,
}

impl Driver {
    fn new(
        coordinator: Arc<SourceCoordinator>,
        config: Ts6AuthConfig,
        key_store: Ts6ApiKeyStore,
        applied_port: Arc<AtomicU16>,
    ) -> Self {
        Self {
            coordinator,
            key_store,
            config,
            applied_port,
            session: Ts6Session::new(),
            connections: BTreeMap::new(),
            projected_current: None,
            client: None,
            events_open: false,
            auth_rx: None,
            auth_state: AuthStatus::default(),
            active_gen: None,
            min_accepted_gen: 0,
            arbiter_session_id: None,
            last_status: None,
        }
    }

    fn now_ms(&self) -> u64 {
        self.coordinator.current_time_ms()
    }

    fn start_client(&mut self) {
        let _ = self.start_client_with_initial_status(Ts6AuthState::Disconnected, None);
    }

    fn start_client_with_initial_status(
        &mut self,
        initial_state: Ts6AuthState,
        initial_error: Option<String>,
    ) -> Result<(), Ts6RuntimeError> {
        self.client = None;
        self.events_open = false;
        self.auth_rx = None;
        self.active_gen = None;
        self.min_accepted_gen = 0;
        let result = match Ts6AuthClient::spawn_with_initial_status(
            self.config.clone(),
            self.key_store.clone(),
            initial_state,
            initial_error,
        ) {
            Ok(client) => {
                self.auth_state = client.status();
                self.auth_rx = Some(client.subscribe_status());
                self.events_open = true;
                self.client = Some(client);
                Ok(())
            }
            Err(error) => {
                let message = error.to_string();
                self.auth_state = AuthStatus {
                    connection_gen: 0,
                    state: Ts6AuthState::Disconnected,
                    last_error: Some(format!("启动 TS6 适配器失败：{message}")),
                };
                Err(Ts6RuntimeError::PortSwitchFailed(message))
            }
        };
        self.publish_status();
        result
    }

    fn publish_status(&mut self) {
        let post_auth = is_post_auth_state(self.auth_state.state) && self.active_gen.is_some();
        let ready_connection_count = if post_auth {
            self.session.ready_count()
        } else {
            0
        };
        let status = Ts6Status {
            auth_state: self.auth_state.state,
            in_server: post_auth && self.session.connection_ids().next().is_some(),
            ready: ready_connection_count > 0,
            ready_connection_count,
            syncing: post_auth && self.session.any_syncing(),
            last_error: self.auth_state.last_error.clone(),
        };
        if !status.ready {
            self.arbiter_session_id = None;
        }
        if self.last_status.as_ref() == Some(&status) {
            return;
        }
        self.last_status = Some(status.clone());
        if let Err(error) = self.coordinator.update_ts6_status(status) {
            tracing::warn!(%error, "提交 TS6 状态到仲裁器失败");
        }
    }

    fn advance_auth_sync(&mut self) {
        let (Some(client), Some(connection_gen)) = (&self.client, self.active_gen) else {
            return;
        };
        let auth_state = self.auth_state.state;
        if !is_post_auth_state(auth_state) {
            return;
        }
        let session_ready = self.session.ready_count() > 0;
        if session_ready {
            if auth_state == Ts6AuthState::Authenticated {
                let _ = client.begin_synchronizing_for(connection_gen);
            }
            if matches!(
                auth_state,
                Ts6AuthState::Authenticated | Ts6AuthState::Synchronizing
            ) && client.mark_sync_ready_for(connection_gen).is_err()
            {
                tracing::warn!("推进 TS6 频道同步就绪状态失败");
            }
        } else if matches!(
            auth_state,
            Ts6AuthState::Authenticated | Ts6AuthState::Ready
        ) && client.begin_synchronizing_for(connection_gen).is_err()
        {
            tracing::warn!("推进 TS6 同步中状态失败");
        }
    }

    fn apply_auth_status(&mut self, status: AuthStatus) {
        if status.connection_gen > 0 && status.connection_gen < self.min_accepted_gen {
            return;
        }
        if status.connection_gen == 0 && self.min_accepted_gen > 0 {
            return;
        }

        if status.connection_gen > 0
            && self
                .active_gen
                .is_some_and(|active| active != status.connection_gen)
        {
            self.reset_session_state();
        }

        if is_terminal_auth_state(status.state) {
            if status.connection_gen > 0 {
                self.min_accepted_gen = self
                    .min_accepted_gen
                    .max(status.connection_gen.saturating_add(1));
            }
            self.active_gen = None;
            self.reset_session_state();
            self.auth_state = status;
        } else {
            self.active_gen = (status.connection_gen > 0).then_some(status.connection_gen);
            if !is_post_auth_state(status.state) {
                self.reset_session_state();
            }
            self.auth_state = status;
        }
        self.advance_auth_sync();
        self.publish_status();
    }

    fn drain_stale_events(&mut self) {
        let mut newer_events = Vec::new();
        if let Some(client) = self.client.as_mut() {
            loop {
                match client.events().try_recv() {
                    Ok(event) => {
                        let event_gen = match &event {
                            Ts6AuthEvent::Status(status) => status.connection_gen,
                            Ts6AuthEvent::Frame(frame) => frame.connection_gen,
                        };
                        if event_gen > 0 && event_gen < self.min_accepted_gen {
                            continue;
                        }
                        if event_gen == 0 && self.min_accepted_gen > 0 {
                            continue;
                        }
                        newer_events.push(event);
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.events_open = false;
                        break;
                    }
                }
            }
        }
        for event in newer_events {
            self.handle_auth_event(event);
        }
    }

    fn handle_auth_watch_update(&mut self) {
        let Some(status) = self
            .auth_rx
            .as_mut()
            .map(|rx| rx.borrow_and_update().clone())
        else {
            return;
        };
        // 常规状态迁移走有序事件流；watch 兜底终态断连（含通道饱和）与跨代切换，避免乱序回退。
        if !self.events_open
            || is_terminal_auth_state(status.state)
            || status.connection_gen > self.auth_state.connection_gen
        {
            let terminal = is_terminal_auth_state(status.state);
            self.apply_auth_status(status);
            if terminal {
                self.drain_stale_events();
            }
        }
    }

    fn handle_watch_closed(&mut self) {
        self.auth_rx = None;
        if let Some(gen) = self.active_gen.take() {
            self.min_accepted_gen = self.min_accepted_gen.max(gen.saturating_add(1));
        }
        self.reset_session_state();
        self.auth_state = AuthStatus {
            connection_gen: self.auth_state.connection_gen,
            state: Ts6AuthState::Disconnected,
            last_error: self.auth_state.last_error.clone(),
        };
        self.publish_status();
    }

    fn handle_auth_event(&mut self, event: Ts6AuthEvent) {
        match event {
            Ts6AuthEvent::Status(status) => self.apply_auth_status(status),
            Ts6AuthEvent::Frame(frame) => self.handle_frame(frame),
        }
    }

    fn submit_member_delta(
        &mut self,
        session_id: Option<DecimalId>,
        kind: crate::domain::VoiceDeltaKind,
        member_id: String,
        member: Option<crate::domain::ChannelMember>,
        reason: String,
        now: u64,
    ) {
        let delta = crate::domain::VoiceDeltaEvent {
            session_id: session_id.unwrap_or_default(),
            revision: 0,
            sequence: 0,
            kind,
            member_id,
            patch: None,
            member,
            timestamp_ms: now,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            source: None,
            server_label: None,
        };
        if session_id.is_none() {
            return;
        }
        if let Err(error) = self
            .coordinator
            .submit_delta(DataSourceKind::Ts6, delta, Some(reason))
        {
            tracing::warn!(%error, "提交 TS6 成员增量失败");
        }
    }

    fn handle_frame(&mut self, frame: Ts6Frame) {
        if frame.connection_gen == 0
            || frame.connection_gen < self.min_accepted_gen
            || self.active_gen != Some(frame.connection_gen)
            || !is_post_auth_state(self.auth_state.state)
        {
            return;
        }

        let now = self.now_ms();
        let before_ready = self.session.is_ready();
        let before_connection = self.session.current_connection_id();
        let before_channel = self.session.current_channel_id();
        let output = self.session.handle_connection_json(now, &frame.payload);

        if self.session.is_protocol_incompatible() {
            if let Some(client) = &self.client {
                let _ = client.mark_incompatible_for(frame.connection_gen);
            }
            self.min_accepted_gen = self
                .min_accepted_gen
                .max(frame.connection_gen.saturating_add(1));
            self.active_gen = None;
            self.reset_session_state();
            self.auth_state = AuthStatus {
                connection_gen: frame.connection_gen,
                state: Ts6AuthState::Incompatible,
                last_error: Some("TS6 协议响应结构不兼容（分类码：PROTOCOL_INCOMPATIBLE）".into()),
            };
            self.publish_status();
            return;
        }

        let (outputs, connection_result) = self.submit_connections(output, now);
        if let Err(error) = connection_result {
            tracing::warn!(%error, "提交 TS6 连接状态失败");
        }
        let after_connection = self.session.current_connection_id();
        let after_channel = self.session.current_channel_id();
        let had_reset = outputs
            .iter()
            .any(|output| matches!(output, SessionOutput::Reset(_)));
        if had_reset && before_ready {
            if after_connection.is_none() {
                let _ = self.coordinator.notify_session_reset(
                    DataSourceKind::Ts6,
                    SessionResetTrigger::ClientDisconnected,
                );
                self.arbiter_session_id = None;
            } else if after_connection != before_connection {
                let _ = self.coordinator.notify_session_reset(
                    DataSourceKind::Ts6,
                    SessionResetTrigger::ServerTabChanged,
                );
            } else if after_channel != before_channel {
                let _ = self.coordinator.notify_session_reset(
                    DataSourceKind::Ts6,
                    SessionResetTrigger::SelfChannelChanged,
                );
            }
        }

        self.advance_auth_sync();
        self.publish_status();

        // 即使 TS6 当前不是活动数据源（无活动仲裁 session_id），自身真实发言也必须立即上报以触发仲裁抢占。
        if self.session.is_ready() {
            if let Some(talk_status) = detect_self_talk_in_outputs(&outputs) {
                if let Err(error) =
                    self.coordinator
                        .report_self_talk_status(DataSourceKind::Ts6, talk_status, now)
                {
                    tracing::warn!(%error, "上报 TS6 自身发言状态失败");
                }
            }
        }

        let session_id = self.arbiter_session_id;
        for output in outputs {
            let is_reset = matches!(&output, SessionOutput::Reset(_));
            match output {
                SessionOutput::Reset(view) | SessionOutput::Snapshot(view) => {
                    if is_reset {
                        continue;
                    }
                    if let Some(session_id) = session_id {
                        let snapshot = view.into_snapshot(session_id, 0);
                        if let Err(error) = self
                            .coordinator
                            .submit_snapshot(DataSourceKind::Ts6, snapshot)
                        {
                            tracing::warn!(%error, "提交 TS6 快照失败");
                        }
                    }
                }
                SessionOutput::MemberJoined { member, reason } => {
                    let member_id = member.id.clone();
                    self.submit_member_delta(
                        session_id,
                        crate::domain::VoiceDeltaKind::MemberJoined,
                        member_id,
                        Some(member),
                        reason,
                        now,
                    );
                }
                SessionOutput::MemberUpdated { member, reason } => {
                    let member_id = member.id.clone();
                    self.submit_member_delta(
                        session_id,
                        crate::domain::VoiceDeltaKind::MemberUpdated,
                        member_id,
                        Some(member),
                        reason,
                        now,
                    );
                }
                SessionOutput::MemberLeft { member_id, reason } => {
                    self.submit_member_delta(
                        session_id,
                        crate::domain::VoiceDeltaKind::MemberLeft,
                        member_id,
                        None,
                        reason,
                        now,
                    );
                }
            }
        }
    }

    fn submit_connections(
        &mut self,
        frame: FrameOutput,
        now: u64,
    ) -> (Vec<SessionOutput>, Result<(), StoreError>) {
        let result =
            self.apply_connection_output(frame.change, frame.reauthenticated, frame.replaced, now);
        (frame.legacy, result)
    }

    fn apply_connection_output(
        &mut self,
        change: Option<(u64, ConnectionOutput)>,
        reauthenticated: bool,
        replaced: bool,
        now: u64,
    ) -> Result<(), StoreError> {
        if !self.coordinator.collection_configured()? {
            return Ok(());
        }
        if reauthenticated {
            self.disconnect_connections(now);
            for id in self.session.connection_ids().collect::<Vec<_>>() {
                self.submit_connection_baseline(id, now)?;
            }
        }
        if let Some((id, change)) = change {
            if replaced {
                self.disconnect_connection(id, now)?;
            }
            match change {
                ConnectionOutput::Baseline => self.submit_connection_baseline(id, now)?,
                ConnectionOutput::Delta(output) => self.submit_connection_delta(id, output, now)?,
            }
        }

        let store = self.coordinator.store();
        let current = self
            .session
            .current_connection_id()
            .and_then(|id| self.connections.get(&id))
            .map(|connection| &connection.key);
        if current != self.projected_current.as_ref() {
            if let Some(key) = current {
                store.set_current_voice_connection(key)?;
            } else {
                store.clear_current_voice_connection(ConnectionSource::Ts6)?;
            }
            self.projected_current = current.cloned();
        }
        // A property update or removal on one connection can change another's evidence.
        for (&id, connection) in &mut self.connections {
            let evidence = self.session.mic_evidence(id);
            if connection.mic != evidence {
                if let Some(commit) = store.apply_connection_delta(
                    &connection.key,
                    connection.cursor,
                    ConnectionChange::MicEvidence(evidence),
                    now,
                    ActivityDelivery::Silent,
                )? {
                    connection.cursor = commit.cursor;
                    connection.mic = evidence;
                }
            }
        }
        Ok(())
    }

    fn submit_connection_baseline(&mut self, id: u64, now: u64) -> Result<(), StoreError> {
        if !self.session.connection_in_server(id) {
            return self.disconnect_connection(id, now);
        }
        let view = self.session.connection_view(Some(id), now);
        let evidence = self.session.mic_evidence(id);
        let mut input = ConnectionSnapshotInput {
            in_server: true,
            server_name: view.server_name,
            self_client_id: view.self_client_id.map(|id| DecimalU64(id.0)),
            channel_id: view.channel_id.map(|id| DecimalU64(id.0)),
            channel_name: view.channel_name,
            sync_state: view.sync_state,
            members: view.members,
            mic_evidence: evidence,
            timestamp_ms: now,
        };
        let store = self.coordinator.store();
        let connection = match self.connections.entry(id) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                // Reserve the domain key while syncing so the first Ready baseline
                // already carries the final member IDs.
                let group = store.open_connection(
                    ConnectionSource::Ts6,
                    ConnectionSnapshotInput {
                        in_server: true,
                        server_name: input.server_name.clone(),
                        self_client_id: input.self_client_id,
                        channel_id: input.channel_id,
                        channel_name: input.channel_name.clone(),
                        sync_state: SyncState::Syncing,
                        timestamp_ms: now,
                        ..ConnectionSnapshotInput::default()
                    },
                )?;
                let cursor = group.cursor();
                let connection = entry.insert(PublishedConnection {
                    key: group.key,
                    cursor,
                    mic: MicEvidence::None,
                });
                if input.sync_state == SyncState::Syncing {
                    return Ok(());
                }
                connection
            }
        };
        for member in &mut input.members {
            rekey_member(&mut member.id, &connection.key);
        }
        if let Some(cursor) =
            store.replace_connection_snapshot(&connection.key, connection.cursor, input)?
        {
            connection.cursor = cursor;
            connection.mic = evidence;
        }
        Ok(())
    }

    fn submit_connection_delta(
        &mut self,
        id: u64,
        output: SessionOutput,
        now: u64,
    ) -> Result<(), StoreError> {
        let Some(connection) = self.connections.get_mut(&id) else {
            return Ok(());
        };
        let change = match output {
            SessionOutput::MemberJoined { mut member, reason }
            | SessionOutput::MemberUpdated { mut member, reason } => {
                rekey_member(&mut member.id, &connection.key);
                MemberChange::Upsert { member, reason }
            }
            SessionOutput::MemberLeft {
                mut member_id,
                reason,
            } => {
                rekey_member(&mut member_id, &connection.key);
                MemberChange::Remove { member_id, reason }
            }
            SessionOutput::Reset(_) | SessionOutput::Snapshot(_) => return Ok(()),
        };
        if let Some(commit) = self.coordinator.store().apply_connection_delta(
            &connection.key,
            connection.cursor,
            ConnectionChange::Member(change),
            now,
            if self.session.has_subscription_baseline(id) {
                ActivityDelivery::Immediate
            } else {
                // Late initial members and live joins use the same wire event.
                ActivityDelivery::Silent
            },
        )? {
            connection.cursor = commit.cursor;
        }
        Ok(())
    }

    fn disconnect_connection(&mut self, id: u64, now: u64) -> Result<(), StoreError> {
        if let Some(connection) = self.connections.get(&id) {
            self.coordinator.store().disconnect_voice_connection(
                &connection.key,
                connection.cursor,
                now,
            )?;
            self.connections.remove(&id);
        }
        Ok(())
    }

    fn disconnect_connections(&mut self, now: u64) {
        for id in self.connections.keys().copied().collect::<Vec<_>>() {
            if let Err(error) = self.disconnect_connection(id, now) {
                tracing::warn!(%error, "移除 TS6 连接失败");
            }
        }
    }

    fn handle_resync(&mut self, request: SourceResyncRequest) {
        if request.source != DataSourceKind::Ts6 {
            return;
        }
        self.arbiter_session_id = Some(request.session_id);
        if !is_post_auth_state(self.auth_state.state)
            || self.active_gen.is_none()
            || !self.session.is_ready()
        {
            return;
        }
        let now = self.now_ms();
        let snapshot = self.session.view(now).into_snapshot(request.session_id, 0);
        if let Err(error) = self
            .coordinator
            .submit_snapshot(DataSourceKind::Ts6, snapshot)
        {
            tracing::warn!(%error, "响应仲裁器重同步请求失败");
        }
    }

    fn reset_session_state(&mut self) {
        let now = self.now_ms();
        let _ = self.session.disconnect(now);
        self.disconnect_connections(now);
        self.arbiter_session_id = None;
    }

    async fn handle_repair(&mut self) -> Result<(), Ts6RuntimeError> {
        let client_awaiting = self
            .client
            .as_ref()
            .is_some_and(|client| client.status().state == Ts6AuthState::AwaitingApproval);
        if self.auth_state.state == Ts6AuthState::AwaitingApproval || client_awaiting {
            return Err(Ts6RuntimeError::AwaitingApproval);
        }
        let Some(client) = &self.client else {
            return Err(Ts6RuntimeError::Unavailable);
        };
        match client.repair_with_barrier().await {
            Ok(barrier) => {
                self.reset_session_state();
                self.active_gen = None;
                self.auth_state = AuthStatus::default();
                self.min_accepted_gen = self.min_accepted_gen.max(barrier.saturating_add(1));
                self.publish_status();
                self.drain_stale_events();
                Ok(())
            }
            Err(AuthError::AwaitingApproval) => Err(Ts6RuntimeError::AwaitingApproval),
            Err(AuthError::RepairInProgress) => Err(Ts6RuntimeError::RepairInProgress),
            Err(AuthError::KeyClearFailed) => {
                tracing::warn!("清除本地 TS6 授权密钥失败，未继续发起重新配对");
                self.reset_session_state();
                self.active_gen = None;
                if let Some(client) = &self.client {
                    self.auth_state = client.status();
                }
                if self.auth_state.last_error.is_none() {
                    self.auth_state.last_error = Some(
                        "清除本地 TS6 授权密钥失败，未发起重新配对（分类码：KEY_CLEAR_FAILED）"
                            .into(),
                    );
                }
                self.last_status = None;
                self.publish_status();
                Err(Ts6RuntimeError::KeyClearFailed)
            }
            Err(error) => {
                tracing::warn!(%error, "发起 TS6 重新配对失败");
                Err(Ts6RuntimeError::Unavailable)
            }
        }
    }

    async fn pause(&mut self, port: u16) {
        // 拒绝授权后仍须显式重新配对，切换来源不能绕过该状态。
        let rejected = self
            .client
            .as_ref()
            .map(Ts6AuthClient::status)
            .filter(|s| s.state == Ts6AuthState::Rejected);
        self.stop_client().await;
        self.config.port = port;
        self.applied_port.store(port, Ordering::Release);
        self.reset_session_state();
        let previous = std::mem::take(&mut self.auth_state);
        self.publish_status();
        if let Some(status) =
            rejected.or_else(|| (previous.state == Ts6AuthState::Rejected).then_some(previous))
        {
            self.auth_state = status;
        }
    }

    async fn handle_set_port(&mut self, port: u16) -> Result<(), Ts6RuntimeError> {
        if port == 0 {
            return Err(Ts6RuntimeError::InvalidPort);
        }
        if self.config.port == port && self.client.is_some() {
            self.applied_port.store(port, Ordering::Release);
            return Ok(());
        }
        let client_status = self.client.as_ref().map(Ts6AuthClient::status);
        let was_rejected = self.auth_state.state == Ts6AuthState::Rejected
            || client_status
                .as_ref()
                .is_some_and(|status| status.state == Ts6AuthState::Rejected);
        let preserved_error = if was_rejected {
            self.auth_state
                .last_error
                .clone()
                .or_else(|| client_status.and_then(|status| status.last_error))
        } else {
            None
        };

        self.stop_client().await;
        self.config.port = port;
        self.reset_session_state();
        self.min_accepted_gen = 0;

        let result = if was_rejected {
            self.start_client_with_initial_status(Ts6AuthState::Rejected, preserved_error)
        } else {
            self.auth_state = AuthStatus::default();
            self.publish_status();
            self.start_client_with_initial_status(Ts6AuthState::Disconnected, None)
        };
        if result.is_ok() {
            self.applied_port.store(port, Ordering::Release);
        }
        result
    }

    async fn stop_client(&mut self) {
        self.events_open = false;
        self.auth_rx = None;
        self.active_gen = None;
        if let Some(client) = self.client.take() {
            client.shutdown().await;
        }
    }
}

enum Wake {
    Command(Option<RuntimeCommand>),
    AuthEvent(Option<Ts6AuthEvent>),
    AuthWatch(Result<(), watch::error::RecvError>),
}

async fn run_supervisor(
    coordinator: Arc<SourceCoordinator>,
    config: Ts6AuthConfig,
    key_store: Ts6ApiKeyStore,
    applied_port: Arc<AtomicU16>,
    mut command_rx: mpsc::UnboundedReceiver<RuntimeCommand>,
    enabled: bool,
) {
    let mut driver = Driver::new(coordinator, config, key_store, applied_port);
    if enabled {
        driver.start_client();
    }

    loop {
        let wake = tokio::select! {
            biased;
            command = command_rx.recv() => Wake::Command(command),
            event = async {
                match driver.client.as_mut() {
                    Some(client) if driver.events_open => client.events().recv().await,
                    _ => std::future::pending::<Option<Ts6AuthEvent>>().await,
                }
            } => Wake::AuthEvent(event),
            changed = async {
                match driver.auth_rx.as_mut() {
                    Some(rx) => rx.changed().await,
                    None => std::future::pending::<Result<(), watch::error::RecvError>>().await,
                }
            } => Wake::AuthWatch(changed),
        };

        match wake {
            Wake::Command(Some(RuntimeCommand::Stop)) | Wake::Command(None) => {
                driver.stop_client().await;
                driver.reset_session_state();
                driver.auth_state = AuthStatus::default();
                driver.publish_status();
                break;
            }
            Wake::Command(Some(RuntimeCommand::Repair { reply })) => {
                let result = driver.handle_repair().await;
                let _ = reply.send(result);
            }
            Wake::Command(Some(RuntimeCommand::Configure {
                enabled,
                port,
                reply,
            })) => {
                let result = if enabled {
                    driver.handle_set_port(port).await
                } else {
                    driver.pause(port).await;
                    Ok(())
                };
                let _ = reply.send(result);
            }
            Wake::Command(Some(RuntimeCommand::Resync(request))) => {
                driver.handle_resync(request);
            }
            Wake::AuthEvent(Some(event)) => driver.handle_auth_event(event),
            Wake::AuthEvent(None) => {
                driver.events_open = false;
            }
            Wake::AuthWatch(Ok(())) => driver.handle_auth_watch_update(),
            Wake::AuthWatch(Err(_)) => driver.handle_watch_closed(),
        }
    }
    tracing::info!("TS6 运行时适配器已停止");
}

#[cfg(all(test, windows))]
mod tests {
    use std::{
        env, fs,
        future::Future,
        io,
        path::{Path, PathBuf},
        pin::Pin,
        sync::{
            atomic::{AtomicU64, AtomicUsize, Ordering},
            Arc, Mutex,
        },
        time::{Duration, Instant as StdInstant},
    };

    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use tokio::{
        net::{TcpListener, TcpStream},
        sync::{mpsc as test_mpsc, Notify},
        task::JoinHandle,
    };
    use tokio_tungstenite::{accept_async, tungstenite::Message, WebSocketStream};

    use super::*;
    use crate::{
        domain::{
            ChannelActivityEvent, DataSourceMode, DecimalId, SourceStatus, SyncState, TalkStatus,
            Ts6AuthState, VoiceDeltaEvent, VoiceSnapshot,
        },
        security::Ts6ApiKeyStore,
        sources::{
            coordinator::SourceCoordinator,
            mock::{MockEngine, MockPreset},
            status::PreferredSource,
            ts6::auth::{BackoffPolicy, FixedJitter},
        },
        voice::{VoiceEvent, VoiceStateStore},
    };

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> io::Result<Self> {
            loop {
                let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let path = env::temp_dir().join(format!(
                    "teamspeak-overlay-runtime-test-{}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Recorded {
        Snapshot(VoiceSnapshot),
        Delta(VoiceDeltaEvent),
        Activity(ChannelActivityEvent),
        Status(SourceStatus),
    }

    fn recorded_store() -> (Arc<VoiceStateStore>, Arc<Mutex<Vec<Recorded>>>) {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&recorded);
        let store = VoiceStateStore::new(move |event| {
            let item = match event {
                VoiceEvent::Snapshot { snapshot, .. } => Recorded::Snapshot(snapshot.clone()),
                VoiceEvent::Delta { delta, .. } => Recorded::Delta(delta.clone()),
                VoiceEvent::Activity(activity) => Recorded::Activity(activity.clone()),
                VoiceEvent::SourceStatus(status) => Recorded::Status(status.clone()),
            };
            if let Ok(mut guard) = sink.lock() {
                guard.push(item);
            }
        });
        (Arc::new(store), recorded)
    }

    fn activities(recorded: &Arc<Mutex<Vec<Recorded>>>) -> Vec<ChannelActivityEvent> {
        recorded
            .lock()
            .expect("读取事件记录失败")
            .iter()
            .filter_map(|item| match item {
                Recorded::Activity(activity) => Some(activity.clone()),
                _ => None,
            })
            .collect()
    }

    fn test_auth_config(port: u16) -> Ts6AuthConfig {
        Ts6AuthConfig {
            port,
            connect_timeout: Duration::from_secs(2),
            auth_timeout: Duration::from_secs(2),
            backoff: BackoffPolicy {
                base_ms: 80,
                max_ms: 320,
                jitter_ratio: 0.20,
            },
            jitter: Arc::new(FixedJitter(0.0)),
        }
    }

    type ServerFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
    type ServerHandler =
        Arc<dyn Fn(WebSocketStream<TcpStream>, usize) -> ServerFuture + Send + Sync>;

    struct TestServer {
        port: u16,
        accepts: Arc<AtomicUsize>,
        task: JoinHandle<()>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_server(handler: ServerHandler) -> io::Result<TestServer> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepts);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let index = counter.fetch_add(1, Ordering::SeqCst);
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    if let Ok(socket) = accept_async(stream).await {
                        handler(socket, index).await;
                    }
                });
            }
        });
        Ok(TestServer {
            port,
            accepts,
            task,
        })
    }

    async fn read_json(socket: &mut WebSocketStream<TcpStream>) -> Option<Value> {
        for _ in 0..5 {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).ok(),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => continue,
            }
        }
        None
    }

    async fn drain_until_close(socket: &mut WebSocketStream<TcpStream>) {
        while let Some(frame) = socket.next().await {
            match frame {
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    async fn send_frame(socket: &mut WebSocketStream<TcpStream>, frame: Value) {
        let _ = socket.send(Message::Text(frame.to_string().into())).await;
    }

    fn auth_ready_frame(
        api_key: Option<&str>,
        connection_id: u64,
        self_client: (u64, &str),
        peer_client: (u64, &str),
        channel: (u64, &str),
    ) -> Value {
        let (self_client_id, self_nickname) = self_client;
        let (peer_client_id, peer_nickname) = peer_client;
        let (channel_id, channel_name) = channel;
        let mut payload = json!({
            "currentConnectionId": connection_id,
            "connections": [{
                "id": connection_id,
                "clientId": self_client_id,
                "status": 4,
                "properties": {"name": "Test Server"},
                "channelInfos": {
                    "rootChannels": [{
                        "id": channel_id.to_string(),
                        "parentId": "0",
                        "properties": {"name": channel_name}
                    }]
                },
                "clientInfos": [
                    {
                        "id": self_client_id,
                        "channelId": channel_id.to_string(),
                        "properties": {
                            "nickname": self_nickname,
                            "inputHardware": true,
                            "inputDeactivated": false,
                            "inputMuted": false
                        }
                    },
                    {
                        "id": peer_client_id,
                        "channelId": channel_id.to_string(),
                        "properties": {
                            "nickname": peer_nickname,
                            "inputHardware": true,
                            "inputDeactivated": false,
                            "inputMuted": true
                        }
                    }
                ]
            }]
        });
        if let Some(key) = api_key {
            payload["apiKey"] = json!(key);
        }
        json!({"type": "auth", "status": {"code": 0, "message": "ok"}, "payload": payload})
    }

    #[test]
    fn cleared_current_hint_restores_first_ready_connection() {
        let (store, coordinator, _) = setup_coordinator(DataSourceMode::Ts6, PreferredSource::Ts6);
        coordinator
            .apply_voice_config(
                DataSourceMode::Ts6,
                PreferredSource::Ts6,
                Default::default(),
            )
            .unwrap();
        let directory = TestDirectory::new().unwrap();
        let mut driver = Driver::new(
            coordinator,
            test_auth_config(5899),
            Ts6ApiKeyStore::in_directory(directory.path()),
            Arc::new(AtomicU16::new(5899)),
        );
        driver.active_gen = Some(1);
        driver.auth_state.state = Ts6AuthState::Authenticated;
        let mut send = |frame: Value| {
            driver.handle_frame(Ts6Frame {
                connection_gen: 1,
                payload: frame.to_string(),
            })
        };
        let mut auth = auth_ready_frame(None, 1, (1, "Self A"), (2, "Peer A"), (4, "A"));
        auth["payload"]["connections"].as_array_mut().unwrap().push(
            auth_ready_frame(None, 2, (1, "Self B"), (2, "Peer B"), (4, "B"))["payload"]
                ["connections"][0]
                .take(),
        );
        send(auth);
        for (id, expected) in [
            (json!(2), "B"),
            (json!(0), "A"),
            (json!(2), "B"),
            (Value::Null, "A"),
        ] {
            send(json!({"type":"currentConnectionIdChanged","payload":{"connectionId":id}}));
            let snapshot = store.collection_snapshot().unwrap();
            assert_eq!(snapshot.groups.len(), 1);
            assert_eq!(
                snapshot.groups[0].snapshot.channel_name.as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn ms04_two_ready_ts6_connections_keep_members_activity_and_mic_evidence_isolated() {
        use crate::domain::{MultiServerLayout, VoiceCollectionLayout};
        use crate::voice::CollectionVoiceEvent;

        let activity = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&activity);
        let store = Arc::new(VoiceStateStore::with_collection_publisher(
            |_| {},
            move |event| {
                if let CollectionVoiceEvent::Activity(event) = event {
                    recorded
                        .lock()
                        .unwrap()
                        .push(serde_json::to_value(event).unwrap());
                }
            },
        ));
        let coordinator = Arc::new(SourceCoordinator::new(Arc::clone(&store)));
        coordinator.initialize().unwrap();
        coordinator
            .apply_voice_config(
                DataSourceMode::Auto,
                PreferredSource::Ts6,
                VoiceCollectionLayout {
                    multi_server: MultiServerLayout {
                        enabled: true,
                        ..MultiServerLayout::default()
                    },
                    ..VoiceCollectionLayout::default()
                },
            )
            .unwrap();
        let directory = TestDirectory::new().unwrap();
        let mut driver = Driver::new(
            Arc::clone(&coordinator),
            test_auth_config(5899),
            Ts6ApiKeyStore::in_directory(directory.path()),
            Arc::new(AtomicU16::new(5899)),
        );
        driver.active_gen = Some(1);
        driver.auth_state.state = Ts6AuthState::Authenticated;
        let send = |driver: &mut Driver, frame: Value| {
            driver.handle_frame(Ts6Frame {
                connection_gen: 1,
                payload: frame.to_string(),
            });
        };
        let mut auth = auth_ready_frame(None, 41, (1, "Self A"), (2, "Peer A"), (4, "A"));
        let mut second = auth_ready_frame(None, 17, (1, "Self B"), (2, "Peer B"), (4, "B"))
            ["payload"]["connections"][0]
            .take();
        second["clientInfos"][0]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("inputDeactivated");
        auth["payload"]["connections"]
            .as_array_mut()
            .unwrap()
            .push(second);
        send(&mut driver, auth);

        let collection = store.collection_snapshot().unwrap();
        assert_eq!(collection.groups.len(), 2);
        let a = collection
            .groups
            .iter()
            .find(|group| group.snapshot.channel_name.as_deref() == Some("A"))
            .unwrap()
            .key
            .clone();
        let b = collection
            .groups
            .iter()
            .find(|group| group.snapshot.channel_name.as_deref() == Some("B"))
            .unwrap()
            .key
            .clone();
        let group = |key: &ConnectionKey| store.connection_baseline(key).unwrap().unwrap();
        let peer = |key: &ConnectionKey| {
            group(key)
                .snapshot
                .members
                .into_iter()
                .find(|member| !member.is_self)
                .unwrap()
        };
        assert_eq!(peer(&a).nickname, "Peer A");
        assert_eq!(peer(&b).nickname, "Peer B");
        assert_ne!(peer(&a).id, peer(&b).id);
        assert_eq!(peer(&b).id, format!("ts6:{}:2", b.connection_id.0));
        assert_eq!(group(&a).mic_evidence, MicEvidence::None);
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);
        assert_eq!(store.source_status().unwrap().ts6.ready_connection_count, 2);

        send(
            &mut driver,
            json!({"type":"clientPropertiesUpdated","payload":{
                "connectionId":17,"clientId":2,"properties":{"nickname":"Peer B renamed","inputMuted":false}
            }}),
        );
        send(
            &mut driver,
            json!({"type":"talkStatusChanged","payload":{
                "connectionId":17,"clientId":2,"status":1,"isWhisper":true
            }}),
        );
        assert_eq!(driver.session.current_connection_id(), Some(41));
        assert_eq!(peer(&a).talk_status, TalkStatus::Silent);
        assert!(peer(&a).input_muted);
        assert_eq!(peer(&b).nickname, "Peer B renamed");
        assert!(!peer(&b).input_muted);
        assert_eq!(peer(&b).talk_status, TalkStatus::Whispering);
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);

        // Same clientId ordinary start/stop on B must not downgrade the confirmed
        // whisper to plain talking nor touch A's identically numbered member.
        send(
            &mut driver,
            json!({"type":"talkStatusChanged","payload":{
                "connectionId":17,"clientId":2,"status":1,"isWhisper":false
            }}),
        );
        assert_eq!(peer(&a).talk_status, TalkStatus::Silent);
        assert_eq!(peer(&b).talk_status, TalkStatus::Whispering);
        send(
            &mut driver,
            json!({"type":"talkStatusChanged","payload":{
                "connectionId":17,"clientId":2,"status":0,"isWhisper":false
            }}),
        );
        assert_eq!(peer(&a).talk_status, TalkStatus::Silent);
        assert_eq!(peer(&b).talk_status, TalkStatus::Silent);

        let self_flag = |driver: &mut Driver, flag: &str, value: Value| {
            send(
                driver,
                json!({"type":"clientSelfPropertyUpdated","payload":{
                    "connectionId":17,"flag":flag,"newValue":value
                }}),
            )
        };
        self_flag(&mut driver, "inputDeactivated", json!(false));
        assert_eq!(group(&a).mic_evidence, MicEvidence::None);
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);
        self_flag(&mut driver, "inputMuted", json!(true));
        assert_eq!(group(&a).mic_evidence, MicEvidence::Medium);
        self_flag(&mut driver, "inputMuted", Value::Null);
        assert_eq!(group(&a).mic_evidence, MicEvidence::None);
        send(
            &mut driver,
            json!({"type":"talkStatusChanged","payload":{
                "connectionId":17,"clientId":1,"status":1,"isWhisper":true
            }}),
        );
        assert_eq!(group(&b).mic_evidence, MicEvidence::High);
        self_flag(&mut driver, "inputMuted", json!(true));
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);
        assert_eq!(group(&a).mic_evidence, MicEvidence::None);
        self_flag(&mut driver, "inputMuted", json!(false));
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);

        send(
            &mut driver,
            json!({"type":"clientMoved","payload":{
                "connectionId":17,"clientId":2,"newChannelId":"0"
            }}),
        );
        send(
            &mut driver,
            json!({"type":"clientMoved","payload":{
                "connectionId":17,"clientId":2,"newChannelId":"4","properties":{"nickname":"Peer B new"}
            }}),
        );
        assert_eq!(peer(&a).nickname, "Peer A");
        assert_eq!(peer(&b).nickname, "Peer B new");
        assert_eq!(peer(&b).talk_status, TalkStatus::Silent);
        let events = activity.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        for event in &events {
            assert_eq!(event["key"], serde_json::to_value(&b).unwrap());
        }

        let a_cursor = group(&a).cursor();
        let b_cursor = group(&b).cursor();
        send(
            &mut driver,
            json!({"type":"clientMoved","payload":{
                "connectionId":17,"clientId":1,"newChannelId":"5"
            }}),
        );
        assert_eq!(group(&a).cursor(), a_cursor);
        assert_ne!(group(&b).cursor().session_id, b_cursor.session_id);
        assert_eq!(group(&b).mic_evidence, MicEvidence::None);
        assert_eq!(activity.lock().unwrap().len(), 2);

        send(
            &mut driver,
            json!({"type":"connectStatusChanged","payload":{
                "connectionId":17,"status":0
            }}),
        );
        assert!(group(&b).reconnecting);
        assert_eq!(group(&a).cursor().session_id, a_cursor.session_id);
        assert_eq!(peer(&a).nickname, "Peer A");
        assert_eq!(group(&a).mic_evidence, MicEvidence::Medium);
        assert_eq!(store.source_status().unwrap().ts6.ready_connection_count, 1);

        send(
            &mut driver,
            json!({"type":"connectStatusChanged","payload":{
                "connectionId":17,"status":2,"info":{"clientId":1}
            }}),
        );
        let status = store.source_status().unwrap().ts6;
        assert!(status.ready && status.syncing);
        assert_eq!(status.ready_connection_count, 1);
        assert_eq!(group(&a).mic_evidence, MicEvidence::None);
    }

    #[test]
    fn def004_late_join_without_subscription_builds_a_silent_connection_baseline() {
        use crate::domain::{MultiServerLayout, VoiceCollectionLayout};
        use crate::voice::CollectionVoiceEvent;

        let activity = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&activity);
        let store = Arc::new(VoiceStateStore::with_collection_publisher(
            |_| {},
            move |event| {
                if let CollectionVoiceEvent::Activity(event) = event {
                    recorded
                        .lock()
                        .unwrap()
                        .push(serde_json::to_value(event).unwrap());
                }
            },
        ));
        let coordinator = Arc::new(SourceCoordinator::new(Arc::clone(&store)));
        coordinator.initialize().unwrap();
        coordinator
            .apply_voice_config(
                DataSourceMode::Auto,
                PreferredSource::Ts6,
                VoiceCollectionLayout {
                    multi_server: MultiServerLayout {
                        enabled: true,
                        ..MultiServerLayout::default()
                    },
                    ..VoiceCollectionLayout::default()
                },
            )
            .unwrap();
        let directory = TestDirectory::new().unwrap();
        let mut driver = Driver::new(
            coordinator,
            test_auth_config(5899),
            Ts6ApiKeyStore::in_directory(directory.path()),
            Arc::new(AtomicU16::new(5899)),
        );
        driver.apply_auth_status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        });
        let send = |driver: &mut Driver, generation, frame: Value| {
            driver.handle_frame(Ts6Frame {
                connection_gen: generation,
                payload: frame.to_string(),
            });
        };
        let status = |code, info| {
            json!({"type":"connectStatusChanged","payload":{
                "connectionId":17,"status":code,"info":info
            }})
        };
        let channels = |id: &str| {
            json!({"type":"channels","payload":{"connectionId":17,"info":{
                "rootChannels":[{"id":id,"properties":{"name":"B"}}]
            }}})
        };
        let moved = |id, channel: &str, name: &str| {
            json!({"type":"clientMoved","payload":{
                "connectionId":17,"clientId":id,"oldChannelId":"0","newChannelId":channel,
                "properties":{"nickname":name}
            }})
        };
        let subscription = json!({"type":"channelsSubscribed","payload":{"connectionId":17}});
        let self_info = json!({"clientId":1});
        let auth = || {
            let mut frame = auth_ready_frame(None, 41, (1, "Self A"), (2, "Peer A"), (4, "A"));
            frame["payload"]["connections"][0]["clientInfos"][0]["properties"]["inputMuted"] =
                json!(true);
            frame
        };
        let ready_count = || store.source_status().unwrap().ts6.ready_connection_count;
        send(&mut driver, 1, auth());
        let a = store.collection_snapshot().unwrap().groups[0].key.clone();
        let group = |key: &ConnectionKey| store.connection_baseline(key).unwrap().unwrap();
        let a_cursor = group(&a).cursor();
        assert_eq!(ready_count(), 1);

        send(&mut driver, 1, status(1, Value::Null));
        send(&mut driver, 1, status(2, self_info.clone()));
        send(&mut driver, 1, status(3, self_info.clone()));
        send(&mut driver, 1, status(4, self_info.clone()));
        assert_eq!(ready_count(), 1);
        send(&mut driver, 1, channels("5"));
        send(&mut driver, 1, moved(2, "4", "Peer B"));
        assert_eq!(ready_count(), 1);
        send(&mut driver, 1, moved(1, "4", "Self B"));
        send(
            &mut driver,
            1,
            json!({"type":"channelPropertiesUpdated","payload":{
                "connectionId":17,"channelId":"4","properties":{"name":"B"}
            }}),
        );
        send(
            &mut driver,
            1,
            json!({"type":"subscriptionComplete","payload":{"connectionId":17}}),
        );
        assert_eq!(ready_count(), 1, "属性事件和未知事件均不能补齐频道列表");

        send(&mut driver, 1, channels("4"));
        assert_eq!(ready_count(), 2);
        let b = driver.connections[&17].key.clone();
        let initial = group(&b);
        assert_eq!(initial.snapshot.members.len(), 2);
        assert_eq!(group(&a).cursor(), a_cursor);
        assert!(activity.lock().unwrap().is_empty());

        send(&mut driver, 1, moved(3, "4", "Late B"));
        let with_late = group(&b);
        assert_eq!(with_late.snapshot.members.len(), 3);
        assert_eq!(with_late.cursor().session_id, initial.cursor().session_id);
        assert_eq!(with_late.cursor().revision, initial.cursor().revision);
        assert!(with_late.cursor().sequence > initial.cursor().sequence);
        send(
            &mut driver,
            1,
            json!({"type":"talkStatusChanged","payload":{
                "connectionId":17,"clientId":3,"status":1,"isWhisper":false
            }}),
        );
        assert!(group(&b).snapshot.members.iter().any(|member| {
            member.nickname == "Late B" && member.talk_status == TalkStatus::Talking
        }));
        send(&mut driver, 1, moved(3, "0", "Late B"));
        assert_eq!(group(&b).snapshot.members.len(), 2);
        assert!(activity.lock().unwrap().is_empty());

        send(&mut driver, 1, status(0, Value::Null));
        send(&mut driver, 1, channels("4"));
        send(&mut driver, 1, moved(2, "4", "Stale B"));
        send(&mut driver, 1, subscription.clone());
        assert_eq!(ready_count(), 1);
        send(&mut driver, 1, status(1, Value::Null));
        send(&mut driver, 1, status(4, self_info.clone()));
        send(&mut driver, 1, moved(1, "4", "Self B"));
        assert_eq!(ready_count(), 1);
        send(&mut driver, 1, channels("4"));
        assert_eq!(ready_count(), 2);
        let b = driver.connections[&17].key.clone();
        assert_eq!(group(&b).snapshot.members.len(), 1);
        assert_eq!(group(&a).cursor(), a_cursor);

        send(&mut driver, 1, moved(1, "5", "Self B"));
        assert_eq!(ready_count(), 1);
        send(&mut driver, 1, channels("5"));
        assert_eq!(ready_count(), 2);
        send(&mut driver, 1, moved(3, "5", "Late B"));
        assert_eq!(group(&b).snapshot.members.len(), 2);
        assert!(activity.lock().unwrap().is_empty());

        let before_subscription = group(&b).cursor();
        send(&mut driver, 1, subscription.clone());
        assert_eq!(group(&b).cursor(), before_subscription);
        send(&mut driver, 1, moved(2, "5", "Peer B"));
        let b_key = serde_json::to_value(&b).unwrap();
        assert_eq!(activity.lock().unwrap()[0]["key"], b_key);
        assert_eq!(activity.lock().unwrap().len(), 1);
        send(&mut driver, 1, channels("4"));
        send(&mut driver, 1, moved(1, "4", "Self B"));
        assert_eq!(group(&b).snapshot.channel_id, Some(DecimalU64(4)));
        assert_eq!(group(&b).snapshot.members.len(), 1);
        let switched = group(&b).cursor();
        send(&mut driver, 1, subscription);
        assert_eq!(group(&b).cursor(), switched);
        assert_eq!(activity.lock().unwrap().len(), 1);
        assert_eq!(group(&a).cursor(), a_cursor);

        for (generation, state) in [
            (1, Ts6AuthState::Disconnected),
            (2, Ts6AuthState::Authenticated),
        ] {
            driver.apply_auth_status(AuthStatus {
                connection_gen: generation,
                state,
                last_error: None,
            });
        }
        send(&mut driver, 2, auth());
        send(&mut driver, 2, status(4, self_info));
        send(&mut driver, 1, channels("4"));
        send(&mut driver, 1, moved(1, "4", "Stale B"));
        assert_eq!(ready_count(), 1);
    }

    #[test]
    fn ms_t08_replays_synthetic_double_server_frames_through_scoped_output() {
        let fixture = include_str!(
            "../../../../docs/fixtures/ts6/v1.1-probe/synthetic-multiserver-probe.ndjson"
        );
        let mut session = Ts6Session::new_for_synthetic_fixture_replay();
        let mut background_updates = 0;
        for line in fixture.lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            if row["kind"] != "receive" {
                continue;
            }
            let output = session.handle_connection_json(
                row["elapsedMs"].as_u64().unwrap(),
                &row["frame"].to_string(),
            );
            if output.reauthenticated {
                assert_eq!(session.ready_count(), 2);
                assert_eq!(session.mic_evidence(1), MicEvidence::Medium);
            }
            if let Some((5, ConnectionOutput::Delta(_))) = output.change {
                background_updates += 1;
            }
        }
        assert!(background_updates >= 3);
        assert_eq!(session.ready_count(), 2);
    }

    async fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
        let deadline = StdInstant::now() + Duration::from_secs(5);
        loop {
            if condition() {
                return;
            }
            if StdInstant::now() >= deadline {
                panic!("等待 {what} 超时");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn setup_coordinator(
        mode: DataSourceMode,
        preferred: PreferredSource,
    ) -> (
        Arc<VoiceStateStore>,
        Arc<SourceCoordinator>,
        Arc<Mutex<Vec<Recorded>>>,
    ) {
        let (store, recorded) = recorded_store();
        let coordinator = Arc::new(SourceCoordinator::with_options(
            Arc::clone(&store),
            mode,
            preferred,
        ));
        coordinator.initialize().expect("初始化协调器失败");
        (store, coordinator, recorded)
    }

    fn spawn_runtime(
        coordinator: &Arc<SourceCoordinator>,
        port: u16,
        directory: &TestDirectory,
    ) -> (Ts6Runtime, Ts6ApiKeyStore) {
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        let runtime = Ts6Runtime::spawn(
            Arc::clone(coordinator),
            test_auth_config(port),
            key_store.clone(),
        )
        .expect("启动 TS6 运行时失败");
        (runtime, key_store)
    }

    fn member_ids(snapshot: &VoiceSnapshot) -> Vec<&str> {
        snapshot
            .members
            .iter()
            .map(|member| member.id.as_str())
            .collect()
    }

    #[tokio::test]
    async fn t601_late_join_syncs_staged_events_into_ready_and_drives_store() {
        let directory = TestDirectory::new().unwrap();
        let go = Arc::new(Notify::new());
        let handler: ServerHandler = {
            let go = Arc::clone(&go);
            Arc::new(move |mut socket, _| {
                let go = Arc::clone(&go);
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "auth",
                            "status": {"code": 0, "message": "ok"},
                            "payload": {
                                "apiKey": "staged-key",
                                "connections": [],
                                "currentConnectionId": 0
                            }
                        }),
                    )
                    .await;
                    go.notified().await;
                    send_frame(
                        &mut socket,
                        json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 1}}),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "connectStatusChanged",
                            "payload": {
                                "connectionId": 1,
                                "status": 2,
                                "info": {"clientId": 10, "serverName": "Home"}
                            }
                        }),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 3, "info": {"clientId": 10}}}),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 4, "info": {"clientId": 10}}}),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "channels",
                            "payload": {
                                "connectionId": 1,
                                "info": {
                                    "rootChannels": [{
                                        "id": "1",
                                        "parentId": "0",
                                        "properties": {"name": "Lobby"}
                                    }]
                                }
                            }
                        }),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "clientMoved",
                            "payload": {
                                "connectionId": 1,
                                "clientId": 10,
                                "newChannelId": "1",
                                "properties": {
                                    "nickname": "Self",
                                    "inputHardware": true,
                                    "inputDeactivated": false
                                }
                            }
                        }),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "clientMoved",
                            "payload": {
                                "connectionId": 1,
                                "clientId": 11,
                                "newChannelId": "1",
                                "properties": {
                                    "nickname": "Alice",
                                    "inputHardware": true,
                                    "inputDeactivated": false
                                }
                            }
                        }),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({"type": "channelsSubscribed", "payload": {"connectionId": 1}}),
                    )
                    .await;
                    send_frame(
                        &mut socket,
                        json!({
                            "type": "talkStatusChanged",
                            "payload": {
                                "connectionId": 1,
                                "clientId": 11,
                                "isWhisper": false,
                                "status": 1
                            }
                        }),
                    )
                    .await;
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);

        wait_until(
            || {
                coordinator.source_status().is_ok_and(|status| {
                    status.ts6.auth_state == Ts6AuthState::Synchronizing
                        && !status.ts6.ready
                        && !status.ts6.in_server
                })
            },
            "TS6 授权成功并等待入服",
        )
        .await;
        assert_eq!(store.snapshot().unwrap().source, DataSourceKind::None);

        go.notify_one();
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                let status = coordinator.source_status().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && snapshot.members[1].talk_status == TalkStatus::Talking
                    && status.ts6.auth_state == Ts6AuthState::Ready
                    && status.ts6.ready
                    && status.ts6.in_server
                    && status.active_source == DataSourceKind::Ts6
            },
            "TS6 分阶段同步进入 Ready 并接收增量",
        )
        .await;
        let snapshot = store.snapshot().unwrap();
        assert_eq!(member_ids(&snapshot), vec!["ts6:1:10", "ts6:1:11"]);
        assert_eq!(snapshot.channel_name.as_deref(), Some("Lobby"));
        assert!(snapshot.members[0].is_self);
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts6
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn t602_existing_server_auth_snapshot_becomes_ready_immediately() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("snapshot-key"),
                        1,
                        (7, "Self"),
                        (8, "Bob"),
                        (5, "Game"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);

        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                let status = coordinator.source_status().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && status.ts6.auth_state == Ts6AuthState::Ready
                    && status.ts6.ready
            },
            "TS6 auth 初始快照就绪",
        )
        .await;
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.connection_id, Some(DecimalId(1)));
        assert_eq!(snapshot.self_client_id, Some(DecimalId(7)));
        assert_eq!(member_ids(&snapshot), vec!["ts6:1:7", "ts6:1:8"]);
        assert_eq!(snapshot.channel_name.as_deref(), Some("Game"));
        assert!(snapshot.members[1].input_muted);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn t603_abnormal_close_rejects_without_retry_and_repair_pairs_again() {
        let directory = TestDirectory::new().unwrap();
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<(usize, Value)>();
        let drop_notify = Arc::new(Notify::new());
        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            let drop_notify = Arc::clone(&drop_notify);
            Arc::new(move |mut socket, index| {
                let request_tx = request_tx.clone();
                let drop_notify = Arc::clone(&drop_notify);
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send((index, request));
                    }
                    if index == 0 {
                        drop_notify.notified().await;
                        drop(socket);
                    } else {
                        send_frame(
                            &mut socket,
                            auth_ready_frame(
                                Some("paired-key"),
                                2,
                                (12, "PairedSelf"),
                                (13, "PairedPeer"),
                                (9, "Repaired"),
                            ),
                        )
                        .await;
                        drain_until_close(&mut socket).await;
                    }
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, key_store) = spawn_runtime(&coordinator, server.port, &directory);

        let (first_index, first_request) =
            tokio::time::timeout(Duration::from_secs(3), request_rx.recv())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(first_index, 0);
        assert_eq!(first_request["payload"]["content"]["apiKey"], "");

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::AwaitingApproval)
            },
            "进入等待授权",
        )
        .await;
        drop_notify.notify_one();
        wait_until(
            || {
                coordinator.source_status().is_ok_and(|status| {
                    status.ts6.auth_state == Ts6AuthState::Rejected
                        && status.ts6.last_error.is_some()
                })
            },
            "进入 Rejected",
        )
        .await;
        tokio::time::sleep(Duration::from_millis(220)).await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        assert!(request_rx.try_recv().is_err());
        assert_eq!(
            store.source_status().unwrap().active_source,
            DataSourceKind::None
        );

        runtime.repair().await.unwrap();
        let (second_index, second_request) =
            tokio::time::timeout(Duration::from_secs(3), request_rx.recv())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(second_index, 1);
        assert_eq!(second_request["payload"]["content"]["apiKey"], "");
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                let status = coordinator.source_status().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && status.ts6.auth_state == Ts6AuthState::Ready
                    && status.ts6.ready
            },
            "重新配对后恢复 Ready",
        )
        .await;
        assert_eq!(key_store.load().unwrap(), Some("paired-key".to_string()));
        let snapshot = store.snapshot().unwrap();
        assert_eq!(member_ids(&snapshot), vec!["ts6:2:12", "ts6:2:13"]);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn t604_dual_server_switch_and_client_id_reuse_stay_isolated() {
        let directory = TestDirectory::new().unwrap();
        let (frame_tx, frame_rx) = test_mpsc::unbounded_channel::<Value>();
        let receiver_holder = Arc::new(Mutex::new(Some(frame_rx)));
        let handler: ServerHandler = {
            let receiver_holder = Arc::clone(&receiver_holder);
            Arc::new(move |mut socket, _| {
                let maybe_rx = receiver_holder
                    .lock()
                    .ok()
                    .and_then(|mut guard| guard.take());
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("dual-key"),
                            1,
                            (10, "SelfA"),
                            (11, "AliceA"),
                            (1, "Alpha"),
                        ),
                    )
                    .await;
                    if let Some(mut rx) = maybe_rx {
                        while let Some(frame) = rx.recv().await {
                            send_frame(&mut socket, frame).await;
                        }
                    }
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);

        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.connection_id == Some(DecimalId(1))
                    && snapshot.members.len() == 2
            },
            "服务器 A 就绪",
        )
        .await;
        let session_a = store.snapshot().unwrap().session_id;

        for frame in [
            json!({"type": "connectStatusChanged", "payload": {"connectionId": 2, "status": 1}}),
            json!({
                "type": "connectStatusChanged",
                "payload": {
                    "connectionId": 2,
                    "status": 2,
                    "info": {"clientId": 10, "serverName": "ServerB"}
                }
            }),
            json!({"type": "connectStatusChanged", "payload": {"connectionId": 2, "status": 3, "info": {"clientId": 10}}}),
            json!({"type": "connectStatusChanged", "payload": {"connectionId": 2, "status": 4, "info": {"clientId": 10}}}),
            json!({
                "type": "channels",
                "payload": {
                    "connectionId": 2,
                    "info": {
                        "rootChannels": [{
                            "id": "7",
                            "parentId": "0",
                            "properties": {"name": "Beta"}
                        }]
                    }
                }
            }),
            json!({
                "type": "clientMoved",
                "payload": {
                    "connectionId": 2,
                    "clientId": 10,
                    "newChannelId": "7",
                    "properties": {"nickname": "SelfB", "inputHardware": true, "inputDeactivated": false}
                }
            }),
            json!({
                "type": "clientMoved",
                "payload": {
                    "connectionId": 2,
                    "clientId": 11,
                    "newChannelId": "7",
                    "properties": {"nickname": "BobB", "inputHardware": true, "inputDeactivated": false}
                }
            }),
            json!({"type": "channelsSubscribed", "payload": {"connectionId": 2}}),
        ] {
            frame_tx.send(frame).unwrap();
        }

        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.connection_id == Some(DecimalId(2))
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && snapshot.session_id > session_a
            },
            "切换至服务器 B",
        )
        .await;
        let snapshot_b = store.snapshot().unwrap();
        let session_b = snapshot_b.session_id;
        assert_eq!(member_ids(&snapshot_b), vec!["ts6:2:10", "ts6:2:11"]);
        assert_eq!(snapshot_b.members[0].nickname, "SelfB");
        assert_eq!(snapshot_b.members[1].nickname, "BobB");
        assert!(snapshot_b
            .members
            .iter()
            .all(|member| !member.nickname.contains('A')));

        // 非当前连接（旧服务器 A）的增量事件不得污染当前服务器 B。
        frame_tx
            .send(json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 11, "status": 1, "isWhisper": false}
            }))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let still_b = store.snapshot().unwrap();
        assert_eq!(still_b.session_id, session_b);
        assert_eq!(
            still_b
                .members
                .iter()
                .find(|member| member.id == "ts6:2:11")
                .unwrap()
                .talk_status,
            TalkStatus::Silent
        );

        frame_tx
            .send(json!({
                "type": "currentConnectionIdChanged",
                "payload": {"connectionId": 1}
            }))
            .unwrap();
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.connection_id == Some(DecimalId(1))
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && snapshot.session_id > session_b
            },
            "切回服务器 A",
        )
        .await;
        let snapshot_a = store.snapshot().unwrap();
        assert_eq!(member_ids(&snapshot_a), vec!["ts6:1:10", "ts6:1:11"]);
        assert_eq!(snapshot_a.members[0].nickname, "SelfA");
        assert_eq!(snapshot_a.members[1].nickname, "AliceA");
        assert!(snapshot_a
            .members
            .iter()
            .all(|member| !member.nickname.contains('B')));
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn a01_mock_and_ts6_switch_repeatedly_without_stale_state_or_activity() {
        let directory = TestDirectory::new().unwrap();
        let (frame_tx, frame_rx) = test_mpsc::unbounded_channel::<Value>();
        let receiver_holder = Arc::new(Mutex::new(Some(frame_rx)));
        let handler: ServerHandler = {
            let receiver_holder = Arc::clone(&receiver_holder);
            Arc::new(move |mut socket, _| {
                let maybe_rx = receiver_holder
                    .lock()
                    .ok()
                    .and_then(|mut guard| guard.take());
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("a01-key"),
                            1,
                            (10, "Self"),
                            (11, "Alice"),
                            (1, "Alpha"),
                        ),
                    )
                    .await;
                    if let Some(mut rx) = maybe_rx {
                        while let Some(frame) = rx.recv().await {
                            send_frame(&mut socket, frame).await;
                        }
                    }
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        let engine = MockEngine::with_coordinator(Arc::clone(&coordinator));

        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
            },
            "TS6 初始就绪",
        )
        .await;
        let mut previous_session = store.snapshot().unwrap().session_id;
        let activity_marker = activities(&recorded).len();

        for cycle in 0..3u64 {
            let state = engine.start_preset(MockPreset::Preset5).unwrap();
            assert!(state.enabled);
            let mock_session = state.session_id.unwrap();
            assert!(mock_session > previous_session);
            wait_until(
                || {
                    let snapshot = store.snapshot().unwrap();
                    snapshot.source == DataSourceKind::Mock
                        && snapshot.sync_state == SyncState::Ready
                        && snapshot.members.len() == 5
                },
                "Mock 接管",
            )
            .await;
            assert_eq!(
                coordinator.source_status().unwrap().active_source,
                DataSourceKind::Mock
            );

            // Mock 接管期间后台 TS6 成员属性变化不得写入 VoiceStateStore。
            frame_tx
                .send(json!({
                    "type": "clientPropertiesUpdated",
                    "payload": {
                        "connectionId": 1,
                        "clientId": 11,
                        "properties": {"nickname": format!("AliceUpdated{cycle}")}
                    }
                }))
                .unwrap();
            tokio::time::sleep(Duration::from_millis(160)).await;
            let during_mock = store.snapshot().unwrap();
            assert_eq!(during_mock.source, DataSourceKind::Mock);
            assert_eq!(during_mock.session_id, mock_session);
            assert_eq!(during_mock.members.len(), 5);
            assert!(during_mock
                .members
                .iter()
                .all(|member| member.id.starts_with("mock:1:")));

            engine.stop().unwrap();
            wait_until(
                || {
                    let snapshot = store.snapshot().unwrap();
                    snapshot.source == DataSourceKind::Ts6
                        && snapshot.sync_state == SyncState::Ready
                        && snapshot.members.len() == 2
                        && snapshot
                            .members
                            .iter()
                            .any(|member| member.nickname == format!("AliceUpdated{cycle}"))
                        && snapshot.session_id > mock_session
                },
                "关闭 Mock 后恢复 TS6 最新快照",
            )
            .await;
            let restored = store.snapshot().unwrap();
            assert_eq!(member_ids(&restored), vec!["ts6:1:10", "ts6:1:11"]);
            assert!(restored
                .members
                .iter()
                .all(|member| !member.id.starts_with("mock:")));
            assert_eq!(
                coordinator.source_status().unwrap().active_source,
                DataSourceKind::Ts6
            );
            previous_session = restored.session_id;
            assert!(
                activities(&recorded).len() == activity_marker,
                "TS6 与 Mock 切换不得生成虚假进出动态"
            );
        }
        assert_eq!(
            coordinator.source_status().unwrap().mode,
            DataSourceMode::Auto
        );
        engine.stop().unwrap();
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn config_mode_switch_clears_without_fallback_and_restores_on_ts6_or_auto() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("mode-key"),
                        3,
                        (20, "SelfMode"),
                        (21, "PeerMode"),
                        (2, "Mode"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
            },
            "TS6 就绪",
        )
        .await;
        let initial_session = store.snapshot().unwrap().session_id;
        let activity_marker = activities(&recorded).len();

        let status = coordinator.set_mode(DataSourceMode::Ts3).unwrap();
        assert_eq!(status.mode, DataSourceMode::Ts3);
        assert_eq!(status.active_source, DataSourceKind::None);
        assert!(status.ts6.ready);
        let cleared = store.snapshot().unwrap();
        assert_eq!(cleared.source, DataSourceKind::None);
        assert_eq!(cleared.sync_state, SyncState::Invalidated);
        assert!(cleared.members.is_empty());
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(store.snapshot().unwrap().source, DataSourceKind::None);

        let status = coordinator.set_mode(DataSourceMode::Auto).unwrap();
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && snapshot.session_id > initial_session
            },
            "切回 auto 后立即重同步 TS6",
        )
        .await;
        let restored_auto = store.snapshot().unwrap().session_id;

        coordinator.set_mode(DataSourceMode::Ts3).unwrap();
        assert_eq!(store.snapshot().unwrap().source, DataSourceKind::None);
        let status = coordinator.set_mode(DataSourceMode::Ts6).unwrap();
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.sync_state == SyncState::Ready
                    && snapshot.members.len() == 2
                    && snapshot.session_id > restored_auto
            },
            "切回 ts6 后立即重同步",
        )
        .await;
        assert_eq!(activities(&recorded).len(), activity_marker);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn ts6_port_change_restarts_adapter_on_new_loopback_port() {
        let directory = TestDirectory::new().unwrap();
        let handler_a: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("port-a-key"),
                        1,
                        (10, "SelfA"),
                        (11, "PeerA"),
                        (1, "Alpha"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let handler_b: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("port-b-key"),
                        2,
                        (30, "SelfB"),
                        (31, "PeerB"),
                        (9, "Beta"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server_a = spawn_server(handler_a).await.unwrap();
        let server_b = spawn_server(handler_b).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server_a.port, &directory);
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.connection_id == Some(DecimalId(1))
                    && snapshot.members.len() == 2
            },
            "端口 A 就绪",
        )
        .await;
        let session_a = store.snapshot().unwrap().session_id;

        runtime.set_port(server_b.port).await.unwrap();
        assert_eq!(runtime.port(), server_b.port);
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.connection_id == Some(DecimalId(2))
                    && snapshot.members.len() == 2
                    && snapshot
                        .members
                        .iter()
                        .any(|member| member.nickname == "SelfB")
                    && snapshot.session_id > session_a
            },
            "切换到端口 B 并恢复就绪",
        )
        .await;
        let session_b = store.snapshot().unwrap().session_id;
        assert_eq!(
            coordinator.source_status().unwrap().ts6.auth_state,
            Ts6AuthState::Ready
        );

        runtime.set_port(server_a.port).await.unwrap();
        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6
                    && snapshot.connection_id == Some(DecimalId(1))
                    && snapshot.members.len() == 2
                    && snapshot.session_id > session_b
            },
            "切回端口 A 并恢复就绪",
        )
        .await;
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn graceful_shutdown_joining_runtime_and_stopping_mock_releases_tasks() {
        let directory = TestDirectory::new().unwrap();
        let closed = Arc::new(Notify::new());
        let handler: ServerHandler = {
            let closed = Arc::clone(&closed);
            Arc::new(move |mut socket, _| {
                let closed = Arc::clone(&closed);
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("shutdown-key"),
                            1,
                            (10, "Self"),
                            (11, "Alice"),
                            (1, "Alpha"),
                        ),
                    )
                    .await;
                    drain_until_close(&mut socket).await;
                    closed.notify_one();
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        let engine = MockEngine::with_coordinator(Arc::clone(&coordinator));

        wait_until(
            || {
                let snapshot = store.snapshot().unwrap();
                snapshot.source == DataSourceKind::Ts6 && snapshot.members.len() == 2
            },
            "TS6 就绪",
        )
        .await;
        engine.start_preset(MockPreset::Preset5).unwrap();

        let shutdown_started = StdInstant::now();
        tokio::time::timeout(Duration::from_secs(2), runtime.shutdown())
            .await
            .expect("TS6 运行时应在超时前优雅退出");
        assert!(shutdown_started.elapsed() < Duration::from_secs(2));
        assert!(matches!(
            runtime.repair().await,
            Err(Ts6RuntimeError::Unavailable)
        ));
        tokio::time::timeout(Duration::from_secs(2), closed.notified())
            .await
            .expect("停止后底层 WebSocket 连接应被关闭");

        let stop_started = StdInstant::now();
        let stopped = engine.stop().unwrap();
        assert!(stop_started.elapsed() < Duration::from_secs(1));
        assert!(!stopped.enabled);
        assert_eq!(store.snapshot().unwrap().source, DataSourceKind::None);
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::None
        );
    }

    #[test]
    fn runtime_error_display_is_chinese() {
        assert!(Ts6RuntimeError::InvalidPort.to_string().contains("端口"));
        assert!(Ts6RuntimeError::NoRuntime.to_string().contains("运行时"));
    }

    #[tokio::test]
    async fn p101_disconnect_before_stale_auth_frame_never_resurrects_members() {
        let directory = TestDirectory::new().unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        let mut driver = Driver::new(
            Arc::clone(&coordinator),
            test_auth_config(5899),
            key_store,
            Arc::new(AtomicU16::new(5899)),
        );

        driver.apply_auth_status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        });
        // 紧接着发生断线（模拟 biased select! 先处理 watch 断线，再消费通道残留旧帧）。
        driver.apply_auth_status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Disconnected,
            last_error: Some(
                "TS6 Remote Apps 连接已断开（关闭码 1006，分类码：CONNECTION_CLOSED）".into(),
            ),
        });

        let stale_snapshot = auth_ready_frame(
            None,
            1,
            (10, "StaleSelf"),
            (11, "StalePeer"),
            (1, "StaleChannel"),
        )
        .to_string();
        // 旧代号的状态回放与快照帧都必须被彻底丢弃。
        driver.handle_auth_event(Ts6AuthEvent::Status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        }));
        driver.handle_auth_event(Ts6AuthEvent::Frame(Ts6Frame {
            connection_gen: 1,
            payload: stale_snapshot,
        }));

        let status = coordinator.source_status().unwrap();
        assert_eq!(status.ts6.auth_state, Ts6AuthState::Disconnected);
        assert!(!status.ts6.ready);
        assert!(!status.ts6.in_server);
        assert_eq!(status.active_source, DataSourceKind::None);
        assert!(store.snapshot().unwrap().members.is_empty());
    }

    #[tokio::test]
    async fn p101_repair_drops_all_queued_frames_from_previous_generation() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, index| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                if index == 0 {
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("p101-key"),
                            1,
                            (10, "OldSelf"),
                            (11, "OldPeer"),
                            (1, "OldChannel"),
                        ),
                    )
                    .await;
                }
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        let mut driver = Driver::new(
            Arc::clone(&coordinator),
            test_auth_config(server.port),
            key_store,
            Arc::new(AtomicU16::new(server.port)),
        );
        driver.start_client();
        wait_until(
            || {
                driver
                    .client
                    .as_ref()
                    .is_some_and(|client| client.status().state == Ts6AuthState::Authenticated)
            },
            "后台认证客户端进入 Authenticated",
        )
        .await;

        // 先让第 1 代进入就绪并写入旧成员。
        driver.apply_auth_status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        });
        driver.handle_frame(Ts6Frame {
            connection_gen: 1,
            payload: auth_ready_frame(None, 1, (10, "OldSelf"), (11, "OldPeer"), (1, "OldChannel"))
                .to_string(),
        });
        assert!(coordinator.source_status().unwrap().ts6.ready);

        // 触发 repair：设置代号屏障并清空旧会话。
        driver.handle_repair().await.unwrap();
        assert!(!coordinator.source_status().unwrap().ts6.ready);
        assert!(driver.min_accepted_gen >= 2);

        // 旧连接（gen=1）积压的状态与业务帧到达时必须 100% 丢弃。
        driver.handle_auth_event(Ts6AuthEvent::Status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Ready,
            last_error: None,
        }));
        driver.handle_auth_event(Ts6AuthEvent::Frame(Ts6Frame {
            connection_gen: 1,
            payload: auth_ready_frame(None, 1, (10, "OldSelf"), (11, "OldPeer"), (1, "OldChannel"))
                .to_string(),
        }));
        driver.handle_auth_event(Ts6AuthEvent::Frame(Ts6Frame {
            connection_gen: 1,
            payload: json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 11, "status": 1, "isWhisper": false}
            })
            .to_string(),
        }));

        let status = coordinator.source_status().unwrap();
        assert_ne!(status.ts6.auth_state, Ts6AuthState::Ready);
        assert!(!status.ts6.ready);
        assert_eq!(status.active_source, DataSourceKind::None);
        assert!(store.snapshot().unwrap().members.is_empty());

        // 新代号连接到达后可正常恢复。
        let new_gen = driver.min_accepted_gen;
        driver.apply_auth_status(AuthStatus {
            connection_gen: new_gen,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        });
        driver.handle_frame(Ts6Frame {
            connection_gen: new_gen,
            payload: auth_ready_frame(None, 2, (20, "NewSelf"), (21, "NewPeer"), (2, "NewChannel"))
                .to_string(),
        });
        let status = coordinator.source_status().unwrap();
        assert!(status.ts6.ready);
        assert_eq!(status.active_source, DataSourceKind::Ts6);

        driver.stop_client().await;
    }

    #[tokio::test]
    async fn p204_watch_channel_close_clears_receiver_and_resets_ready_state() {
        let directory = TestDirectory::new().unwrap();
        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        let mut driver = Driver::new(
            Arc::clone(&coordinator),
            test_auth_config(5899),
            key_store,
            Arc::new(AtomicU16::new(5899)),
        );
        let (tx, rx) = watch::channel(AuthStatus::default());
        driver.auth_rx = Some(rx);
        drop(tx);

        driver.apply_auth_status(AuthStatus {
            connection_gen: 1,
            state: Ts6AuthState::Authenticated,
            last_error: None,
        });
        driver.handle_frame(Ts6Frame {
            connection_gen: 1,
            payload: auth_ready_frame(None, 1, (10, "Self"), (11, "Peer"), (1, "Lobby"))
                .to_string(),
        });
        assert!(coordinator.source_status().unwrap().ts6.ready);

        driver.handle_watch_closed();
        assert!(driver.auth_rx.is_none());
        assert!(driver.active_gen.is_none());
        let status = coordinator.source_status().unwrap();
        assert_eq!(status.ts6.auth_state, Ts6AuthState::Disconnected);
        assert!(!status.ts6.ready);
        assert!(!status.ts6.in_server);
    }

    #[tokio::test]
    async fn saturated_queue_shutdown_repair_and_set_port_never_deadlock() {
        let directory = TestDirectory::new().unwrap();
        let flooded = Arc::new(Notify::new());
        let flooded_a = Arc::clone(&flooded);
        let handler_a: ServerHandler = Arc::new(move |mut socket, _| {
            let flooded_a = Arc::clone(&flooded_a);
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(Some("sat-a"), 1, (10, "SelfA"), (11, "PeerA"), (1, "A")),
                )
                .await;
                for seq in 0..128u32 {
                    let frame = json!({
                        "type": "talkStatusChanged",
                        "payload": {"connectionId": 1, "clientId": 11, "status": seq % 2, "isWhisper": false}
                    });
                    if socket
                        .send(Message::Text(frame.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if seq == 96 {
                        flooded_a.notify_one();
                    }
                }
                flooded_a.notify_one();
                drain_until_close(&mut socket).await;
            })
        });
        let handler_b: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(Some("sat-b"), 2, (20, "SelfB"), (21, "PeerB"), (2, "B")),
                )
                .await;
                for seq in 0..128u32 {
                    let frame = json!({
                        "type": "talkStatusChanged",
                        "payload": {"connectionId": 2, "clientId": 21, "status": seq % 2, "isWhisper": false}
                    });
                    if socket
                        .send(Message::Text(frame.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                drain_until_close(&mut socket).await;
            })
        });
        let server_a = spawn_server(handler_a).await.unwrap();
        let server_b = spawn_server(handler_b).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server_a.port, &directory);

        let _ = tokio::time::timeout(Duration::from_secs(2), flooded.notified()).await;
        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.ready)
            },
            "饱和流初始连接进入 Ready",
        )
        .await;

        let repair_started = StdInstant::now();
        runtime.repair().await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), flooded.notified()).await;
        assert!(repair_started.elapsed() < Duration::from_secs(1));

        let switch_started = StdInstant::now();
        runtime.set_port(server_b.port).await.unwrap();
        wait_until(
            || {
                store.snapshot().is_ok_and(|snap| {
                    snap.source == DataSourceKind::Ts6 && snap.connection_id == Some(DecimalId(2))
                })
            },
            "饱和流下切端口至 B 并就绪",
        )
        .await;
        assert!(switch_started.elapsed() < Duration::from_secs(2));

        let shutdown_started = StdInstant::now();
        tokio::time::timeout(Duration::from_secs(1), runtime.shutdown())
            .await
            .expect("饱和流下 shutdown 不得死锁");
        assert!(shutdown_started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn paused_ts6_skips_startup_and_reconnect_until_resumed() {
        let directory = TestDirectory::new().unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_, coordinator, _) = setup_coordinator(DataSourceMode::Ts3, PreferredSource::Ts6);
        let runtime = Ts6Runtime::spawn_with_mode(
            coordinator,
            test_auth_config(port),
            Ts6ApiKeyStore::in_directory(directory.path()),
            false,
        )
        .unwrap();
        for _ in 0..2 {
            assert!(runtime.repair().await.is_err());
            assert!(
                tokio::time::timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err()
            );
            runtime.configure(port, true).await.unwrap();
            let (_peer, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .unwrap()
                .unwrap();
            runtime.configure(port, false).await.unwrap();
        }
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn hanging_tcp_handshake_shutdown_exits_within_bound() {
        let directory = TestDirectory::new().unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(Notify::new());
        let accepted_server = Arc::clone(&accepted);
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            accepted_server.notify_one();
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        let mut config = test_auth_config(port);
        config.connect_timeout = Duration::from_secs(10);
        let runtime = Ts6Runtime::spawn(Arc::clone(&coordinator), config, key_store).unwrap();

        tokio::time::timeout(Duration::from_secs(2), accepted.notified())
            .await
            .expect("应已建立 TCP 连接并停在握手阶段");

        let started = StdInstant::now();
        tokio::time::timeout(Duration::from_secs(1), runtime.shutdown())
            .await
            .expect("握手挂起时 shutdown 应在 1s 内干净退出");
        assert!(started.elapsed() < Duration::from_secs(1));
        server.abort();
    }

    #[tokio::test]
    async fn mock_random_thread_and_ts6_shutdown_together_without_deadlock() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("both-key"),
                        1,
                        (10, "Self"),
                        (11, "Alice"),
                        (1, "Lobby"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        let engine = MockEngine::with_coordinator(Arc::clone(&coordinator));

        wait_until(
            || {
                store
                    .snapshot()
                    .is_ok_and(|snap| snap.source == DataSourceKind::Ts6)
            },
            "TS6 就绪",
        )
        .await;

        let random_state = engine.start_random(Some(42)).unwrap();
        assert!(random_state.enabled);
        assert!(random_state.random_running);
        tokio::time::sleep(Duration::from_millis(120)).await;

        let started = StdInstant::now();
        tokio::time::timeout(
            Duration::from_secs(2),
            crate::stop_background_services(Some(&runtime), Some(&engine)),
        )
        .await
        .expect("TS6 与 Mock 随机线程并发退出不得死锁");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(matches!(
            runtime.repair().await,
            Err(Ts6RuntimeError::Unavailable)
        ));
        let mock_after = engine.state().unwrap();
        assert!(!mock_after.enabled);
        assert!(!mock_after.random_running);
        assert_eq!(store.snapshot().unwrap().source, DataSourceKind::None);
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::None
        );
    }

    #[tokio::test]
    async fn p105_repair_during_awaiting_approval_is_rejected_without_second_auth_request() {
        let directory = TestDirectory::new().unwrap();
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<(usize, Value)>();
        let approve = Arc::new(Notify::new());
        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            let approve = Arc::clone(&approve);
            Arc::new(move |mut socket, index| {
                let request_tx = request_tx.clone();
                let approve = Arc::clone(&approve);
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send((index, request));
                    }
                    approve.notified().await;
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("approved-key"),
                            1,
                            (10, "Self"),
                            (11, "Peer"),
                            (1, "Lobby"),
                        ),
                    )
                    .await;
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);

        let (index, request) = tokio::time::timeout(Duration::from_secs(3), request_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(index, 0);
        assert_eq!(request["payload"]["content"]["apiKey"], "");

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::AwaitingApproval)
            },
            "进入 AwaitingApproval",
        )
        .await;

        let err = runtime
            .repair()
            .await
            .expect_err("等待授权期间必须拒绝重复重新配对");
        assert!(matches!(err, Ts6RuntimeError::AwaitingApproval));
        assert!(err.to_string().contains("等待 TS6 客户端授权确认"));

        tokio::time::sleep(Duration::from_millis(160)).await;
        assert_eq!(
            server.accepts.load(Ordering::SeqCst),
            1,
            "等待授权期间拒绝 repair 后不得建立二次连接"
        );
        assert!(request_rx.try_recv().is_err(), "不得重发二次授权请求");
        assert_eq!(
            coordinator.source_status().unwrap().ts6.auth_state,
            Ts6AuthState::AwaitingApproval
        );

        // 原连接被用户点击允许后仍可顺利完成认证与同步。
        approve.notify_one();
        wait_until(
            || {
                store
                    .snapshot()
                    .is_ok_and(|snap| snap.source == DataSourceKind::Ts6 && snap.members.len() == 2)
                    && coordinator
                        .source_status()
                        .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Ready)
            },
            "原连接批准后进入 Ready",
        )
        .await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p105_concurrent_repair_is_single_flight() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(Some("sf-key"), 1, (10, "Self"), (11, "Peer"), (1, "Lobby")),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        let runtime = Arc::new(runtime);

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Ready)
            },
            "进入 Ready",
        )
        .await;

        let (first, second) = tokio::join!(runtime.repair(), runtime.repair());
        let results = [first, second];
        let ok_count = results.iter().filter(|res| res.is_ok()).count();
        let in_progress_count = results
            .iter()
            .filter(|res| matches!(res, Err(Ts6RuntimeError::RepairInProgress)))
            .count();
        assert_eq!(ok_count, 1, "并发 repair 应仅放行 1 次");
        assert_eq!(
            in_progress_count, 1,
            "重复并发 repair 必须返回 RepairInProgress"
        );

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p105_repair_returns_error_when_key_store_clear_fails_and_never_reconnects() {
        let directory = TestDirectory::new().unwrap();
        let key_store = Ts6ApiKeyStore::in_directory(directory.path());
        // 在密钥文件路径处放置非空目录，使 fs::remove_file 确定性失败。
        fs::create_dir_all(key_store.path()).unwrap();
        fs::write(key_store.path().join("lock.txt"), b"keep").unwrap();

        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(None, 1, (10, "Self"), (11, "Peer"), (1, "Lobby")),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let runtime = Ts6Runtime::spawn(
            Arc::clone(&coordinator),
            test_auth_config(server.port),
            key_store.clone(),
        )
        .unwrap();

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Ready)
            },
            "进入 Ready",
        )
        .await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);

        let err = runtime
            .repair()
            .await
            .expect_err("store.clear() 失败时 repair 必须返回 Err");
        assert!(matches!(err, Ts6RuntimeError::KeyClearFailed));
        assert!(err.to_string().contains("清除本地 TS6 授权密钥失败"));

        // 绝不能假装清钥成功并继续发起重连。
        tokio::time::sleep(Duration::from_millis(220)).await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        assert!(key_store.path().exists());
        assert!(!coordinator.source_status().unwrap().ts6.ready);

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p105_set_port_while_rejected_preserves_rejected_until_explicit_repair() {
        let directory = TestDirectory::new().unwrap();
        let drop_notify = Arc::new(Notify::new());
        let handler_a: ServerHandler = {
            let drop_notify = Arc::clone(&drop_notify);
            Arc::new(move |mut socket, _| {
                let drop_notify = Arc::clone(&drop_notify);
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    drop_notify.notified().await;
                    drop(socket);
                })
            })
        };
        let handler_b: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(
                        Some("port-b-repaired"),
                        2,
                        (20, "SelfB"),
                        (21, "PeerB"),
                        (2, "Beta"),
                    ),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server_a = spawn_server(handler_a).await.unwrap();
        let server_b = spawn_server(handler_b).await.unwrap();
        let (store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server_a.port, &directory);

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::AwaitingApproval)
            },
            "端口 A 进入 AwaitingApproval",
        )
        .await;
        drop_notify.notify_one();
        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Rejected)
            },
            "端口 A 进入 Rejected",
        )
        .await;
        assert_eq!(server_a.accepts.load(Ordering::SeqCst), 1);

        // Rejected 状态下切换端口到 server_b：必须保持 Rejected，绝不自动连接/重发授权！
        runtime.set_port(server_b.port).await.unwrap();
        assert_eq!(runtime.port(), server_b.port);
        tokio::time::sleep(Duration::from_millis(240)).await;
        assert_eq!(
            server_b.accepts.load(Ordering::SeqCst),
            0,
            "Rejected 状态切换端口后不得自动连接新端口"
        );
        let status = coordinator.source_status().unwrap();
        assert_eq!(status.ts6.auth_state, Ts6AuthState::Rejected);
        assert!(!status.ts6.ready);

        // 仅当用户显式触发 repair 后，才在新端口重新发起配对并就绪。
        runtime.repair().await.unwrap();
        wait_until(
            || {
                store.snapshot().is_ok_and(|snap| {
                    snap.source == DataSourceKind::Ts6
                        && snap.connection_id == Some(DecimalId(2))
                        && snap.members.len() == 2
                }) && coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Ready)
            },
            "显式 repair 后在新端口恢复 Ready",
        )
        .await;
        assert_eq!(server_b.accepts.load(Ordering::SeqCst), 1);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p106_set_port_after_shutdown_returns_err_and_never_short_circuits_ok() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    auth_ready_frame(Some("k"), 1, (10, "Self"), (11, "Peer"), (1, "Lobby")),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        let original_port = runtime.port();

        runtime.shutdown().await;
        assert!(matches!(
            runtime.set_port(5900).await,
            Err(Ts6RuntimeError::Unavailable)
        ));
        assert_eq!(
            runtime.port(),
            original_port,
            "通道已关闭时不得修改已生效端口"
        );
        // 再次调用相同目标端口 5900 仍必须返回 Err，绝不被错误短路为 Ok(())。
        assert!(matches!(
            runtime.set_port(5900).await,
            Err(Ts6RuntimeError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn p107_non_active_ts6_self_talk_preempts_ts3_and_deadline_switches_back() {
        let directory = TestDirectory::new().unwrap();
        let (frame_tx, frame_rx) = test_mpsc::unbounded_channel::<Value>();
        let receiver_holder = Arc::new(Mutex::new(Some(frame_rx)));
        let handler: ServerHandler = {
            let receiver_holder = Arc::clone(&receiver_holder);
            Arc::new(move |mut socket, _| {
                let maybe_rx = receiver_holder
                    .lock()
                    .ok()
                    .and_then(|mut guard| guard.take());
                Box::pin(async move {
                    let _ = read_json(&mut socket).await;
                    send_frame(
                        &mut socket,
                        auth_ready_frame(
                            Some("dual-preempt-key"),
                            1,
                            (10, "Ts6Self"),
                            (11, "Ts6Peer"),
                            (1, "Ts6Room"),
                        ),
                    )
                    .await;
                    if let Some(mut rx) = maybe_rx {
                        while let Some(frame) = rx.recv().await {
                            send_frame(&mut socket, frame).await;
                        }
                    }
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await.unwrap();

        let now = Arc::new(AtomicU64::new(1_000));
        let clock = Arc::clone(&now);
        let (store, _recorded) = recorded_store();
        let coordinator = Arc::new(
            SourceCoordinator::with_options(
                Arc::clone(&store),
                DataSourceMode::Auto,
                PreferredSource::Ts3,
            )
            .with_clock(Arc::new(move || clock.load(Ordering::Acquire))),
        );
        coordinator.initialize_at(1_000).unwrap();

        // 合成 TS3 替身先就绪并成为活动源（处于 10s 保持期内）。
        let ts3_ready = crate::domain::Ts3Status {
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
        coordinator.update_ts3_status_at(ts3_ready, 1_000).unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3
        );

        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        // TS6 后台同步就绪，但当前活动源仍为默认优先的 TS3。
        wait_until(
            || {
                coordinator.source_status().is_ok_and(|status| {
                    status.ts6.ready && status.active_source == DataSourceKind::Ts3
                })
            },
            "TS6 后台就绪且 TS3 保持活动源",
        )
        .await;

        // 1) 在 TS3 10s 保持期内（t=3_000），非活动源 TS6 收到 talkStatusChanged 自身发言 -> 立即抢占！
        now.store(3_000, Ordering::Release);
        frame_tx
            .send(json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 10, "status": 1, "isWhisper": false}
            }))
            .unwrap();
        wait_until(
            || {
                let status = coordinator.source_status().unwrap();
                let snap = store.snapshot().unwrap();
                status.active_source == DataSourceKind::Ts6
                    && snap.source == DataSourceKind::Ts6
                    && snap.sync_state == SyncState::Ready
                    && snap
                        .members
                        .iter()
                        .any(|m| m.is_self && m.talk_status == TalkStatus::Talking)
            },
            "非活动源 TS6 自身发言立即抢占 TS3 并推送快照",
        )
        .await;

        // 2) 到期时刻（3_000 + 30_000 + 1 = 33_001）由 arbitrate_if_due 自动切回默认优先源 TS3。
        assert_eq!(
            coordinator.next_arbitration_deadline_ms().unwrap(),
            Some(33_001)
        );
        now.store(33_001, Ordering::Release);
        assert_eq!(
            coordinator.arbitrate_if_due(33_001).unwrap().active_source,
            DataSourceKind::Ts3
        );

        // 3) 再次通过 clientPropertiesUpdated (flagTalking=true) 在保持期内触发自身发言抢占！
        frame_tx
            .send(json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 10, "status": 0, "isWhisper": false}
            }))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        now.store(35_000, Ordering::Release);
        frame_tx
            .send(json!({
                "type": "clientPropertiesUpdated",
                "payload": {
                    "connectionId": 1,
                    "clientId": 10,
                    "properties": {"flagTalking": true}
                }
            }))
            .unwrap();
        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.active_source == DataSourceKind::Ts6)
                    && store
                        .snapshot()
                        .is_ok_and(|snap| snap.source == DataSourceKind::Ts6)
            },
            "clientPropertiesUpdated(flagTalking=true) 触发非活动源 TS6 抢占",
        )
        .await;

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p201_auth_ok_with_invalid_connections_promotes_runtime_to_incompatible_without_retry()
    {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                send_frame(
                    &mut socket,
                    json!({
                        "type": "auth",
                        "status": {"code": 0, "message": "ok"},
                        "payload": {
                            "apiKey": "SECRET_DO_NOT_LEAK",
                            "connections": "not-an-array",
                            "currentConnectionId": 0
                        }
                    }),
                )
                .await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let (_store, coordinator, _recorded) =
            setup_coordinator(DataSourceMode::Auto, PreferredSource::Ts6);
        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);

        wait_until(
            || {
                coordinator
                    .source_status()
                    .is_ok_and(|status| status.ts6.auth_state == Ts6AuthState::Incompatible)
            },
            "status.code=0 且非法 connections 推进至 Incompatible",
        )
        .await;

        let status = coordinator.source_status().unwrap();
        assert_eq!(status.ts6.auth_state, Ts6AuthState::Incompatible);
        assert!(!status.ts6.ready);
        assert!(!status.ts6.in_server);
        let err = status.ts6.last_error.unwrap_or_default();
        assert!(err.contains("PROTOCOL_INCOMPATIBLE"), "last_error={err}");
        assert!(!err.contains("SECRET_DO_NOT_LEAK"));

        // 进入 Incompatible 后必须停止自动重试。
        tokio::time::sleep(Duration::from_millis(240)).await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn p107_initial_auth_snapshot_with_self_talking_preempts_active_ts3() {
        let directory = TestDirectory::new().unwrap();
        let handler: ServerHandler = Arc::new(move |mut socket, _| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                let mut frame = auth_ready_frame(
                    Some("init-talk-key"),
                    1,
                    (10, "TalkingSelf"),
                    (11, "SilentPeer"),
                    (1, "Lobby"),
                );
                frame["payload"]["connections"][0]["clientInfos"][0]["properties"]["flagTalking"] =
                    json!(true);
                send_frame(&mut socket, frame).await;
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await.unwrap();
        let now = Arc::new(AtomicU64::new(2_000));
        let clock = Arc::clone(&now);
        let (store, _recorded) = recorded_store();
        let coordinator = Arc::new(
            SourceCoordinator::with_options(
                Arc::clone(&store),
                DataSourceMode::Auto,
                PreferredSource::Ts3,
            )
            .with_clock(Arc::new(move || clock.load(Ordering::Acquire))),
        );
        coordinator.initialize_at(1_000).unwrap();
        coordinator
            .update_ts3_status_at(
                crate::domain::Ts3Status {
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
                },
                1_000,
            )
            .unwrap();
        assert_eq!(
            coordinator.source_status().unwrap().active_source,
            DataSourceKind::Ts3
        );

        let (runtime, _key_store) = spawn_runtime(&coordinator, server.port, &directory);
        wait_until(
            || {
                let status = coordinator.source_status().unwrap();
                let snap = store.snapshot().unwrap();
                status.active_source == DataSourceKind::Ts6
                    && snap.source == DataSourceKind::Ts6
                    && snap
                        .members
                        .iter()
                        .any(|m| m.is_self && m.talk_status == TalkStatus::Talking)
            },
            "初始 auth 快照中自身正在发言立即抢占 TS3",
        )
        .await;
        runtime.shutdown().await;
    }
}
