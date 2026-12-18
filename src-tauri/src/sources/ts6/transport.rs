//! Local-only WebSocket transport for TeamSpeak Remote Apps.
//!
//! Connections are restricted to `ws://127.0.0.1:<port>`. The socket runs in a dedicated task
//! communicating through an event channel and a command channel; closing or cancelling the
//! client shuts down and joins that task so no background task leaks.

use std::{fmt, time::Duration};

use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::{net::TcpStream, sync::mpsc, task::JoinHandle};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{protocol::Message, Error as TungsteniteError},
    MaybeTlsStream, WebSocketStream,
};

pub const DEFAULT_TS6_PORT: u16 = 5899;
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 4_000_000;
const COMMAND_CHANNEL_CAPACITY: usize = 16;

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

#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Debug)]
enum TransportCommand {
    SendText(String),
    Close,
    Cancel,
}

pub struct TransportClient {
    commands: mpsc::Sender<TransportCommand>,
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
        let (event_tx, event_rx) = mpsc::channel(64);
        let join = handle.spawn(run_transport(config, event_tx, command_rx));
        Ok((
            Self {
                commands: command_tx,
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

    /// Close the WebSocket gracefully and wait for the transport task to finish.
    pub async fn close(mut self) {
        let _ = self.commands.send(TransportCommand::Close).await;
        self.join_task().await;
    }

    /// Actively cancel the WebSocket and wait for the transport task to finish.
    pub async fn cancel(mut self) {
        let _ = self.commands.send(TransportCommand::Cancel).await;
        self.join_task().await;
    }

    async fn join_task(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.await;
        }
    }
}

impl Drop for TransportClient {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = self.commands.try_send(TransportCommand::Cancel);
            join.abort();
        }
    }
}

async fn run_transport(
    config: TransportConfig,
    event_tx: mpsc::Sender<TransportEvent>,
    command_rx: mpsc::Receiver<TransportCommand>,
) {
    let uri = match TransportClient::endpoint_uri(config.port) {
        Ok(uri) => uri,
        Err(error) => {
            send_event(
                &event_tx,
                TransportEvent::Failed {
                    message: error.to_string(),
                },
            )
            .await;
            return;
        }
    };

    let connection =
        tokio::time::timeout(config.connect_timeout, connect_async(uri.as_str())).await;
    let (socket, _response) = match connection {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            send_event(
                &event_tx,
                TransportEvent::Failed {
                    message: connect_error_message(&error),
                },
            )
            .await;
            return;
        }
        Err(_) => {
            send_event(
                &event_tx,
                TransportEvent::Failed {
                    message: "连接 TS6 Remote Apps 超时".into(),
                },
            )
            .await;
            return;
        }
    };
    if event_tx.send(TransportEvent::Opened).await.is_err() {
        return;
    }

    run_connected(socket, config.max_message_bytes, event_tx, command_rx).await;
}

async fn run_connected(
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    max_message_bytes: usize,
    event_tx: mpsc::Sender<TransportEvent>,
    mut command_rx: mpsc::Receiver<TransportCommand>,
) {
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            command = command_rx.recv() => {
                match command {
                    Some(TransportCommand::SendText(text)) => {
                        if let Err(error) = sink.send(Message::Text(text.into())).await {
                            send_closed_error(&event_tx, &error).await;
                            break;
                        }
                    }
                    Some(TransportCommand::Close) | Some(TransportCommand::Cancel) => {
                        let _ = sink.send(Message::Close(None)).await;
                        let _ = sink.flush().await;
                        send_event(&event_tx, TransportEvent::Closed {
                            code: Some(1000),
                            reason: Some("客户端主动关闭".into()),
                        }).await;
                        break;
                    }
                    None => {
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > max_message_bytes {
                            send_event(&event_tx, TransportEvent::Closed {
                                code: None,
                                reason: Some("收到的 TS6 消息超过大小上限".into()),
                            }).await;
                            break;
                        }
                        if event_tx.send(TransportEvent::Message(text.to_string())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        send_event(&event_tx, TransportEvent::Closed {
                            code: None,
                            reason: Some("收到非文本帧".into()),
                        }).await;
                        break;
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = close_details(frame);
                        let _ = sink.send(Message::Close(None)).await;
                        send_event(&event_tx, TransportEvent::Closed { code, reason }).await;
                        break;
                    }
                    Some(Err(error)) => {
                        send_closed_error(&event_tx, &error).await;
                        break;
                    }
                    None => {
                        send_event(&event_tx, TransportEvent::Closed {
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

fn close_details(
    frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>,
) -> (Option<u16>, Option<String>) {
    match frame {
        Some(frame) => {
            let reason = frame.reason.to_string();
            (
                Some(u16::from(frame.code)),
                (!reason.is_empty()).then_some(reason),
            )
        }
        None => (None, None),
    }
}

fn connect_error_message(error: &TungsteniteError) -> String {
    match error {
        TungsteniteError::Io(source) => format!("无法连接 TS6 Remote Apps：{source}"),
        _ => "无法连接 TS6 Remote Apps".into(),
    }
}

async fn send_closed_error(event_tx: &mpsc::Sender<TransportEvent>, error: &TungsteniteError) {
    let reason = match error {
        TungsteniteError::Protocol(_) => "连接被对端异常中断".to_owned(),
        TungsteniteError::ConnectionClosed => "连接已关闭".to_owned(),
        TungsteniteError::Io(source) => format!("连接异常中断：{source}"),
        _ => "连接异常中断".to_owned(),
    };
    send_event(
        event_tx,
        TransportEvent::Closed {
            code: None,
            reason: Some(reason),
        },
    )
    .await;
}

async fn send_event(event_tx: &mpsc::Sender<TransportEvent>, event: TransportEvent) {
    let _ = event_tx.send(event).await;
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
}
