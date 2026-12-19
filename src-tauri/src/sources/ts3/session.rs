//! 单个已连接 TS3 Bridge 会话的协议状态处理。
//!
//! 会话负责握手、未认证拦截、单会话占用、数据帧 `bridgeSessionId`/`seq` 校验、
//! 快照分片重组、语音会话隔离与重同步请求生成，不直接触碰网络或上层语音存储。

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use tokio::time::Instant;

use crate::security::BridgeSecret;

use super::auth::{auth_error, HandshakeStep, ServerHandshake};
use super::protocol::v2::{BridgeFrame, ReceivedFrame, V2Message, Version};
use super::protocol::{
    AuthErrorCode, DataFrameHeader, DeltaFrame, DeltaPayload, Message, ResyncReason, ResyncReq,
    SnapshotChunk, SnapshotFrame, SnapshotPayload, SnapshotReassembler,
};
use super::v2_session::V2Session;

/// Bridge Server 向上层输出的无敏感凭据事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeEvent {
    Listening {
        port: u16,
    },
    Stopped,
    HandshakeStarted,
    HandshakeFinished,
    /// 插件完成双向鉴权并成功占用唯一会话槽位。
    Authenticated {
        bridge_session_id: String,
        plugin_version: String,
    },
    AuthenticatedV2 {
        bridge_session_id: String,
        plugin_version: String,
    },
    V2Update {
        bridge_session_id: String,
        update: V2Update,
    },
    V2Delta {
        bridge_session_id: String,
        connection_id: u64,
        payload: DeltaPayload,
    },
    Synchronizing {
        bridge_session_id: String,
    },
    /// 完整快照或分片重组完成的快照。
    Snapshot {
        bridge_session_id: String,
        voice_session_id: u64,
        payload: SnapshotPayload,
    },
    /// 与当前语音会话匹配的增量事件。
    Delta {
        bridge_session_id: String,
        voice_session_id: u64,
        payload: DeltaPayload,
    },
    /// 已认证连接结束并释放唯一会话。
    Disconnected {
        bridge_session_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V2Update {
    pub(crate) changes: Vec<(u64, V2Change)>,
    // None means leave the current hint alone. Some(None) clears it.
    pub(crate) focus: Option<Option<u64>>,
    pub(crate) syncing: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum V2Change {
    Ready(u64, SnapshotPayload, super::protocol::v2::MicEvidence),
    Unavailable(bool),
    Removed,
    Mic(super::protocol::v2::MicEvidence),
}

#[derive(Default)]
pub(crate) struct SessionOutcome {
    pub(crate) responses: Vec<Message>,
    pub(crate) scoped_responses: Vec<V2Message>,
    pub(crate) events: Vec<BridgeEvent>,
    pub(crate) close: bool,
}

struct ActiveSessionGuard {
    slot: Arc<AtomicBool>,
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        self.slot.store(false, Ordering::Release);
    }
}

/// 维护单个 TCP 连接的全部协议状态。
pub struct BridgeSession {
    handshake: ServerHandshake,
    version: Option<Version>,
    v2: Option<V2Session>,
    active_slot: Arc<AtomicBool>,
    active_guard: Option<ActiveSessionGuard>,
    bridge_session_id: Option<String>,
    last_accepted_seq: u64,
    voice_session_id: Option<u64>,
    awaiting_snapshot: bool,
    server_resync_requested: bool,
    reassembler: SnapshotReassembler,
    chunk_timeout: Duration,
    chunk_deadline: Option<Instant>,
}

impl BridgeSession {
    pub(crate) fn new(
        token: Arc<BridgeSecret>,
        active_slot: Arc<AtomicBool>,
        chunk_timeout: Duration,
    ) -> Self {
        Self {
            handshake: ServerHandshake::new(token),
            version: None,
            v2: None,
            active_slot,
            active_guard: None,
            bridge_session_id: None,
            last_accepted_seq: 0,
            voice_session_id: None,
            awaiting_snapshot: false,
            server_resync_requested: false,
            reassembler: SnapshotReassembler::new(),
            chunk_timeout,
            chunk_deadline: None,
        }
    }

    pub(crate) fn is_authenticated(&self) -> bool {
        self.bridge_session_id.is_some()
    }

    pub(crate) fn bridge_session_id(&self) -> Option<&str> {
        self.bridge_session_id.as_deref()
    }

    pub(crate) fn chunk_deadline(&self) -> Option<Instant> {
        self.v2
            .as_ref()
            .and_then(V2Session::deadline)
            .or(self.chunk_deadline)
    }

    pub(crate) fn expire_chunks(&mut self) -> SessionOutcome {
        if let Some(v2) = &mut self.v2 {
            return v2.tick(Instant::now());
        }
        let mut outcome = SessionOutcome::default();
        if self
            .chunk_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.discard_chunks();
            self.send_resync(ResyncReason::ServerRequest, &mut outcome);
        }
        outcome
    }

    fn discard_chunks(&mut self) {
        self.reassembler.reset();
        self.chunk_deadline = None;
    }

    pub(crate) fn version(&self) -> Option<Version> {
        self.version
    }

    pub(crate) fn handle_frame(&mut self, frame: ReceivedFrame) -> SessionOutcome {
        if let Some(v2) = &mut self.v2 {
            return v2.receive(frame, Instant::now());
        }
        let mut outcome = SessionOutcome::default();
        match frame {
            ReceivedFrame::Frame(frame) if !self.is_authenticated() => {
                self.version = Some(frame.version());
                self.handle_handshake(frame, &mut outcome);
            }
            ReceivedFrame::Frame(BridgeFrame::V1(message)) => return self.handle_v1(message),
            _ => outcome.close = true,
        }
        outcome
    }

    pub(crate) fn request_full_sync(&mut self) -> SessionOutcome {
        self.v2.as_mut().map_or_else(SessionOutcome::default, |v2| {
            v2.request_full_sync(Instant::now())
        })
    }

    pub(crate) fn start_initial_sync_clock(&mut self) {
        if let Some(v2) = &mut self.v2 {
            v2.start(Instant::now());
        }
    }

    fn handle_v1(&mut self, message: Message) -> SessionOutcome {
        let mut outcome = SessionOutcome::default();

        match message {
            Message::Ping(ping) => {
                outcome
                    .responses
                    .push(Message::Pong(super::protocol::Pong { ts_ms: ping.ts_ms }));
            }
            Message::Pong(_) => {}
            Message::Snapshot(frame) => self.handle_snapshot(frame, &mut outcome),
            Message::SnapshotChunk(chunk) => self.handle_chunk(chunk, &mut outcome),
            Message::Delta(frame) => self.handle_delta(frame, &mut outcome),
            Message::ResyncReq(_) => {}
            _ => {
                outcome.close = true;
            }
        }
        outcome
    }

    fn handle_handshake(&mut self, frame: BridgeFrame, outcome: &mut SessionOutcome) {
        match self.handshake.process_frame(frame) {
            HandshakeStep::Challenge(challenge) => {
                if self.active_slot.load(Ordering::Acquire) {
                    tracing::warn!(code = "busy", "已有活跃的 TS3 Bridge 插件会话，拒绝新连接");
                    outcome.responses.push(Message::AuthErr(auth_error(
                        AuthErrorCode::Busy,
                        "已存在活跃的已认证插件会话",
                    )));
                    outcome.close = true;
                } else {
                    outcome.responses.push(Message::Challenge(challenge));
                }
            }
            HandshakeStep::Authenticated {
                auth_ok,
                plugin_version,
            } => {
                if self
                    .active_slot
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    self.active_guard = Some(ActiveSessionGuard {
                        slot: Arc::clone(&self.active_slot),
                    });
                    let bridge_session_id = auth_ok.bridge_session_id.clone();
                    self.bridge_session_id = Some(bridge_session_id.clone());
                    outcome.responses.push(Message::AuthOk(auth_ok));
                    let event = if self.version == Some(Version::V2) {
                        self.v2 = Some(V2Session::new(bridge_session_id.clone()));
                        BridgeEvent::AuthenticatedV2 {
                            bridge_session_id,
                            plugin_version,
                        }
                    } else {
                        BridgeEvent::Authenticated {
                            bridge_session_id,
                            plugin_version,
                        }
                    };
                    outcome.events.push(event);
                } else {
                    tracing::warn!(code = "busy", "已有活跃的 TS3 Bridge 插件会话，拒绝新连接");
                    outcome.responses.push(Message::AuthErr(auth_error(
                        AuthErrorCode::Busy,
                        "已存在活跃的已认证插件会话",
                    )));
                    outcome.close = true;
                }
            }
            HandshakeStep::Reject(error) => {
                tracing::warn!(code = error.code.as_str(), "TS3 Bridge 插件握手鉴权失败");
                outcome.responses.push(Message::AuthErr(error));
                outcome.close = true;
            }
        }
    }

    fn validate_data_header(
        &mut self,
        header: &DataFrameHeader,
        outcome: &mut SessionOutcome,
    ) -> bool {
        let Some(current_session) = self.bridge_session_id.as_deref() else {
            outcome.close = true;
            return false;
        };
        if header.bridge_session_id != current_session {
            tracing::warn!("TS3 Bridge 数据帧的 bridgeSessionId 与当前会话不匹配，断开连接");
            outcome.close = true;
            return false;
        }
        let Some(expected_seq) = self.last_accepted_seq.checked_add(1) else {
            tracing::warn!("TS3 Bridge 数据帧序号耗尽，断开连接");
            outcome.close = true;
            return false;
        };
        if header.seq != expected_seq {
            self.discard_chunks();
            self.send_resync(ResyncReason::SeqGap, outcome);
            tracing::debug!("TS3 Bridge 数据帧序号断层，已请求插件重发快照");
            return false;
        }
        self.last_accepted_seq = header.seq;
        // 旧语音帧仍占用传输序号，但不能改变当前快照或打断分片重组。
        self.voice_session_id
            .max(self.reassembler.pending_voice_session_id())
            .is_none_or(|current| header.voice_session_id >= current)
    }

    fn send_resync(&mut self, reason: ResyncReason, outcome: &mut SessionOutcome) {
        self.begin_snapshot(outcome);
        if reason == ResyncReason::ServerRequest {
            if self.server_resync_requested {
                return;
            }
            self.server_resync_requested = true;
        }
        if let Some(bridge_session_id) = self.bridge_session_id.clone() {
            outcome.responses.push(Message::ResyncReq(ResyncReq {
                bridge_session_id,
                reason,
            }));
        }
    }

    fn begin_snapshot(&mut self, outcome: &mut SessionOutcome) {
        if !self.awaiting_snapshot {
            self.awaiting_snapshot = true;
            if let Some(bridge_session_id) = &self.bridge_session_id {
                outcome.events.push(BridgeEvent::Synchronizing {
                    bridge_session_id: bridge_session_id.clone(),
                });
            }
        }
    }

    fn handle_snapshot(&mut self, frame: SnapshotFrame, outcome: &mut SessionOutcome) {
        if !self.validate_data_header(&frame.header, outcome) {
            return;
        }
        self.discard_chunks();
        self.publish_snapshot(
            frame.header.bridge_session_id,
            frame.header.voice_session_id,
            frame.payload,
            outcome,
        );
    }

    fn handle_chunk(&mut self, chunk: SnapshotChunk, outcome: &mut SessionOutcome) {
        if !self.validate_data_header(&chunk.header, outcome) {
            return;
        }
        if chunk.chunk_index == 0 && !self.reassembler.is_pending() {
            self.server_resync_requested = false;
            self.chunk_deadline = Some(Instant::now() + self.chunk_timeout);
        }
        match self.reassembler.push(&chunk) {
            Ok(Some(assembled)) => {
                self.chunk_deadline = None;
                self.publish_snapshot(
                    assembled.bridge_session_id,
                    assembled.voice_session_id,
                    assembled.payload,
                    outcome,
                );
            }
            Ok(None) => self.begin_snapshot(outcome),
            Err(error) => {
                self.discard_chunks();
                tracing::warn!(
                    code = error.code(),
                    "拒绝 TS3 Bridge 快照分片并请求插件重同步"
                );
                self.send_resync(ResyncReason::ServerRequest, outcome);
            }
        }
    }

    fn publish_snapshot(
        &mut self,
        bridge_session_id: String,
        voice_session_id: u64,
        payload: SnapshotPayload,
        outcome: &mut SessionOutcome,
    ) {
        self.voice_session_id = Some(voice_session_id);
        self.awaiting_snapshot = false;
        self.server_resync_requested = false;
        outcome.events.push(BridgeEvent::Snapshot {
            bridge_session_id,
            voice_session_id,
            payload,
        });
    }

    fn handle_delta(&mut self, frame: DeltaFrame, outcome: &mut SessionOutcome) {
        if !self.validate_data_header(&frame.header, outcome) {
            return;
        }
        if self.reassembler.is_pending() {
            self.discard_chunks();
            self.send_resync(ResyncReason::ServerRequest, outcome);
            return;
        }
        match self.voice_session_id {
            None => {
                self.send_resync(ResyncReason::ServerRequest, outcome);
            }
            Some(current)
                if current == frame.header.voice_session_id && !self.awaiting_snapshot =>
            {
                let Some(bridge_session_id) = self.bridge_session_id.clone() else {
                    outcome.close = true;
                    return;
                };
                outcome.events.push(BridgeEvent::Delta {
                    bridge_session_id,
                    voice_session_id: frame.header.voice_session_id,
                    payload: frame.payload,
                });
            }
            Some(_) => {}
        }
    }
}
