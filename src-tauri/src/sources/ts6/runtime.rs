//! TS6 运行时适配器：把认证监督器、协议会话与统一仲裁器连接成完整后端链路。
//!
//! 设计要点：
//! - 认证任务与协议会话任务通过通道协作，任何同步锁都不跨越 `.await`；
//! - 所有快照/增量都携带仲裁器分配的 `session_id` 提交给 [`SourceCoordinator`]，
//!   由 [`SourceArbiter`](crate::sources::arbiter::SourceArbiter) 完成跨源过滤与静默重同步；
//! - 断连、重新配对与端口切换会重置 [`Ts6Session`] 并向仲裁器提交 `ready = false`；
//! - 仲裁器派发的重同步请求以非阻塞通道命令方式回到本任务，避免回调重入死锁。

use std::{
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use thiserror::Error;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use crate::{
    domain::{DataSourceKind, DecimalId, Ts6AuthState, Ts6Status},
    security::Ts6ApiKeyStore,
    sources::{
        arbiter::{SessionResetTrigger, SourceResyncRequest},
        coordinator::SourceCoordinator,
    },
};

use super::{
    auth::{AuthStatus, Ts6AuthClient, Ts6AuthConfig},
    session::{SessionOutput, Ts6Session},
};

#[derive(Debug, Error)]
pub enum Ts6RuntimeError {
    #[error("当前没有可用的异步运行时")]
    NoRuntime,
    #[error("TS6 端口无效")]
    InvalidPort,
    #[error("TS6 运行时适配器已停止")]
    Unavailable,
}

enum RuntimeCommand {
    Repair,
    SetPort(u16),
    Resync(SourceResyncRequest),
    Stop,
}

pub struct Ts6Runtime {
    commands: mpsc::UnboundedSender<RuntimeCommand>,
    port: AtomicU16,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Ts6Runtime {
    /// 启动 TS6 运行时适配器，要求当前处于 Tokio 运行时上下文中。
    pub fn spawn(
        coordinator: Arc<SourceCoordinator>,
        config: Ts6AuthConfig,
        key_store: Ts6ApiKeyStore,
    ) -> Result<Self, Ts6RuntimeError> {
        if config.port == 0 {
            return Err(Ts6RuntimeError::InvalidPort);
        }
        let handle =
            tokio::runtime::Handle::try_current().map_err(|_| Ts6RuntimeError::NoRuntime)?;
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let resync_tx = command_tx.clone();
        coordinator.set_resync_handler(move |request| {
            if request.source == DataSourceKind::Ts6 {
                let _ = resync_tx.send(RuntimeCommand::Resync(request));
            }
        });
        let initial_port = config.port;
        let task = handle.spawn(run_supervisor(coordinator, config, key_store, command_rx));
        Ok(Self {
            commands: command_tx,
            port: AtomicU16::new(initial_port),
            join: Mutex::new(Some(task)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Acquire)
    }

    /// 主动重新配对：清除本地 DPAPI 密钥并以空密钥立即重连。
    pub fn repair(&self) -> Result<(), Ts6RuntimeError> {
        self.commands
            .send(RuntimeCommand::Repair)
            .map_err(|_| Ts6RuntimeError::Unavailable)
    }

    /// 运行中切换 Remote Apps 端口：停止旧认证连接并连接到新端口。
    pub fn set_port(&self, port: u16) -> Result<(), Ts6RuntimeError> {
        if port == 0 {
            return Err(Ts6RuntimeError::InvalidPort);
        }
        let previous = self.port.swap(port, Ordering::AcqRel);
        if previous == port {
            return Ok(());
        }
        self.commands
            .send(RuntimeCommand::SetPort(port))
            .map_err(|_| Ts6RuntimeError::Unavailable)
    }

    /// 优雅停止认证与协议任务，等待后台任务完全退出后返回。
    pub async fn shutdown(&self) {
        let _ = self.commands.send(RuntimeCommand::Stop);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(join) = join {
            let _ = join.await;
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

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

struct Driver {
    coordinator: Arc<SourceCoordinator>,
    key_store: Ts6ApiKeyStore,
    config: Ts6AuthConfig,
    session: Ts6Session,
    client: Option<Ts6AuthClient>,
    auth_rx: Option<watch::Receiver<AuthStatus>>,
    auth_state: AuthStatus,
    arbiter_session_id: Option<DecimalId>,
    last_status: Option<Ts6Status>,
}

impl Driver {
    fn new(
        coordinator: Arc<SourceCoordinator>,
        config: Ts6AuthConfig,
        key_store: Ts6ApiKeyStore,
    ) -> Self {
        Self {
            coordinator,
            key_store,
            config,
            session: Ts6Session::new(),
            client: None,
            auth_rx: None,
            auth_state: AuthStatus::default(),
            arbiter_session_id: None,
            last_status: None,
        }
    }

    fn start_client(&mut self) {
        self.client = None;
        self.auth_rx = None;
        match Ts6AuthClient::spawn(self.config.clone(), self.key_store.clone()) {
            Ok(client) => {
                self.auth_state = client.status();
                self.auth_rx = Some(client.subscribe_status());
                self.client = Some(client);
            }
            Err(error) => {
                self.auth_state = AuthStatus {
                    state: Ts6AuthState::Disconnected,
                    last_error: Some(format!("启动 TS6 适配器失败：{error}")),
                };
            }
        }
        self.publish_status();
    }

    fn publish_status(&mut self) {
        let status = Ts6Status {
            auth_state: self.auth_state.state,
            in_server: self.session.current_connection_id().is_some()
                && (self.session.current_channel_id().is_some() || self.session.is_ready()),
            ready: self.session.is_ready(),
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
        let Some(client) = &self.client else {
            return;
        };
        let session_ready = self.session.is_ready();
        let auth_state = client.status().state;
        if session_ready {
            if auth_state == Ts6AuthState::Authenticated {
                let _ = client.begin_synchronizing();
            }
            if matches!(
                auth_state,
                Ts6AuthState::Authenticated | Ts6AuthState::Synchronizing
            ) && client.mark_sync_ready().is_err()
            {
                tracing::warn!("推进 TS6 频道同步就绪状态失败");
            }
        } else if matches!(
            auth_state,
            Ts6AuthState::Authenticated | Ts6AuthState::Ready
        ) && client.begin_synchronizing().is_err()
        {
            tracing::warn!("推进 TS6 同步中状态失败");
        }
    }

    fn handle_auth_update(&mut self) {
        let Some(status) = self
            .auth_rx
            .as_mut()
            .map(|rx| rx.borrow_and_update().clone())
        else {
            return;
        };
        let previous = self.auth_state.state;
        let next = status.state;
        let was_post_auth = matches!(
            previous,
            Ts6AuthState::Authenticated | Ts6AuthState::Synchronizing | Ts6AuthState::Ready
        );
        let session_has_state = self.session.current_connection_id().is_some()
            || !self.session.view(unix_ms()).members.is_empty();
        self.auth_state = status;
        if matches!(
            next,
            Ts6AuthState::Disconnected | Ts6AuthState::Rejected | Ts6AuthState::Incompatible
        ) && (was_post_auth || session_has_state)
        {
            let _ = self.session.disconnect(unix_ms());
            self.arbiter_session_id = None;
        }
        self.advance_auth_sync();
        self.publish_status();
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
        let Some(session_id) = session_id else {
            return;
        };
        let delta = crate::domain::VoiceDeltaEvent {
            session_id,
            revision: 0,
            sequence: 0,
            kind,
            member_id,
            patch: None,
            member,
            timestamp_ms: now,
        };
        if let Err(error) = self
            .coordinator
            .submit_delta(DataSourceKind::Ts6, delta, Some(reason))
        {
            tracing::warn!(%error, "提交 TS6 成员增量失败");
        }
    }

    fn handle_frame(&mut self, frame: String) {
        let now = unix_ms();
        let before_ready = self.session.is_ready();
        let before_connection = self.session.current_connection_id();
        let before_channel = self.session.current_channel_id();
        let outputs = self.session.handle_json(now, &frame);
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

        let session_id = self.arbiter_session_id;
        for output in outputs {
            match output {
                SessionOutput::Reset(_) => {}
                SessionOutput::Snapshot(view) => {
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

    fn handle_resync(&mut self, request: SourceResyncRequest) {
        if request.source != DataSourceKind::Ts6 {
            return;
        }
        self.arbiter_session_id = Some(request.session_id);
        if !self.session.is_ready() {
            return;
        }
        let now = unix_ms();
        let snapshot = self.session.view(now).into_snapshot(request.session_id, 0);
        if let Err(error) = self
            .coordinator
            .submit_snapshot(DataSourceKind::Ts6, snapshot)
        {
            tracing::warn!(%error, "响应仲裁器重同步请求失败");
        }
    }

    fn reset_session_state(&mut self) {
        let now = unix_ms();
        let _ = self.session.disconnect(now);
        self.arbiter_session_id = None;
    }

    fn handle_repair(&mut self) {
        self.reset_session_state();
        self.auth_state = AuthStatus::default();
        self.publish_status();
        match &self.client {
            Some(client) => {
                if let Err(error) = client.repair() {
                    tracing::warn!(%error, "发起 TS6 重新配对失败");
                    self.auth_state.last_error = Some(format!("发起重新配对失败：{error}"));
                    self.last_status = None;
                    self.publish_status();
                }
            }
            None => {
                self.auth_state.last_error = Some("TS6 适配器尚未启动，无法重新配对".into());
                self.last_status = None;
                self.publish_status();
            }
        }
    }

    async fn handle_set_port(&mut self, port: u16) {
        if let Some(client) = self.client.take() {
            client.shutdown().await;
        }
        self.auth_rx = None;
        self.config.port = port;
        self.reset_session_state();
        self.auth_state = AuthStatus::default();
        self.publish_status();
        self.start_client();
    }

    async fn stop_client(&mut self) {
        if let Some(client) = self.client.take() {
            client.shutdown().await;
        }
        self.auth_rx = None;
    }
}

enum Wake {
    Command(Option<RuntimeCommand>),
    AuthStatus,
    Frame(Option<String>),
}

async fn run_supervisor(
    coordinator: Arc<SourceCoordinator>,
    config: Ts6AuthConfig,
    key_store: Ts6ApiKeyStore,
    mut command_rx: mpsc::UnboundedReceiver<RuntimeCommand>,
) {
    let mut driver = Driver::new(coordinator, config, key_store);
    driver.start_client();

    loop {
        let wake = tokio::select! {
            biased;
            command = command_rx.recv() => Wake::Command(command),
            _ = async {
                match driver.auth_rx.as_mut() {
                    Some(rx) => {
                        let _ = rx.changed().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => Wake::AuthStatus,
            frame = async {
                match driver.client.as_mut() {
                    Some(client) => client.frames().recv().await,
                    None => std::future::pending::<Option<String>>().await,
                }
            } => Wake::Frame(frame),
        };

        match wake {
            Wake::Command(Some(RuntimeCommand::Stop)) | Wake::Command(None) => {
                driver.stop_client().await;
                driver.reset_session_state();
                driver.auth_state = AuthStatus::default();
                driver.publish_status();
                break;
            }
            Wake::Command(Some(RuntimeCommand::Repair)) => driver.handle_repair(),
            Wake::Command(Some(RuntimeCommand::SetPort(port))) => {
                driver.handle_set_port(port).await;
            }
            Wake::Command(Some(RuntimeCommand::Resync(request))) => {
                driver.handle_resync(request);
            }
            Wake::AuthStatus => driver.handle_auth_update(),
            Wake::Frame(Some(frame)) => driver.handle_frame(frame),
            Wake::Frame(None) => {
                // 帧通道关闭通常伴随认证连接关闭，继续等待认证状态更新或停止命令。
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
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

        runtime.repair().unwrap();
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

        runtime.set_port(server_b.port).unwrap();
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

        runtime.set_port(server_a.port).unwrap();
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
            runtime.repair(),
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
}
