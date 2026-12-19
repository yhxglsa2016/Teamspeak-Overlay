//! 本地可信 TCP Bridge Server：仅监听 `127.0.0.1`，启用 `SO_EXCLUSIVEADDRUSE`。
//!
//! 支持双向 HMAC-SHA256 握手鉴权、5 秒握手超时、单已认证插件会话互斥、
//! 5 秒心跳 `ping`、15 秒无帧超时、NDJSON 流式限长与安全断连、快照分片重组、
//! `seq` 断层重同步以及可取消的有界优雅停机。

use std::{
    fmt, io,
    net::SocketAddr,
    sync::{atomic::AtomicBool, Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{security::BridgeSecret, voice::perf::Receipt};

use super::{
    auth::auth_err,
    protocol::{
        v2::{self, BridgeFrame, BridgeFrameDecoder, ReceivedFrame, V2Message, Version},
        AuthErrorCode, Message, Ping, ProtocolError,
    },
    session::{BridgeEvent, BridgeSession, SessionOutcome},
};

pub const DEFAULT_BRIDGE_PORT: u16 = 23_579;
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_SNAPSHOT_CHUNK_TIMEOUT: Duration = Duration::from_secs(5);

const SERVER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const SERVER_ABORT_JOIN_TIMEOUT: Duration = Duration::from_millis(100);
const CONNECTION_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

type EventSink = Arc<dyn Fn(BridgeEvent) + Send + Sync>;

/// Bridge Server 启动与运行配置。
#[derive(Clone)]
pub struct BridgeServerConfig {
    pub port: u16,
    token: Arc<BridgeSecret>,
    pub handshake_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub idle_timeout: Duration,
    snapshot_chunk_timeout: Duration,
}

impl BridgeServerConfig {
    /// 使用生产默认超时（5s 握手、5s 心跳、15s 无帧、5s 完成分片）创建配置。
    pub fn new(port: u16, token: Arc<BridgeSecret>) -> Self {
        Self {
            port,
            token,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            snapshot_chunk_timeout: DEFAULT_SNAPSHOT_CHUNK_TIMEOUT,
        }
    }

    /// 注入自定义超时参数，主要用于确定性快速测试。
    pub fn with_timeouts(
        mut self,
        handshake_timeout: Duration,
        heartbeat_interval: Duration,
        idle_timeout: Duration,
    ) -> Self {
        self.handshake_timeout = handshake_timeout;
        self.heartbeat_interval = heartbeat_interval;
        self.idle_timeout = idle_timeout;
        self
    }
}

impl fmt::Debug for BridgeServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BridgeServerConfig")
            .field("port", &self.port)
            .field("token", &"[REDACTED]")
            .field("handshake_timeout", &self.handshake_timeout)
            .field("heartbeat_interval", &self.heartbeat_interval)
            .field("idle_timeout", &self.idle_timeout)
            .field("snapshot_chunk_timeout", &self.snapshot_chunk_timeout)
            .finish()
    }
}

#[derive(Debug, Error)]
pub enum BridgeServerError {
    #[error("当前没有可用的异步运行时")]
    NoRuntime,
    #[error("TS3 Bridge 超时参数必须大于 0")]
    InvalidTimeout,
    #[error("绑定 TS3 Bridge 监听端口失败")]
    Bind(#[source] io::Error),
    #[error("启用 SO_EXCLUSIVEADDRUSE 失败")]
    ExclusiveAddr(#[source] io::Error),
    #[error("获取 TS3 Bridge 本地监听地址失败")]
    LocalAddr(#[source] io::Error),
}

#[derive(Clone, Copy)]
struct TaskConfig {
    handshake_timeout: Duration,
    heartbeat_interval: Duration,
    idle_timeout: Duration,
    snapshot_chunk_timeout: Duration,
}

/// 正在运行的 TS3 可信 Bridge Server 句柄。
pub struct BridgeServer {
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    resync_tx: watch::Sender<()>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl BridgeServer {
    /// 绑定 `127.0.0.1:<port>` 并启动后台监听任务。
    pub fn spawn(
        config: BridgeServerConfig,
        sink: impl Fn(BridgeEvent) + Send + Sync + 'static,
    ) -> Result<Self, BridgeServerError> {
        if config.handshake_timeout.is_zero()
            || config.heartbeat_interval.is_zero()
            || config.idle_timeout.is_zero()
            || config.snapshot_chunk_timeout.is_zero()
        {
            return Err(BridgeServerError::InvalidTimeout);
        }
        let handle =
            tokio::runtime::Handle::try_current().map_err(|_| BridgeServerError::NoRuntime)?;
        let listener = bind_listener(config.port)?;
        let local_addr = listener
            .local_addr()
            .map_err(BridgeServerError::LocalAddr)?;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (resync_tx, resync_rx) = watch::channel(());
        let token = config.token;
        let task_config = TaskConfig {
            handshake_timeout: config.handshake_timeout,
            heartbeat_interval: config.heartbeat_interval,
            idle_timeout: config.idle_timeout,
            snapshot_chunk_timeout: config.snapshot_chunk_timeout,
        };
        let sink: EventSink = Arc::new(sink);
        let active_slot = Arc::new(AtomicBool::new(false));
        let join = handle.spawn(run_server(
            listener,
            token,
            task_config,
            sink,
            active_slot,
            shutdown_rx,
            resync_rx,
        ));
        Ok(Self {
            local_addr,
            shutdown_tx,
            resync_tx,
            join: Mutex::new(Some(join)),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn port(&self) -> u16 {
        self.local_addr.port()
    }

    /// Ask the active v2 slot to reconcile its authoritative handler list.
    pub fn request_full_sync(&self) {
        self.resync_tx.send_replace(());
    }

    /// 在有限时间内停止监听、清理全部连接任务并释放端口。
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let join = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut join) = join {
            if tokio::time::timeout(SERVER_SHUTDOWN_TIMEOUT, &mut join)
                .await
                .is_err()
            {
                tracing::warn!("等待 TS3 Bridge Server 优雅退出超时，强制中止后台任务");
                join.abort();
                let _ = tokio::time::timeout(SERVER_ABORT_JOIN_TIMEOUT, join).await;
            }
        }
    }
}

impl Drop for BridgeServer {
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

fn bind_listener(port: u16) -> Result<TcpListener, BridgeServerError> {
    let socket = TcpSocket::new_v4().map_err(BridgeServerError::Bind)?;
    enable_exclusive_addr_use(&socket).map_err(BridgeServerError::ExclusiveAddr)?;
    socket
        .bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .map_err(BridgeServerError::Bind)?;
    socket.listen(64).map_err(BridgeServerError::Bind)
}

#[cfg(windows)]
fn enable_exclusive_addr_use(socket: &TcpSocket) -> io::Result<()> {
    use std::{mem::size_of, os::windows::io::AsRawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, SOCKET_ERROR, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
    };
    const ENABLED: i32 = 1;
    // SAFETY: `socket` is a valid live Winsock socket; `setsockopt` only reads the four
    // bytes of `ENABLED` for the duration of the call.
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&ENABLED as *const i32).cast(),
            size_of::<i32>() as i32,
        )
    };
    if result == SOCKET_ERROR {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn enable_exclusive_addr_use(socket: &TcpSocket) -> io::Result<()> {
    socket.set_reuseaddr(false)
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    let _ = shutdown_rx.changed().await;
}

async fn run_server(
    listener: TcpListener,
    token: Arc<BridgeSecret>,
    config: TaskConfig,
    sink: EventSink,
    active_slot: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
    resync_rx: watch::Receiver<()>,
) {
    let mut connections = JoinSet::new();
    let port = listener.local_addr().ok().map(|address| address.port());
    if let Some(port) = port {
        tracing::info!(loopback = %format_args!("127.0.0.1:{port}"), "TS3 Bridge 已开始监听");
    }

    loop {
        tokio::select! {
            _ = wait_for_shutdown(&mut shutdown_rx) => break,
            accepted = listener.accept(), if connections.len() < 16 => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nodelay(true);
                        let mut connection_shutdown = shutdown_rx.clone();
                        let mut resync = resync_rx.clone();
                        resync.borrow_and_update();
                        let token = Arc::clone(&token);
                        let sink = Arc::clone(&sink);
                        let active_slot = Arc::clone(&active_slot);
                        connections.spawn(async move {
                            handle_connection(
                                stream,
                                token,
                                config,
                                sink,
                                active_slot,
                                (&mut connection_shutdown, &mut resync),
                            )
                            .await;
                        });
                    }
                    Err(error) => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        tracing::warn!(error = %error, "接受 TS3 Bridge 连接失败");
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
            Some(result) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = result {
                    if !error.is_cancelled() {
                        tracing::warn!("TS3 Bridge 连接任务异常退出");
                    }
                }
            }
        }
    }

    drop(listener);
    if let Some(port) = port {
        tracing::info!(loopback = %format_args!("127.0.0.1:{port}"), "TS3 Bridge 已停止监听");
    }

    let deadline = Instant::now() + CONNECTION_SHUTDOWN_TIMEOUT;
    while !connections.is_empty() {
        tokio::select! {
            result = connections.join_next() => {
                match result {
                    Some(Ok(())) => {}
                    Some(Err(error)) if !error.is_cancelled() => {
                        tracing::warn!("TS3 Bridge 连接任务异常退出");
                    }
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                connections.abort_all();
                while connections.join_next().await.is_some() {}
                break;
            }
        }
    }
}

struct PendingHandshake(EventSink);

impl Drop for PendingHandshake {
    fn drop(&mut self) {
        (self.0)(BridgeEvent::HandshakeFinished);
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    token: Arc<BridgeSecret>,
    config: TaskConfig,
    sink: EventSink,
    active_slot: Arc<AtomicBool>,
    (shutdown_rx, resync_rx): (&mut watch::Receiver<bool>, &mut watch::Receiver<()>),
) {
    sink(BridgeEvent::HandshakeStarted);
    let mut pending = Some(PendingHandshake(Arc::clone(&sink)));
    let mut session = BridgeSession::new(token, active_slot, config.snapshot_chunk_timeout);
    let mut decoder = BridgeFrameDecoder::default();
    let mut read_buffer = [0u8; 8192];
    let handshake_deadline = Instant::now() + config.handshake_timeout;
    let mut last_received = Instant::now();
    let mut next_ping = Instant::now() + config.heartbeat_interval;

    'connection: loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let mut deadline = if session.is_authenticated() {
            let idle_deadline = last_received + config.idle_timeout;
            next_ping.min(idle_deadline)
        } else {
            handshake_deadline
        };
        if let Some(chunk_deadline) = session.chunk_deadline() {
            deadline = deadline.min(chunk_deadline);
        }

        tokio::select! {
            _ = wait_for_shutdown(shutdown_rx) => break,
            Ok(()) = resync_rx.changed() => {
                if !deliver_outcome(&mut stream, &sink, session.version(), session.request_full_sync(), None).await {
                    break;
                }
            }
            read_result = stream.read(&mut read_buffer) => {
                match read_result {
                    Ok(0) => break,
                    Ok(bytes_read) => {
                        let receipt = Receipt::capture();
                        // Decode one line at a time because hello fixes the version,
                        // including when the peer coalesces frames into one TCP read.
                        for bytes in read_buffer[..bytes_read].split_inclusive(|&byte| byte == b'\n') {
                        let messages = match decoder.feed(bytes, session.version()) {
                            Ok(messages) => messages,
                            Err(error) => {
                                tracing::warn!(
                                    code = error.code(),
                                    "TS3 Bridge 收到非法协议帧，安全断开连接"
                                );
                                if !session.is_authenticated() && error == ProtocolError::UnsupportedCapabilities {
                                    let _ = write_frame(&mut stream, &BridgeFrame::V2(V2Message::UnsupportedCapabilities(None))).await;
                                }
                                break 'connection;
                            }
                        };
                        for message in messages {
                            let now = Instant::now();
                            if !session.is_authenticated() && now >= handshake_deadline {
                                let error = auth_err(AuthErrorCode::Timeout, "握手超时");
                                let _ = write_frame(&mut stream, &control(session.version(), error)).await;
                                break 'connection;
                            }
                            if session.is_authenticated() && now >= last_received + config.idle_timeout {
                                break 'connection;
                            }
                            if !deliver_outcome(&mut stream, &sink, session.version(), session.expire_chunks(), None).await {
                                break 'connection;
                            }
                            let was_authenticated = session.is_authenticated();
                            let sample = receipt.and_then(|receipt| {
                                let seq = match &message {
                                    ReceivedFrame::Frame(BridgeFrame::V1(Message::Snapshot(frame))) => frame.header.seq,
                                    ReceivedFrame::Frame(BridgeFrame::V1(Message::SnapshotChunk(frame))) => frame.header.seq,
                                    ReceivedFrame::Frame(BridgeFrame::V1(Message::Delta(frame))) => frame.header.seq,
                                    ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Connection(frame))) => frame.header.seq,
                                    _ => return None,
                                };
                                Some((receipt, seq))
                            });
                            let refresh_idle = matches!(message, ReceivedFrame::Frame(_));
                            let outcome = session.handle_frame(message);
                            if !deliver_outcome(&mut stream, &sink, session.version(), outcome, sample).await {
                                break 'connection;
                            }
                            if session.is_authenticated() {
                                if refresh_idle {
                                    last_received = Instant::now();
                                }
                                if Instant::now() >= next_ping {
                                    let ping = Message::Ping(Ping { ts_ms: unix_ms() });
                                    if write_frame(&mut stream, &control(session.version(), ping)).await.is_err() {
                                        break 'connection;
                                    }
                                    next_ping = Instant::now() + config.heartbeat_interval;
                                }
                                if !was_authenticated {
                                    session.start_initial_sync_clock();
                                    next_ping = last_received + config.heartbeat_interval;
                                    drop(pending.take());
                                }
                            }
                        }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(error = %error, "TS3 Bridge 连接读取失败");
                        break;
                    }
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                let now = Instant::now();
                if !session.is_authenticated() {
                    if now >= handshake_deadline {
                        tracing::warn!(code = "timeout", "TS3 Bridge 握手超时，断开连接");
                        let _ = write_frame(
                            &mut stream,
                            &control(session.version(), auth_err(AuthErrorCode::Timeout, "握手超时")),
                        )
                        .await;
                        break;
                    }
                } else {
                    let idle_deadline = last_received + config.idle_timeout;
                    if now >= idle_deadline {
                        tracing::info!("TS3 Bridge 插件长时间无数据帧，主动断开连接");
                        break;
                    }
                    if !deliver_outcome(&mut stream, &sink, session.version(), session.expire_chunks(), None).await {
                        break;
                    }
                    if now >= next_ping {
                        let ping = Message::Ping(Ping { ts_ms: unix_ms() });
                        if let Err(error) = write_frame(&mut stream, &control(session.version(), ping)).await {
                            tracing::debug!(error = %error, "向 TS3 Bridge 插件发送心跳失败");
                            break;
                        }
                        next_ping = now + config.heartbeat_interval;
                    }
                }
            }
        }
    }

    if let Some(bridge_session_id) = session.bridge_session_id() {
        sink(BridgeEvent::Disconnected {
            bridge_session_id: bridge_session_id.to_owned(),
        });
    }
    let _ = stream.shutdown().await;
    drop(session);
    tracing::debug!("TS3 Bridge 插件连接资源已清理");
}

async fn deliver_outcome(
    stream: &mut TcpStream,
    sink: &EventSink,
    version: Option<Version>,
    outcome: SessionOutcome,
    sample: Option<(Receipt, u64)>,
) -> bool {
    let responses = outcome
        .responses
        .into_iter()
        .map(|message| control(version, message))
        .chain(outcome.scoped_responses.into_iter().map(BridgeFrame::V2));
    for response in responses {
        if let Err(error) = write_frame(stream, &response).await {
            tracing::debug!(error = %error, "向 TS3 Bridge 插件发送响应失败");
            return false;
        }
    }
    for event in outcome.events {
        if let Some((receipt, seq)) = sample {
            receipt.observe(seq, || sink(event));
        } else {
            sink(event);
        }
    }
    !outcome.close
}

fn control(version: Option<Version>, message: Message) -> BridgeFrame {
    match version {
        Some(Version::V2) => BridgeFrame::V2(V2Message::Control(message)),
        _ => BridgeFrame::V1(message),
    }
}

async fn write_frame(stream: &mut TcpStream, frame: &BridgeFrame) -> io::Result<()> {
    let line = v2::encode_line(frame)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.code()))?;
    let write = async {
        stream.write_all(line.as_bytes()).await?;
        stream.flush().await
    };
    match tokio::time::timeout(WRITE_TIMEOUT, write).await {
        Ok(result) => result,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Bridge write timeout",
        )),
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::ts3::{
        auth::verify_server_proof,
        protocol::{
            client_proof, decode_frame, encode_message, encode_snapshot_payload, Auth,
            AuthErrorCode, AuthOk, Challenge, DataFrameHeader, DeltaFrame, DeltaKind, DeltaPayload,
            Hello, MemberPatch, Message, Ping, Pong, ResyncReason, SnapshotChunk, SnapshotFrame,
            SnapshotMember, SnapshotPayload, SyncState, TalkStatus, MAX_FRAME_BYTES,
        },
        session::BridgeEvent,
    };
    use std::{net::Ipv4Addr, sync::Mutex as StdMutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        time::timeout,
    };

    const TEST_TOKEN: [u8; 32] = [0x42; 32];
    const CLIENT_NONCE: &str = "00112233445566778899aabbccddeeff";

    fn test_secret() -> Arc<BridgeSecret> {
        Arc::new(BridgeSecret::from_bytes(TEST_TOKEN))
    }

    fn test_config() -> BridgeServerConfig {
        BridgeServerConfig::new(0, test_secret()).with_timeouts(
            Duration::from_secs(1),
            Duration::from_secs(5),
            Duration::from_secs(15),
        )
    }

    fn spawn_server_with(
        config: BridgeServerConfig,
    ) -> (BridgeServer, SocketAddr, Arc<StdMutex<Vec<BridgeEvent>>>) {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let server = BridgeServer::spawn(config, move |event| {
            if matches!(
                event,
                BridgeEvent::HandshakeStarted
                    | BridgeEvent::HandshakeFinished
                    | BridgeEvent::Synchronizing { .. }
            ) {
                return; // 此收集器用于协议帧断言，运行时集成测试单独断言连接阶段。
            }
            if let Ok(mut guard) = sink_events.lock() {
                guard.push(event);
            }
        })
        .expect("Bridge Server 应启动成功");
        let addr = server.local_addr();
        (server, addr, events)
    }

    fn spawn_default_server() -> (BridgeServer, SocketAddr, Arc<StdMutex<Vec<BridgeEvent>>>) {
        spawn_server_with(test_config())
    }

    fn events_snapshot(events: &Arc<StdMutex<Vec<BridgeEvent>>>) -> Vec<BridgeEvent> {
        events.lock().map(|guard| guard.clone()).unwrap_or_default()
    }

    async fn wait_for_events(
        events: &Arc<StdMutex<Vec<BridgeEvent>>>,
        predicate: impl Fn(&[BridgeEvent]) -> bool,
    ) -> Vec<BridgeEvent> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let current = events_snapshot(events);
            if predicate(&current) {
                return current;
            }
            assert!(Instant::now() < deadline, "等待 Bridge 事件超时");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn hello_message(plugin_version: &str) -> Message {
        Message::Hello(Hello {
            plugin_version: plugin_version.into(),
            ts3_api_version: 26,
            client_nonce: CLIENT_NONCE.into(),
            ts_ms: 123,
        })
    }

    fn sample_payload(tag: &str) -> SnapshotPayload {
        SnapshotPayload {
            connection_id: 1,
            self_client_id: 1000,
            sync_state: SyncState::Ready,
            revision: 1,
            server_name: Some(format!("服务器-{tag}")),
            channel_id: 42,
            channel_name: Some(format!("频道-{tag}")),
            updated_at_ms: 1000,
            members: vec![
                SnapshotMember {
                    client_id: 1000,
                    nickname: format!("成员甲-{tag}"),
                    is_self: true,
                    talk_status: TalkStatus::Talking,
                    input_muted: false,
                    output_muted: false,
                    input_hardware_disabled: false,
                    away: false,
                    is_recording: false,
                    priority_speaker: true,
                    talk_started_at_ms: Some(100),
                    last_talk_ended_at_ms: None,
                    avatar_cache_hint: None,
                },
                SnapshotMember {
                    client_id: 1001,
                    nickname: format!("成员乙-{tag}"),
                    is_self: false,
                    talk_status: TalkStatus::Silent,
                    input_muted: true,
                    output_muted: false,
                    input_hardware_disabled: false,
                    away: true,
                    is_recording: false,
                    priority_speaker: false,
                    talk_started_at_ms: None,
                    last_talk_ended_at_ms: Some(200),
                    avatar_cache_hint: None,
                },
            ],
        }
    }

    fn snapshot_message(bridge_id: &str, voice_id: u64, seq: u64, tag: &str) -> Message {
        Message::Snapshot(SnapshotFrame {
            header: DataFrameHeader {
                bridge_session_id: bridge_id.into(),
                voice_session_id: voice_id,
                seq,
            },
            payload: sample_payload(tag),
        })
    }

    fn delta_message(bridge_id: &str, voice_id: u64, seq: u64, client_id: u64) -> Message {
        Message::Delta(DeltaFrame {
            header: DataFrameHeader {
                bridge_session_id: bridge_id.into(),
                voice_session_id: voice_id,
                seq,
            },
            payload: DeltaPayload {
                kind: DeltaKind::Talk,
                client_id,
                timestamp_ms: 2000,
                talk_status: Some(TalkStatus::Whispering),
                properties: None,
                member: None,
                reason: None,
            },
        })
    }

    fn member_update_delta(bridge_id: &str, voice_id: u64, seq: u64) -> Message {
        Message::Delta(DeltaFrame {
            header: DataFrameHeader {
                bridge_session_id: bridge_id.into(),
                voice_session_id: voice_id,
                seq,
            },
            payload: DeltaPayload {
                kind: DeltaKind::MemberUpdate,
                client_id: 1000,
                timestamp_ms: 3000,
                talk_status: None,
                properties: Some(MemberPatch {
                    away: Some(true),
                    ..MemberPatch::default()
                }),
                member: None,
                reason: None,
            },
        })
    }

    fn assert_valid_bridge_session_id(value: &str) {
        assert!(!value.is_empty());
        assert!(value.len() <= 64);
        assert!(value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
    }

    struct TestClient {
        stream: TcpStream,
        buffer: Vec<u8>,
    }

    impl TestClient {
        async fn connect(addr: SocketAddr) -> Self {
            let stream = timeout(Duration::from_secs(3), TcpStream::connect(addr))
                .await
                .expect("连接 Bridge Server 超时")
                .expect("连接 Bridge Server 失败");
            let _ = stream.set_nodelay(true);
            Self {
                stream,
                buffer: Vec::new(),
            }
        }

        async fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.stream.write_all(bytes).await
        }

        async fn send_message(&mut self, message: &Message) -> io::Result<()> {
            let mut line = encode_message(message);
            line.push('\n');
            self.write_raw(line.as_bytes()).await
        }

        async fn read_message(&mut self) -> io::Result<Option<Message>> {
            loop {
                if let Some(index) = self.buffer.iter().position(|&byte| byte == b'\n') {
                    let line: Vec<u8> = self.buffer.drain(..=index).collect();
                    let payload = &line[..line.len() - 1];
                    if payload.is_empty() {
                        continue;
                    }
                    return decode_frame(payload)
                        .map(Some)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
                }
                let mut chunk = [0u8; 4096];
                let read = self.stream.read(&mut chunk).await?;
                if read == 0 {
                    return Ok(None);
                }
                self.buffer.extend_from_slice(&chunk[..read]);
            }
        }

        async fn expect_message(&mut self, wait: Duration) -> Message {
            match timeout(wait, self.read_message()).await {
                Ok(Ok(Some(message))) => message,
                Ok(Ok(None)) => panic!("连接在等待消息时提前关闭"),
                Ok(Err(error)) => panic!("读取 Bridge 消息失败: {error}"),
                Err(_) => panic!("等待 Bridge 消息超时"),
            }
        }

        async fn expect_closed(&mut self, wait: Duration) {
            let result = timeout(wait, async {
                let mut chunk = [0u8; 2048];
                loop {
                    match self.stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                }
            })
            .await;
            assert!(result.is_ok(), "连接未在预期时间内关闭");
        }

        async fn send_hello_and_read_challenge(&mut self, plugin_version: &str) -> Challenge {
            self.send_message(&hello_message(plugin_version))
                .await
                .expect("发送 hello 失败");
            match self.expect_message(Duration::from_secs(2)).await {
                Message::Challenge(challenge) => challenge,
                other => panic!("期望 challenge，收到 {other:?}"),
            }
        }

        async fn authenticate(&mut self, token: &[u8; 32], plugin_version: &str) -> AuthOk {
            let challenge = self.send_hello_and_read_challenge(plugin_version).await;
            assert_eq!(challenge.server_nonce.len(), 32);
            assert!(challenge
                .server_nonce
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
            assert!(verify_server_proof(
                &token[..],
                CLIENT_NONCE,
                &challenge.server_nonce,
                &challenge.server_proof
            ));
            let proof = client_proof(&token[..], CLIENT_NONCE, &challenge.server_nonce);
            self.send_message(&Message::Auth(Auth {
                client_proof: proof,
            }))
            .await
            .expect("发送 auth 失败");
            match self.expect_message(Duration::from_secs(2)).await {
                Message::AuthOk(auth_ok) => auth_ok,
                other => panic!("期望 auth_ok，收到 {other:?}"),
            }
        }
    }

    #[test]
    fn config_defaults_match_protocol_and_debug_redacts_token() {
        let config = BridgeServerConfig::new(
            DEFAULT_BRIDGE_PORT,
            Arc::new(BridgeSecret::from_bytes([0xab; 32])),
        );
        assert_eq!(config.handshake_timeout, Duration::from_secs(5));
        assert_eq!(config.heartbeat_interval, Duration::from_secs(5));
        assert_eq!(config.idle_timeout, Duration::from_secs(15));
        let rendered = format!("{config:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("171, 171"));
    }

    #[tokio::test]
    async fn bidirectional_hmac_authentication_succeeds() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        assert_valid_bridge_session_id(&auth_ok.bridge_session_id);

        let current = wait_for_events(&events, |events| {
            events
                .iter()
                .any(|event| matches!(event, BridgeEvent::Authenticated { .. }))
        })
        .await;
        match &current[0] {
            BridgeEvent::Authenticated {
                bridge_session_id,
                plugin_version,
            } => {
                assert_eq!(bridge_session_id, &auth_ok.bridge_session_id);
                assert_eq!(plugin_version, "1.0.0");
            }
            other => panic!("首个事件应为 authenticated，实际 {other:?}"),
        }

        client
            .send_message(&Message::Ping(Ping { ts_ms: 55 }))
            .await
            .expect("发送 ping 失败");
        match client.expect_message(Duration::from_secs(2)).await {
            Message::Pong(pong) => assert_eq!(pong.ts_ms, 55),
            other => panic!("期望 pong，收到 {other:?}"),
        }

        drop(client);
        wait_for_events(&events, |events| {
            events
                .iter()
                .any(|event| matches!(event, BridgeEvent::Disconnected { .. }))
        })
        .await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn wrong_client_proof_is_rejected_without_emitting_events() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let challenge = client.send_hello_and_read_challenge("1.0.0").await;
        let wrong_token = [0x24u8; 32];
        let wrong_proof = client_proof(&wrong_token[..], CLIENT_NONCE, &challenge.server_nonce);
        client
            .send_message(&Message::Auth(Auth {
                client_proof: wrong_proof,
            }))
            .await
            .expect("发送错误 auth 失败");
        match client.expect_message(Duration::from_secs(2)).await {
            Message::AuthErr(error) => assert_eq!(error.code, AuthErrorCode::ProofMismatch),
            other => panic!("期望 proof_mismatch，收到 {other:?}"),
        }
        client.expect_closed(Duration::from_secs(1)).await;
        assert!(events_snapshot(&events).is_empty());
        server.shutdown().await;
    }

    #[tokio::test]
    async fn handshake_timeout_sends_timeout_auth_err_and_disconnects() {
        let config = BridgeServerConfig::new(0, test_secret()).with_timeouts(
            Duration::from_millis(400),
            Duration::from_secs(5),
            Duration::from_secs(5),
        );
        let (server, addr, events) = spawn_server_with(config);
        let mut client = TestClient::connect(addr).await;
        let _challenge = client.send_hello_and_read_challenge("1.0.0").await;
        match client.expect_message(Duration::from_secs(2)).await {
            Message::AuthErr(error) => assert_eq!(error.code, AuthErrorCode::Timeout),
            other => panic!("期望 timeout，收到 {other:?}"),
        }
        client.expect_closed(Duration::from_secs(1)).await;
        assert!(events_snapshot(&events).is_empty());
        server.shutdown().await;
    }

    #[tokio::test]
    async fn unauthenticated_data_frames_are_rejected_without_events() {
        let (server, addr, events) = spawn_default_server();

        let mut direct = TestClient::connect(addr).await;
        direct
            .send_message(&snapshot_message("any-session", 9, 1, "direct"))
            .await
            .expect("发送未认证快照失败");
        match direct.expect_message(Duration::from_secs(2)).await {
            Message::AuthErr(error) => assert_eq!(error.code, AuthErrorCode::Unauthenticated),
            other => panic!("期望 unauthenticated，收到 {other:?}"),
        }
        direct.expect_closed(Duration::from_secs(1)).await;

        let mut after_hello = TestClient::connect(addr).await;
        let _challenge = after_hello.send_hello_and_read_challenge("1.0.0").await;
        after_hello
            .send_message(&snapshot_message("any-session", 9, 1, "after-hello"))
            .await
            .expect("发送未认证快照失败");
        match after_hello.expect_message(Duration::from_secs(2)).await {
            Message::AuthErr(error) => assert_eq!(error.code, AuthErrorCode::Unauthenticated),
            other => panic!("期望 unauthenticated，收到 {other:?}"),
        }
        after_hello.expect_closed(Duration::from_secs(1)).await;

        assert!(events_snapshot(&events).is_empty());
        server.shutdown().await;
    }

    #[tokio::test]
    async fn second_connection_is_rejected_busy_and_first_session_stays_usable() {
        let (server, addr, events) = spawn_default_server();
        let mut first = TestClient::connect(addr).await;
        let first_auth = first.authenticate(&TEST_TOKEN, "1.0.0").await;

        let mut second = TestClient::connect(addr).await;
        second
            .send_message(&hello_message("1.0.0"))
            .await
            .expect("发送第二连接 hello 失败");
        match second.expect_message(Duration::from_secs(2)).await {
            Message::AuthErr(error) => assert_eq!(error.code, AuthErrorCode::Busy),
            other => panic!("期望 busy，收到 {other:?}"),
        }
        second.expect_closed(Duration::from_secs(1)).await;

        first
            .send_message(&Message::Ping(Ping { ts_ms: 9 }))
            .await
            .expect("发送 ping 失败");
        match first.expect_message(Duration::from_secs(2)).await {
            Message::Pong(pong) => assert_eq!(pong.ts_ms, 9),
            other => panic!("期望 pong，收到 {other:?}"),
        }
        first
            .send_message(&snapshot_message(
                &first_auth.bridge_session_id,
                1,
                1,
                "active",
            ))
            .await
            .expect("发送快照失败");
        wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot {
                        voice_session_id: 1,
                        ..
                    }
                )
            })
        })
        .await;
        assert_eq!(
            events_snapshot(&events)
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Authenticated { .. }))
                .count(),
            1
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn stream_decoder_handles_split_and_sticky_frames() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let hello_line = format!("{}\n", encode_message(&hello_message("1.0.0")));
        let bytes = hello_line.as_bytes();
        let mut start = 0usize;
        for end in [1usize, 5, 17, 40, bytes.len()] {
            if end <= start {
                continue;
            }
            client
                .write_raw(&bytes[start..end])
                .await
                .expect("分片发送 hello 失败");
            start = end;
            tokio::task::yield_now().await;
        }
        let challenge = match client.expect_message(Duration::from_secs(2)).await {
            Message::Challenge(challenge) => challenge,
            other => panic!("期望 challenge，收到 {other:?}"),
        };
        let proof = client_proof(&TEST_TOKEN[..], CLIENT_NONCE, &challenge.server_nonce);
        let auth_line = encode_message(&Message::Auth(Auth {
            client_proof: proof,
        }));
        let ping_line = encode_message(&Message::Ping(Ping { ts_ms: 321 }));
        client
            .write_raw(format!("{auth_line}\n{ping_line}\n").as_bytes())
            .await
            .expect("粘包发送 auth+ping 失败");
        let auth_ok = match client.expect_message(Duration::from_secs(2)).await {
            Message::AuthOk(auth_ok) => auth_ok,
            other => panic!("期望 auth_ok，收到 {other:?}"),
        };
        assert_valid_bridge_session_id(&auth_ok.bridge_session_id);
        match client.expect_message(Duration::from_secs(2)).await {
            Message::Pong(pong) => assert_eq!(pong.ts_ms, 321),
            other => panic!("期望 pong，收到 {other:?}"),
        }

        let snapshot = snapshot_message(&auth_ok.bridge_session_id, 5, 1, "sticky");
        let delta = member_update_delta(&auth_ok.bridge_session_id, 5, 2);
        client
            .write_raw(
                format!(
                    "{}\n{}\n",
                    encode_message(&snapshot),
                    encode_message(&delta)
                )
                .as_bytes(),
            )
            .await
            .expect("粘包发送快照与增量失败");
        let current = wait_for_events(&events, |events| {
            events
                .iter()
                .any(|event| matches!(event, BridgeEvent::Snapshot { .. }))
                && events
                    .iter()
                    .any(|event| matches!(event, BridgeEvent::Delta { .. }))
        })
        .await;
        assert_eq!(
            current
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Snapshot { .. }))
                .count(),
            1
        );
        assert_eq!(
            current
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Delta { .. }))
                .count(),
            1
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn malformed_frames_disconnect_safely_and_server_remains_usable() {
        let (server, addr, _events) = spawn_default_server();

        let mut invalid_json = TestClient::connect(addr).await;
        invalid_json
            .write_raw(b"{\"v\":1,\"type\":\n")
            .await
            .expect("发送非法 JSON 失败");
        invalid_json.expect_closed(Duration::from_secs(1)).await;

        let mut invalid_utf8 = TestClient::connect(addr).await;
        invalid_utf8
            .write_raw(b"\xff\xfe\xfa\n")
            .await
            .expect("发送非法 UTF-8 失败");
        invalid_utf8.expect_closed(Duration::from_secs(1)).await;

        let mut oversized = TestClient::connect(addr).await;
        let oversized_frame = vec![b'a'; MAX_FRAME_BYTES + 1];
        let _ = oversized.write_raw(&oversized_frame).await;
        oversized.expect_closed(Duration::from_secs(1)).await;

        let mut valid = TestClient::connect(addr).await;
        let auth_ok = valid.authenticate(&TEST_TOKEN, "1.0.0").await;
        assert_valid_bridge_session_id(&auth_ok.bridge_session_id);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn snapshot_chunks_reassemble_in_order() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let payload = sample_payload("分片");
        let text = encode_snapshot_payload(&payload);
        let chars: Vec<char> = text.chars().collect();
        let total_chunks = 3u32;
        let chunk_chars = chars.len().div_ceil(total_chunks as usize);
        for index in 0..total_chunks as usize {
            let start = index * chunk_chars;
            let end = ((index + 1) * chunk_chars).min(chars.len());
            assert!(start < end, "测试分片必须非空");
            let data: String = chars[start..end].iter().collect();
            let message = Message::SnapshotChunk(SnapshotChunk {
                header: DataFrameHeader {
                    bridge_session_id: auth_ok.bridge_session_id.clone(),
                    voice_session_id: 7,
                    seq: (index + 1) as u64,
                },
                chunk_index: index as u32,
                total_chunks,
                data,
            });
            client
                .send_message(&message)
                .await
                .expect("发送快照分片失败");
        }
        let current = wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot {
                        voice_session_id: 7,
                        ..
                    }
                )
            })
        })
        .await;
        let snapshot = current
            .into_iter()
            .find_map(|event| match event {
                BridgeEvent::Snapshot {
                    voice_session_id: 7,
                    payload,
                    ..
                } => Some(payload),
                _ => None,
            })
            .expect("应收到重组后的快照");
        assert_eq!(snapshot, payload);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn large_snapshot_reassembles_before_burst_deltas() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let mut payload = sample_payload("large");
        let template = payload.members[0].clone();
        payload.members = (1..=120)
            .map(|client_id| SnapshotMember {
                client_id,
                nickname: format!("Perf {client_id} {}", "压测".repeat(92)),
                is_self: client_id == 1,
                ..template.clone()
            })
            .collect();
        payload.self_client_id = 1;
        let text = encode_snapshot_payload(&payload);
        assert!(text.len() > 65536);

        let chars: Vec<_> = text.chars().collect();
        let mut wire = String::new();
        let mut seq = 0;
        let mut append = |message| {
            wire.push_str(&encode_message(&message));
            wire.push('\n');
        };
        for (index, part) in chars.chunks(8192).enumerate() {
            seq += 1;
            append(Message::SnapshotChunk(SnapshotChunk {
                header: DataFrameHeader {
                    bridge_session_id: auth.bridge_session_id.clone(),
                    voice_session_id: 7,
                    seq,
                },
                chunk_index: index as u32,
                total_chunks: chars.len().div_ceil(8192) as u32,
                data: part.iter().collect(),
            }));
        }
        let expected: Vec<_> = (1..=320).map(|index| 1 + index % 120).collect();
        for &client_id in &expected {
            seq += 1;
            append(delta_message(&auth.bridge_session_id, 7, seq, client_id));
        }
        let start = Instant::now();
        client.write_raw(wire.as_bytes()).await.unwrap();
        let current = wait_for_events(&events, |events| {
            events
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Delta { .. }))
                .count()
                >= expected.len()
        })
        .await;
        let data: Vec<_> = current
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot { .. } | BridgeEvent::Delta { .. }
                )
            })
            .collect();
        assert!(
            matches!(data[0], BridgeEvent::Snapshot { payload: rebuilt, .. } if *rebuilt == payload)
        );
        let actual: Vec<_> = data[1..]
            .iter()
            .map(|event| match event {
                BridgeEvent::Delta { payload, .. } => payload.client_id,
                _ => panic!("增量之前只应收到一个快照"),
            })
            .collect();
        assert_eq!(actual, expected);
        eprintln!(
            "120 人快照和 320 条增量发布耗时 {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
        server.shutdown().await;
    }

    async fn start_incomplete_snapshot(client: &mut TestClient, bridge_id: &str) {
        client
            .send_message(&snapshot_message(bridge_id, 7, 1, "initial"))
            .await
            .unwrap();
        client
            .send_message(&snapshot_chunk(bridge_id, 7, 2, 0, "{"))
            .await
            .unwrap();
    }

    fn snapshot_chunk(bridge_id: &str, voice_id: u64, seq: u64, index: u32, data: &str) -> Message {
        Message::SnapshotChunk(SnapshotChunk {
            header: DataFrameHeader {
                bridge_session_id: bridge_id.into(),
                voice_session_id: voice_id,
                seq,
            },
            chunk_index: index,
            total_chunks: 2,
            data: data.into(),
        })
    }

    fn assert_server_resync(message: Message, bridge_id: &str) {
        let Message::ResyncReq(request) = message else {
            panic!("期望 resync_req，收到 {message:?}");
        };
        assert_eq!(request.bridge_session_id, bridge_id);
        assert_eq!(request.reason, ResyncReason::ServerRequest);
    }

    async fn assert_snapshot_recovery(
        client: &mut TestClient,
        events: &Arc<StdMutex<Vec<BridgeEvent>>>,
        bridge_id: &str,
        recovery_seq: u64,
    ) {
        client
            .send_message(&snapshot_message(bridge_id, 7, recovery_seq, "recovered"))
            .await
            .unwrap();
        client
            .send_message(&delta_message(bridge_id, 7, recovery_seq + 1, 1001))
            .await
            .unwrap();
        let current = wait_for_events(events, |events| {
            events
                .iter()
                .any(|event| matches!(event, BridgeEvent::Delta { .. }))
        })
        .await;
        let snapshots: Vec<_> = current
            .iter()
            .filter_map(|event| match event {
                BridgeEvent::Snapshot { payload, .. } => Some(payload),
                _ => None,
            })
            .collect();
        assert_eq!(
            snapshots,
            [&sample_payload("initial"), &sample_payload("recovered")]
        );
        assert_eq!(
            current
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Delta { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn snapshot_chunk_deadline_expires_despite_live_heartbeats() {
        let mut config = test_config();
        config.snapshot_chunk_timeout = Duration::from_millis(220);
        let (server, addr, events) = spawn_server_with(config);
        let mut client = TestClient::connect(addr).await;
        let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        start_incomplete_snapshot(&mut client, &auth.bridge_session_id).await;

        timeout(Duration::from_secs(2), async {
            let mut heartbeats = 0;
            loop {
                client
                    .send_message(&Message::Ping(Ping { ts_ms: heartbeats }))
                    .await
                    .unwrap();
                match client.expect_message(Duration::from_secs(1)).await {
                    Message::Pong(pong) => {
                        assert_eq!(pong.ts_ms, heartbeats);
                        heartbeats += 1;
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    request => {
                        assert!(heartbeats > 0);
                        assert_server_resync(request, &auth.bridge_session_id);
                        // 请求可能先于本轮心跳的回复抵达。
                        assert_eq!(
                            client.expect_message(Duration::from_secs(1)).await,
                            Message::Pong(Pong { ts_ms: heartbeats })
                        );
                        break;
                    }
                }
            }
        })
        .await
        .expect("持续心跳时分片期限仍应触发");
        assert_snapshot_recovery(&mut client, &events, &auth.bridge_session_id, 3).await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn delta_interrupts_snapshot_chunks_and_requests_only_one_recovery() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let bridge_id = &auth.bridge_session_id;
        start_incomplete_snapshot(&mut client, bridge_id).await;
        client
            .send_message(&delta_message(bridge_id, 7, 3, 1001))
            .await
            .unwrap();
        assert_server_resync(
            client.expect_message(Duration::from_secs(1)).await,
            bridge_id,
        );
        client
            .send_message(&Message::SnapshotChunk(SnapshotChunk {
                header: DataFrameHeader {
                    bridge_session_id: bridge_id.clone(),
                    voice_session_id: 7,
                    seq: 4,
                },
                chunk_index: 1,
                total_chunks: 2,
                data: "}".into(),
            }))
            .await
            .unwrap();
        client
            .send_message(&delta_message(bridge_id, 7, 5, 1001))
            .await
            .unwrap();
        client
            .send_message(&Message::Ping(Ping { ts_ms: 19 }))
            .await
            .unwrap();
        assert_eq!(
            client.expect_message(Duration::from_secs(1)).await,
            Message::Pong(Pong { ts_ms: 19 })
        );
        assert_snapshot_recovery(&mut client, &events, bridge_id, 6).await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn failed_snapshot_chunk_retry_requests_resync_again() {
        for interrupted in [false, true] {
            let mut config = test_config();
            config.snapshot_chunk_timeout = Duration::from_millis(220);
            let (server, addr, events) = spawn_server_with(config);
            let mut client = TestClient::connect(addr).await;
            let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
            let bridge_id = &auth.bridge_session_id;
            start_incomplete_snapshot(&mut client, bridge_id).await;
            let wait = Duration::from_secs(2);
            assert_server_resync(client.expect_message(wait).await, bridge_id);

            client
                .send_message(&snapshot_chunk(bridge_id, 7, 3, 0, "{"))
                .await
                .unwrap();
            let mut next_seq = 4;
            if interrupted {
                client
                    .send_message(&delta_message(bridge_id, 7, next_seq, 1001))
                    .await
                    .unwrap();
                next_seq += 1;
            }
            assert_server_resync(client.expect_message(wait).await, bridge_id);

            for seq in next_seq..next_seq + 2 {
                client
                    .send_message(&delta_message(bridge_id, 7, seq, 1001))
                    .await
                    .unwrap();
            }
            client
                .send_message(&Message::Ping(Ping { ts_ms: 23 }))
                .await
                .unwrap();
            assert_eq!(
                client.expect_message(wait).await,
                Message::Pong(Pong { ts_ms: 23 })
            );
            assert_snapshot_recovery(&mut client, &events, bridge_id, next_seq + 2).await;
            server.shutdown().await;
        }
    }

    #[tokio::test]
    async fn stale_voice_frames_do_not_interrupt_newer_snapshot_chunks() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let bridge_id = &auth.bridge_session_id;
        let payload = sample_payload("new voice session");
        let encoded = encode_snapshot_payload(&payload);
        let (first, last) = encoded.split_at(1);

        for message in [
            snapshot_message(bridge_id, 7, 1, "old voice session"),
            snapshot_chunk(bridge_id, 8, 2, 0, first),
            delta_message(bridge_id, 7, 3, 1001),
            snapshot_chunk(bridge_id, 7, 4, 0, "{"),
            snapshot_message(bridge_id, 7, 5, "stale snapshot"),
            snapshot_chunk(bridge_id, 8, 6, 1, last),
            delta_message(bridge_id, 8, 7, 1001),
            Message::Ping(Ping { ts_ms: 24 }),
        ] {
            client.send_message(&message).await.unwrap();
        }
        assert_eq!(
            client.expect_message(Duration::from_secs(1)).await,
            Message::Pong(Pong { ts_ms: 24 })
        );

        let data_events: Vec<_> = events_snapshot(&events)
            .into_iter()
            .filter(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot { .. } | BridgeEvent::Delta { .. }
                )
            })
            .collect();
        assert!(matches!(
            &data_events[..],
            [BridgeEvent::Snapshot { voice_session_id: 7, .. },
             BridgeEvent::Snapshot { voice_session_id: 8, payload: rebuilt, .. },
             BridgeEvent::Delta { voice_session_id: 8, .. }] if *rebuilt == payload
        ));
        server.shutdown().await;
    }

    #[tokio::test]
    async fn whole_snapshot_replaces_pending_chunks_without_resync_request() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let bridge_id = &auth.bridge_session_id;
        start_incomplete_snapshot(&mut client, bridge_id).await;
        assert_snapshot_recovery(&mut client, &events, bridge_id, 3).await;
        client
            .send_message(&Message::Ping(Ping { ts_ms: 21 }))
            .await
            .unwrap();
        assert_eq!(
            client.expect_message(Duration::from_secs(1)).await,
            Message::Pong(Pong { ts_ms: 21 })
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn oversized_snapshot_chunks_are_rejected_and_resync_recovers() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let data = "a".repeat(60_000);
        let total_chunks = 9u32;
        for index in 0..total_chunks {
            let message = Message::SnapshotChunk(SnapshotChunk {
                header: DataFrameHeader {
                    bridge_session_id: auth_ok.bridge_session_id.clone(),
                    voice_session_id: 5,
                    seq: (index + 1) as u64,
                },
                chunk_index: index,
                total_chunks,
                data: data.clone(),
            });
            client
                .send_message(&message)
                .await
                .expect("发送超限分片失败");
        }
        match client.expect_message(Duration::from_secs(3)).await {
            Message::ResyncReq(request) => {
                assert_eq!(request.bridge_session_id, auth_ok.bridge_session_id);
                assert_eq!(request.reason, ResyncReason::ServerRequest);
            }
            other => panic!("期望 resync_req，收到 {other:?}"),
        }
        assert!(!events_snapshot(&events).iter().any(|event| matches!(
            event,
            BridgeEvent::Snapshot {
                voice_session_id: 5,
                ..
            }
        )));

        client
            .send_message(&snapshot_message(
                &auth_ok.bridge_session_id,
                6,
                10,
                "recovered",
            ))
            .await
            .expect("发送恢复快照失败");
        wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot {
                        voice_session_id: 6,
                        ..
                    }
                )
            })
        })
        .await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn heartbeat_ping_pong_keepalive_and_idle_timeout() {
        let config = BridgeServerConfig::new(0, test_secret()).with_timeouts(
            Duration::from_secs(1),
            Duration::from_millis(50),
            Duration::from_millis(500),
        );
        let (server, addr, _events) = spawn_server_with(config);
        let mut client = TestClient::connect(addr).await;
        let _auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;

        let server_ping = match client.expect_message(Duration::from_millis(400)).await {
            Message::Ping(ping) => ping,
            other => panic!("期望服务端心跳 ping，收到 {other:?}"),
        };
        assert!(server_ping.ts_ms > 0);
        client
            .send_message(&Message::Pong(Pong {
                ts_ms: server_ping.ts_ms,
            }))
            .await
            .expect("发送 pong 失败");

        client
            .send_message(&Message::Ping(Ping { ts_ms: 777 }))
            .await
            .expect("发送客户端 ping 失败");
        let pong = loop {
            match client.expect_message(Duration::from_millis(400)).await {
                Message::Pong(pong) => break pong,
                Message::Ping(ping) => {
                    client
                        .send_message(&Message::Pong(Pong { ts_ms: ping.ts_ms }))
                        .await
                        .expect("回复心跳失败");
                }
                other => panic!("期望 pong 或 ping，收到 {other:?}"),
            }
        };
        assert_eq!(pong.ts_ms, 777);

        let keep_until = Instant::now() + Duration::from_millis(700);
        loop {
            let now = Instant::now();
            if now >= keep_until {
                break;
            }
            let wait = (keep_until - now).min(Duration::from_millis(200));
            match timeout(wait, client.read_message()).await {
                Ok(Ok(Some(Message::Ping(ping)))) => {
                    client
                        .send_message(&Message::Pong(Pong { ts_ms: ping.ts_ms }))
                        .await
                        .expect("回复心跳失败");
                }
                Ok(Ok(Some(_))) => {}
                Ok(Ok(None)) => panic!("持续应答心跳期间连接不应关闭"),
                Ok(Err(error)) => panic!("读取心跳失败: {error}"),
                Err(_) => {}
            }
        }

        client.expect_closed(Duration::from_secs(2)).await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn seq_gap_requests_resync_and_recovers_through_new_snapshot() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        let initial_payload = sample_payload("initial");
        client
            .send_message(&Message::Snapshot(SnapshotFrame {
                header: DataFrameHeader {
                    bridge_session_id: auth_ok.bridge_session_id.clone(),
                    voice_session_id: 10,
                    seq: 1,
                },
                payload: initial_payload.clone(),
            }))
            .await
            .expect("发送初始快照失败");
        wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot {
                        voice_session_id: 10,
                        ..
                    }
                )
            })
        })
        .await;

        client
            .send_message(&delta_message(&auth_ok.bridge_session_id, 10, 3, 1000))
            .await
            .expect("发送断层增量失败");
        match client.expect_message(Duration::from_secs(2)).await {
            Message::ResyncReq(request) => {
                assert_eq!(request.bridge_session_id, auth_ok.bridge_session_id);
                assert_eq!(request.reason, ResyncReason::SeqGap);
            }
            other => panic!("期望 seq_gap resync_req，收到 {other:?}"),
        }
        assert!(!events_snapshot(&events).iter().any(|event| matches!(
            event,
            BridgeEvent::Delta {
                voice_session_id: 10,
                ..
            }
        )));

        let recovered_payload = sample_payload("recovered");
        client
            .send_message(&Message::Snapshot(SnapshotFrame {
                header: DataFrameHeader {
                    bridge_session_id: auth_ok.bridge_session_id.clone(),
                    voice_session_id: 11,
                    seq: 2,
                },
                payload: recovered_payload.clone(),
            }))
            .await
            .expect("发送恢复快照失败");
        wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Snapshot {
                        voice_session_id: 11,
                        ..
                    }
                )
            })
        })
        .await;

        client
            .send_message(&delta_message(&auth_ok.bridge_session_id, 11, 3, 1002))
            .await
            .expect("发送恢复后增量失败");
        wait_for_events(&events, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    BridgeEvent::Delta {
                        voice_session_id: 11,
                        ..
                    }
                )
            })
        })
        .await;

        client
            .send_message(&delta_message(&auth_ok.bridge_session_id, 10, 4, 1003))
            .await
            .expect("发送旧语音会话增量失败");
        client
            .send_message(&delta_message(&auth_ok.bridge_session_id, 11, 5, 1004))
            .await
            .expect("发送新语音会话增量失败");
        let current = wait_for_events(&events, |events| {
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        BridgeEvent::Delta {
                            voice_session_id: 11,
                            ..
                        }
                    )
                })
                .count()
                == 2
        })
        .await;
        let snapshots: Vec<(u64, SnapshotPayload)> = current
            .iter()
            .filter_map(|event| match event {
                BridgeEvent::Snapshot {
                    voice_session_id,
                    payload,
                    ..
                } => Some((*voice_session_id, payload.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            snapshots,
            vec![(10, initial_payload), (11, recovered_payload)]
        );
        assert_eq!(
            current
                .iter()
                .filter(|event| matches!(event, BridgeEvent::Delta { .. }))
                .count(),
            2
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn listener_and_connections_share_one_secret_owner_until_shutdown() {
        let token = test_secret();
        let owner = Arc::downgrade(&token);
        let config = BridgeServerConfig::new(0, token);
        assert!(Arc::ptr_eq(&config.clone().token, &config.token));
        let (server, addr, _) = spawn_server_with(config);
        let mut client = TestClient::connect(addr).await;
        let _auth = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        assert_eq!(owner.strong_count(), 2);
        server.shutdown().await;
        assert!(owner.upgrade().is_none());
    }

    #[tokio::test]
    async fn shutdown_releases_listener_and_allows_rebinding_same_port() {
        let (server, addr, _events) = spawn_default_server();
        let port = addr.port();
        server.shutdown().await;

        let config = BridgeServerConfig::new(port, test_secret()).with_timeouts(
            Duration::from_secs(1),
            Duration::from_secs(5),
            Duration::from_secs(15),
        );
        let (second, second_addr, _second_events) = spawn_server_with(config);
        assert_eq!(second_addr, addr);
        second.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_cancels_active_connection_and_stops_listener() {
        let (server, addr, events) = spawn_default_server();
        let mut client = TestClient::connect(addr).await;
        let _auth_ok = client.authenticate(&TEST_TOKEN, "1.0.0").await;
        timeout(Duration::from_secs(2), server.shutdown())
            .await
            .expect("Bridge Server 关机应在有界时间内完成");
        client.expect_closed(Duration::from_secs(1)).await;
        assert!(events_snapshot(&events)
            .iter()
            .any(|event| matches!(event, BridgeEvent::Disconnected { .. })));

        if let Ok(Ok(_)) = timeout(Duration::from_millis(500), TcpStream::connect(addr)).await {
            panic!("监听端口在关机后仍可连接");
        }
    }

    #[tokio::test]
    async fn listener_binds_loopback_with_exclusive_address_use() {
        let (server, addr, _events) = spawn_default_server();
        assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);

        let second = BridgeServer::spawn(
            BridgeServerConfig::new(addr.port(), test_secret()).with_timeouts(
                Duration::from_secs(1),
                Duration::from_secs(5),
                Duration::from_secs(15),
            ),
            |_| {},
        );
        assert!(
            second.is_err(),
            "占用端口时第二个 Bridge Server 不应绑定成功"
        );

        #[cfg(windows)]
        {
            let socket = TcpSocket::new_v4().expect("创建测试 socket 失败");
            socket.set_reuseaddr(true).expect("启用 SO_REUSEADDR 失败");
            assert!(
                socket.bind(addr).is_err(),
                "SO_EXCLUSIVEADDRUSE 生效时启用 SO_REUSEADDR 的绑定必须失败"
            );
        }
        server.shutdown().await;
    }
}
