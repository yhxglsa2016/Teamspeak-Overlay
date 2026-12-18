//! Local-only WebSocket transport for TeamSpeak Remote Apps.
//!
//! Connections are restricted to `ws://127.0.0.1:<port>`. The socket runs in a dedicated task
//! communicating through an event channel and a command channel; closing or cancelling the
//! client shuts down and joins that task so no background task leaks.

use std::{fmt, io, time::Duration};

use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        protocol::{Message, WebSocketConfig},
        Error as TungsteniteError,
    },
    MaybeTlsStream, WebSocketStream,
};

pub const DEFAULT_TS6_PORT: u16 = 5899;
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const EVENT_CHANNEL_CAPACITY: usize = 64;
const COMMAND_CHANNEL_CAPACITY: usize = 16;
const CLOSE_FRAME_TIMEOUT: Duration = Duration::from_millis(250);
const CLOSE_JOIN_TIMEOUT: Duration = Duration::from_millis(500);
const ABORT_JOIN_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("TS6 端口无效")]
    InvalidPort,
    #[error("当前没有可用的异步运行时")]
    NoRuntime,
    #[error("TS6 通道已关闭")]
    Closed,
}

#[derive(Clone, Debug)]
pub struct TransportConfig {
    pub port: u16,
    pub connect_timeout: Duration,
    pub max_message_bytes: usize,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_TS6_PORT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum TransportEvent {
    Opened,
    Message(String),
    /// `code` is `None` for an abnormal connection termination (equivalent to close code 1006).
    Closed {
        code: Option<u16>,
        reason: Option<String>,
    },
    Failed {
        message: String,
    },
}

impl fmt::Debug for TransportEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opened => formatter.write_str("Opened"),
            Self::Message(payload) => formatter
                .debug_tuple("Message")
                .field(&format_args!("[REDACTED; len={}]", payload.len()))
                .finish(),
            Self::Closed { code, reason } => formatter
                .debug_struct("Closed")
                .field("code", code)
                .field("reason", &reason.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::Failed { .. } => formatter
                .debug_struct("Failed")
                .field("message", &"[REDACTED]")
                .finish(),
        }
    }
}

enum TransportCommand {
    SendText(String),
    Close,
    Cancel,
}

impl fmt::Debug for TransportCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SendText(_) => formatter.write_str("SendText([REDACTED])"),
            Self::Close => formatter.write_str("Close"),
            Self::Cancel => formatter.write_str("Cancel"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShutdownMode {
    Running,
    GracefulClose,
    Cancel,
}

pub struct TransportClient {
    commands: mpsc::Sender<TransportCommand>,
    shutdown: watch::Sender<ShutdownMode>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for TransportClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransportClient")
            .field("command_channel_closed", &self.commands.is_closed())
            .finish()
    }
}

impl TransportClient {
    /// Build the only permitted TS6 endpoint URI.
    pub fn endpoint_uri(port: u16) -> Result<String, TransportError> {
        if port == 0 {
            return Err(TransportError::InvalidPort);
        }
        Ok(format!("ws://127.0.0.1:{port}"))
    }

    pub fn spawn(
        config: TransportConfig,
    ) -> Result<(Self, mpsc::Receiver<TransportEvent>), TransportError> {
        Self::endpoint_uri(config.port)?;
        let handle =
            tokio::runtime::Handle::try_current().map_err(|_| TransportError::NoRuntime)?;
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(ShutdownMode::Running);
        let join = handle.spawn(run_transport(config, event_tx, command_rx, shutdown_rx));
        Ok((
            Self {
                commands: command_tx,
                shutdown: shutdown_tx,
                join: Some(join),
            },
            event_rx,
        ))
    }

    pub async fn send_text(&self, text: String) -> Result<(), TransportError> {
        self.commands
            .send(TransportCommand::SendText(text))
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Close the WebSocket gracefully and wait up to a bounded timeout for the transport task to finish.
    pub async fn close(mut self) {
        let _ = self.shutdown.send_replace(ShutdownMode::GracefulClose);
        let _ = self.commands.try_send(TransportCommand::Close);
        self.join_task().await;
    }

    /// Actively cancel the WebSocket and wait up to a bounded timeout for the transport task to finish.
    pub async fn cancel(mut self) {
        let _ = self.shutdown.send_replace(ShutdownMode::Cancel);
        let _ = self.commands.try_send(TransportCommand::Cancel);
        self.join_task().await;
    }

    async fn join_task(&mut self) {
        if let Some(mut join) = self.join.take() {
            if tokio::time::timeout(CLOSE_JOIN_TIMEOUT, &mut join)
                .await
                .is_err()
            {
                join.abort();
                let _ = tokio::time::timeout(ABORT_JOIN_TIMEOUT, join).await;
            }
        }
    }
}

impl Drop for TransportClient {
    fn drop(&mut self) {
        let _ = self.shutdown.send_replace(ShutdownMode::Cancel);
        if let Some(join) = self.join.take() {
            let _ = self.commands.try_send(TransportCommand::Cancel);
            join.abort();
        }
    }
}

async fn wait_shutdown(shutdown_rx: &mut watch::Receiver<ShutdownMode>) -> ShutdownMode {
    let current = *shutdown_rx.borrow();
    if current != ShutdownMode::Running {
        return current;
    }
    match shutdown_rx
        .wait_for(|mode| *mode != ShutdownMode::Running)
        .await
    {
        Ok(mode) => *mode,
        Err(_) => ShutdownMode::Cancel,
    }
}

async fn send_graceful_close<S>(sink: &mut S)
where
    S: futures_util::Sink<Message> + Unpin,
{
    let _ = tokio::time::timeout(CLOSE_FRAME_TIMEOUT, async {
        let _ = sink.send(Message::Close(None)).await;
        let _ = sink.flush().await;
    })
    .await;
}

async fn run_transport(
    config: TransportConfig,
    event_tx: mpsc::Sender<TransportEvent>,
    command_rx: mpsc::Receiver<TransportCommand>,
    mut shutdown_rx: watch::Receiver<ShutdownMode>,
) {
    let uri = match TransportClient::endpoint_uri(config.port) {
        Ok(uri) => uri,
        Err(error) => {
            let _ = send_event(
                &event_tx,
                &mut shutdown_rx,
                TransportEvent::Failed {
                    message: error.to_string(),
                },
            )
            .await;
            return;
        }
    };

    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(config.max_message_bytes))
        .max_frame_size(Some(config.max_message_bytes));

    let connection = tokio::select! {
        biased;
        _ = wait_shutdown(&mut shutdown_rx) => return,
        result = tokio::time::timeout(
            config.connect_timeout,
            connect_async_with_config(uri.as_str(), Some(ws_config), false),
        ) => result,
    };

    let (socket, _response) = match connection {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            let _ = send_event(
                &event_tx,
                &mut shutdown_rx,
                TransportEvent::Failed {
                    message: connect_error_message(&error),
                },
            )
            .await;
            return;
        }
        Err(_) => {
            let _ = send_event(
                &event_tx,
                &mut shutdown_rx,
                TransportEvent::Failed {
                    message: "连接 TS6 Remote Apps 超时".into(),
                },
            )
            .await;
            return;
        }
    };

    if !send_event(&event_tx, &mut shutdown_rx, TransportEvent::Opened).await {
        if *shutdown_rx.borrow() == ShutdownMode::GracefulClose {
            let (mut sink, _stream) = socket.split();
            send_graceful_close(&mut sink).await;
        }
        return;
    }

    run_connected(
        socket,
        config.max_message_bytes,
        event_tx,
        command_rx,
        shutdown_rx,
    )
    .await;
}

async fn run_connected(
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    max_message_bytes: usize,
    event_tx: mpsc::Sender<TransportEvent>,
    mut command_rx: mpsc::Receiver<TransportCommand>,
    mut shutdown_rx: watch::Receiver<ShutdownMode>,
) {
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            biased;
            mode = wait_shutdown(&mut shutdown_rx) => {
                if mode == ShutdownMode::GracefulClose {
                    send_graceful_close(&mut sink).await;
                }
                break;
            }
            command = command_rx.recv() => {
                match command {
                    Some(TransportCommand::SendText(text)) => {
                        let send_outcome = tokio::select! {
                            biased;
                            mode = wait_shutdown(&mut shutdown_rx) => Err(Some(mode)),
                            result = sink.send(Message::Text(text.into())) => match result {
                                Ok(()) => Ok(()),
                                Err(error) => {
                                    send_closed_error(&event_tx, &mut shutdown_rx, &error).await;
                                    Err(None)
                                }
                            },
                        };
                        match send_outcome {
                            Ok(()) => {}
                            Err(Some(ShutdownMode::GracefulClose)) => {
                                send_graceful_close(&mut sink).await;
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    Some(TransportCommand::Close) => {
                        send_graceful_close(&mut sink).await;
                        break;
                    }
                    Some(TransportCommand::Cancel) => {
                        break;
                    }
                    None => {
                        send_graceful_close(&mut sink).await;
                        break;
                    }
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > max_message_bytes {
                            let _ = send_event(&event_tx, &mut shutdown_rx, TransportEvent::Closed {
                                code: None,
                                reason: Some("收到的 TS6 消息超过大小上限".into()),
                            }).await;
                            break;
                        }
                        if !send_event(&event_tx, &mut shutdown_rx, TransportEvent::Message(text.to_string())).await {
                            if *shutdown_rx.borrow() == ShutdownMode::GracefulClose {
                                send_graceful_close(&mut sink).await;
                            }
                            break;
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        let _ = send_event(&event_tx, &mut shutdown_rx, TransportEvent::Closed {
                            code: None,
                            reason: Some("收到非文本帧".into()),
                        }).await;
                        break;
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        let code = close_code(frame);
                        send_graceful_close(&mut sink).await;
                        // 严禁把远端自由文本 reason 透传到上层错误字段。
                        let _ = send_event(&event_tx, &mut shutdown_rx, TransportEvent::Closed {
                            code,
                            reason: None,
                        }).await;
                        break;
                    }
                    Some(Err(error)) => {
                        send_closed_error(&event_tx, &mut shutdown_rx, &error).await;
                        break;
                    }
                    None => {
                        let _ = send_event(&event_tx, &mut shutdown_rx, TransportEvent::Closed {
                            code: None,
                            reason: Some("连接被对端异常中断".into()),
                        }).await;
                        break;
                    }
                }
            }
        }
    }
}

fn close_code(frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> Option<u16> {
    frame.map(|frame| u16::from(frame.code))
}

fn connect_error_message(error: &TungsteniteError) -> String {
    match error {
        TungsteniteError::Io(source) => match source.kind() {
            io::ErrorKind::ConnectionRefused => "无法连接 TS6 Remote Apps（本地端口未监听）".into(),
            io::ErrorKind::TimedOut => "连接 TS6 Remote Apps 超时".into(),
            io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
                "无法连接 TS6 Remote Apps（本地连接被重置）".into()
            }
            _ => "无法连接 TS6 Remote Apps（本地网络错误）".into(),
        },
        _ => "无法连接 TS6 Remote Apps".into(),
    }
}

async fn send_closed_error(
    event_tx: &mpsc::Sender<TransportEvent>,
    shutdown_rx: &mut watch::Receiver<ShutdownMode>,
    error: &TungsteniteError,
) {
    let reason = match error {
        TungsteniteError::Capacity(_) => "收到的 TS6 消息超过大小上限".to_owned(),
        TungsteniteError::Protocol(_) => "连接被对端异常中断".to_owned(),
        TungsteniteError::ConnectionClosed => "连接已关闭".to_owned(),
        TungsteniteError::Io(source) => match source.kind() {
            io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
                "连接被对端重置".to_owned()
            }
            io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof => "连接意外中断".to_owned(),
            io::ErrorKind::TimedOut => "连接读写超时".to_owned(),
            _ => "连接异常中断".to_owned(),
        },
        _ => "连接异常中断".to_owned(),
    };
    let _ = send_event(
        event_tx,
        shutdown_rx,
        TransportEvent::Closed {
            code: None,
            reason: Some(reason),
        },
    )
    .await;
}

async fn send_event(
    event_tx: &mpsc::Sender<TransportEvent>,
    shutdown_rx: &mut watch::Receiver<ShutdownMode>,
    event: TransportEvent,
) -> bool {
    if *shutdown_rx.borrow() != ShutdownMode::Running {
        return false;
    }
    tokio::select! {
        biased;
        _ = wait_shutdown(shutdown_rx) => false,
        result = event_tx.send(event) => result.is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        accept_async,
        tungstenite::protocol::{frame::coding::CloseCode, CloseFrame},
    };

    fn test_config(port: u16) -> TransportConfig {
        TransportConfig {
            port,
            connect_timeout: Duration::from_secs(2),
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
        }
    }

    #[test]
    fn endpoint_is_loopback_only_and_rejects_zero_port() {
        assert_eq!(
            TransportClient::endpoint_uri(DEFAULT_TS6_PORT).unwrap(),
            "ws://127.0.0.1:5899"
        );
        assert_eq!(
            TransportClient::endpoint_uri(16000).unwrap(),
            "ws://127.0.0.1:16000"
        );
        assert!(matches!(
            TransportClient::endpoint_uri(0),
            Err(TransportError::InvalidPort)
        ));
    }

    #[tokio::test]
    async fn connects_sends_receives_and_closes_gracefully(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = accept_async(stream).await?;
            let first = socket.next().await;
            match first {
                Some(Ok(Message::Text(text))) => assert_eq!(text.as_str(), "ping"),
                other => panic!("unexpected frame: {other:?}"),
            }
            socket.send(Message::Text("pong".into())).await?;
            let close = socket.next().await;
            assert!(matches!(close, Some(Ok(Message::Close(_))) | None));
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let (client, mut events) = TransportClient::spawn(test_config(port))?;
        let opened = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "open timeout")?
            .ok_or("event channel closed")?;
        assert_eq!(opened, TransportEvent::Opened);
        client.send_text("ping".into()).await?;
        let message = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "message timeout")?
            .ok_or("event channel closed")?;
        assert_eq!(message, TransportEvent::Message("pong".into()));
        client.close().await;
        server.await?.map_err(|error| error.to_string())?;
        Ok(())
    }

    #[tokio::test]
    async fn reports_peer_close_and_abnormal_disconnect() -> Result<(), Box<dyn std::error::Error>>
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = accept_async(stream).await?;
            socket
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "done".into(),
                })))
                .await?;
            let _ = socket.next().await;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let (client, mut events) = TransportClient::spawn(test_config(port))?;
        let mut closed = None;
        for _ in 0..2 {
            let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .map_err(|_| "event timeout")?
                .ok_or("event channel closed")?;
            if let TransportEvent::Closed { code, .. } = event {
                closed = Some(code);
                break;
            }
        }
        assert_eq!(closed, Some(Some(1000)));
        client.cancel().await;
        server.await?.map_err(|error| error.to_string())?;

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let socket = accept_async(stream).await?;
            drop(socket);
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        let (client, mut events) = TransportClient::spawn(test_config(port))?;
        let mut abnormal = false;
        for _ in 0..3 {
            let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            else {
                break;
            };
            if let TransportEvent::Closed { code: None, .. } = event {
                abnormal = true;
                break;
            }
        }
        assert!(abnormal, "abnormal close should map to no close code");
        client.cancel().await;
        server.await?.map_err(|error| error.to_string())?;
        Ok(())
    }

    #[tokio::test]
    async fn connection_failure_and_cancellation_leave_no_task_running(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        drop(listener);

        let mut config = test_config(port);
        config.connect_timeout = Duration::from_millis(500);
        let (client, mut events) = TransportClient::spawn(config)?;
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "failure timeout")?
            .ok_or("event channel closed")?;
        assert!(matches!(event, TransportEvent::Failed { .. }));
        client.cancel().await;

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = accept_async(stream).await?;
            let _ = socket.next().await;
            // Keep connection open until cancellation closes it.
            while let Some(frame) = socket.next().await {
                match frame {
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        let (client, mut events) = TransportClient::spawn(test_config(port))?;
        let opened = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "open timeout")?
            .ok_or("event channel closed")?;
        assert_eq!(opened, TransportEvent::Opened);
        tokio::time::timeout(Duration::from_secs(2), client.cancel())
            .await
            .map_err(|_| "cancel timeout")?;
        server.await?.map_err(|error| error.to_string())?;
        Ok(())
    }

    #[tokio::test]
    async fn saturated_event_queue_close_and_cancel_do_not_deadlock(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for use_graceful_close in [true, false] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            let flooded = std::sync::Arc::new(tokio::sync::Notify::new());
            let flooded_server = std::sync::Arc::clone(&flooded);
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await?;
                let mut socket = accept_async(stream).await?;
                for index in 0..128u32 {
                    let payload = format!(r#"{{"type":"ping","seq":{index}}}"#);
                    if socket.send(Message::Text(payload.into())).await.is_err() {
                        break;
                    }
                    if index == 96 {
                        flooded_server.notify_one();
                    }
                }
                flooded_server.notify_one();
                let _ = tokio::time::timeout(Duration::from_secs(1), async {
                    while let Some(frame) = socket.next().await {
                        if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                            break;
                        }
                    }
                })
                .await;
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            });

            let (client, _events) = TransportClient::spawn(test_config(port))?;
            // 故意不消费 `_events`，让容量 64 的事件通道彻底饱和并阻塞 transport 发送。
            let _ = tokio::time::timeout(Duration::from_secs(2), flooded.notified()).await;
            tokio::time::sleep(Duration::from_millis(50)).await;

            let started = std::time::Instant::now();
            if use_graceful_close {
                tokio::time::timeout(Duration::from_secs(1), client.close())
                    .await
                    .map_err(|_| "saturated queue close deadlocked")?;
            } else {
                tokio::time::timeout(Duration::from_secs(1), client.cancel())
                    .await
                    .map_err(|_| "saturated queue cancel deadlocked")?;
            }
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "close/cancel must return well under 1s, got {:?}",
                started.elapsed()
            );
            server.await?.map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn hanging_tcp_handshake_close_exits_promptly() -> Result<(), Box<dyn std::error::Error>>
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let accepted = std::sync::Arc::new(tokio::sync::Notify::new());
        let accepted_server = std::sync::Arc::clone(&accepted);
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await?;
            accepted_server.notify_one();
            // 接受 TCP 连接后永远不返回 HTTP 101 升级响应。
            tokio::time::sleep(Duration::from_secs(10)).await;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let mut config = test_config(port);
        config.connect_timeout = Duration::from_secs(10);
        let (client, _events) = TransportClient::spawn(config)?;
        tokio::time::timeout(Duration::from_secs(2), accepted.notified())
            .await
            .map_err(|_| "tcp accept timeout")?;

        let started = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(1), client.close())
            .await
            .map_err(|_| "close hung during tcp handshake")?;
        assert!(started.elapsed() < Duration::from_secs(1));
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn oversized_frame_is_rejected_and_default_limit_is_4_mib(
    ) -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 4 * 1024 * 1024);

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = accept_async(stream).await?;
            let oversized = "x".repeat(4096);
            let _ = socket.send(Message::Text(oversized.into())).await;
            let _ = tokio::time::timeout(Duration::from_secs(1), socket.next()).await;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let mut config = test_config(port);
        config.max_message_bytes = 1024;
        let (client, mut events) = TransportClient::spawn(config)?;
        let opened = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "open timeout")?
            .ok_or("event channel closed")?;
        assert_eq!(opened, TransportEvent::Opened);

        let closed = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .map_err(|_| "oversized close timeout")?
            .ok_or("event channel closed")?;
        assert!(matches!(closed, TransportEvent::Closed { code: None, .. }));
        client.cancel().await;
        server.await?.map_err(|error| error.to_string())?;
        Ok(())
    }

    #[tokio::test]
    async fn debug_and_peer_close_reason_never_leak_secret_marker(
    ) -> Result<(), Box<dyn std::error::Error>> {
        const SECRET: &str = "SUPER_SECRET_KEY_12345";
        let events = [
            TransportEvent::Message(format!(r#"{{"apiKey":"{SECRET}"}}"#)),
            TransportEvent::Closed {
                code: Some(1008),
                reason: Some(format!("peer error {SECRET}")),
            },
            TransportEvent::Failed {
                message: format!("failed {SECRET}"),
            },
        ];
        for event in &events {
            assert!(
                !format!("{event:?}").contains(SECRET),
                "TransportEvent Debug must redact sensitive payload"
            );
        }
        let command = TransportCommand::SendText(format!(r#"{{"apiKey":"{SECRET}"}}"#));
        assert!(
            !format!("{command:?}").contains(SECRET),
            "TransportCommand Debug must redact payload"
        );

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = accept_async(stream).await?;
            socket
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Policy,
                    reason: format!("policy violation {SECRET}").into(),
                })))
                .await?;
            let _ = socket.next().await;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let (client, mut rx) = TransportClient::spawn(test_config(port))?;
        let mut closed_event = None;
        for _ in 0..3 {
            let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .map_err(|_| "close recv timeout")?
                .ok_or("event channel closed")?;
            if let TransportEvent::Closed { code, reason } = event {
                closed_event = Some((code, reason));
                break;
            }
        }
        let (code, reason) = closed_event.ok_or("missing closed event")?;
        assert_eq!(code, Some(1008));
        assert_eq!(reason, None);
        client.cancel().await;
        server.await?.map_err(|error| error.to_string())?;
        Ok(())
    }
}
