use std::fmt;

use thiserror::Error;

pub const PROTOCOL_VERSION: u64 = 1;
pub const MAX_FRAME_BYTES: usize = 65_536;
pub const MAX_SNAPSHOT_BYTES: usize = 524_288;
pub const MAX_SNAPSHOT_CHUNKS: u32 = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("协议帧不是合法 UTF-8")]
    InvalidUtf8,
    #[error("协议帧超过 64 KiB 上限")]
    FrameTooLarge,
    #[error("流结束但存在未完成帧")]
    IncompleteFrame,
    #[error("流式解码器已因先前错误失效")]
    DecoderFailed,
    #[error("协议帧不是合法 JSON")]
    MalformedJson,
    #[error("协议帧不是 JSON 对象")]
    NotObject,
    #[error("协议帧缺少必要字段: {0}")]
    MissingField(&'static str),
    #[error("协议帧字段非法: {0}")]
    InvalidField(&'static str),
    #[error("协议版本不兼容")]
    UnsupportedVersion,
    #[error("未知消息类型")]
    UnknownType,
    #[error("Bridge 能力列表不兼容")]
    UnsupportedCapabilities,
    #[error("Bridge 握手消息顺序或证明非法")]
    InvalidHandshake,
    #[error("快照分片元数据不一致")]
    ChunkMetadataMismatch,
    #[error("快照分片乱序或重复")]
    ChunkOutOfOrder,
    #[error("快照分片缺失")]
    MissingChunk,
    #[error("快照分片未收齐")]
    IncompleteSnapshot,
    #[error("重组后的快照负载非法")]
    InvalidSnapshot,
    #[error("快照总大小超过 512 KiB 上限")]
    SnapshotTooLarge,
}

impl ProtocolError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "invalid_utf8",
            Self::FrameTooLarge => "frame_too_large",
            Self::IncompleteFrame => "incomplete_frame",
            Self::DecoderFailed => "decoder_failed",
            Self::MalformedJson => "malformed_json",
            Self::NotObject => "not_object",
            Self::MissingField(_) => "missing_field",
            Self::InvalidField(_) => "invalid_field",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnknownType => "unknown_type",
            Self::UnsupportedCapabilities => "unsupported_capabilities",
            Self::InvalidHandshake => "invalid_handshake",
            Self::ChunkMetadataMismatch => "chunk_metadata_mismatch",
            Self::ChunkOutOfOrder => "chunk_out_of_order",
            Self::MissingChunk => "missing_chunk",
            Self::IncompleteSnapshot => "incomplete_snapshot",
            Self::InvalidSnapshot => "invalid_snapshot",
            Self::SnapshotTooLarge => "snapshot_too_large",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TalkStatus {
    Silent,
    Talking,
    Whispering,
}

impl TalkStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Talking => "talking",
            Self::Whispering => "whispering",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "silent" => Some(Self::Silent),
            "talking" => Some(Self::Talking),
            "whispering" => Some(Self::Whispering),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    Syncing,
    Ready,
    Invalidated,
}

impl SyncState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Syncing => "syncing",
            Self::Ready => "ready",
            Self::Invalidated => "invalidated",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "syncing" => Some(Self::Syncing),
            "ready" => Some(Self::Ready),
            "invalidated" => Some(Self::Invalidated),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthErrorCode {
    UnsupportedVersion,
    BadHello,
    ProofMismatch,
    Unauthenticated,
    Timeout,
    Busy,
}

impl AuthErrorCode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedVersion => "unsupported_version",
            Self::BadHello => "bad_hello",
            Self::ProofMismatch => "proof_mismatch",
            Self::Unauthenticated => "unauthenticated",
            Self::Timeout => "timeout",
            Self::Busy => "busy",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "unsupported_version" => Some(Self::UnsupportedVersion),
            "bad_hello" => Some(Self::BadHello),
            "proof_mismatch" => Some(Self::ProofMismatch),
            "unauthenticated" => Some(Self::Unauthenticated),
            "timeout" => Some(Self::Timeout),
            "busy" => Some(Self::Busy),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResyncReason {
    SeqGap,
    ServerRequest,
}

impl ResyncReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::SeqGap => "seq_gap",
            Self::ServerRequest => "server_request",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "seq_gap" => Some(Self::SeqGap),
            "server_request" => Some(Self::ServerRequest),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeltaKind {
    Talk,
    MemberUpdate,
    MemberJoined,
    MemberLeft,
}

impl DeltaKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Talk => "talk",
            Self::MemberUpdate => "member_update",
            Self::MemberJoined => "member_joined",
            Self::MemberLeft => "member_left",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "talk" => Some(Self::Talk),
            "member_update" => Some(Self::MemberUpdate),
            "member_joined" => Some(Self::MemberJoined),
            "member_left" => Some(Self::MemberLeft),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub plugin_version: String,
    pub ts3_api_version: u32,
    pub client_nonce: String,
    pub ts_ms: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Challenge {
    pub server_nonce: String,
    pub server_proof: String,
}

impl fmt::Debug for Challenge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Challenge")
            .field("server_nonce", &self.server_nonce)
            .field("server_proof", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Auth {
    pub client_proof: String,
}

impl fmt::Debug for Auth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Auth")
            .field("client_proof", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthOk {
    pub bridge_session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthErr {
    pub code: AuthErrorCode,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ping {
    pub ts_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pong {
    pub ts_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataFrameHeader {
    pub bridge_session_id: String,
    pub voice_session_id: u64,
    pub seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotMember {
    pub client_id: u64,
    pub nickname: String,
    pub is_self: bool,
    pub talk_status: TalkStatus,
    pub input_muted: bool,
    pub output_muted: bool,
    pub input_hardware_disabled: bool,
    pub away: bool,
    pub is_recording: bool,
    pub priority_speaker: bool,
    pub talk_started_at_ms: Option<u64>,
    pub last_talk_ended_at_ms: Option<u64>,
    pub avatar_cache_hint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotPayload {
    pub connection_id: u64,
    pub self_client_id: u64,
    pub sync_state: SyncState,
    pub revision: u64,
    pub server_name: Option<String>,
    pub channel_id: u64,
    pub channel_name: Option<String>,
    pub updated_at_ms: u64,
    pub members: Vec<SnapshotMember>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotFrame {
    pub header: DataFrameHeader,
    pub payload: SnapshotPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotChunk {
    pub header: DataFrameHeader,
    pub chunk_index: u32,
    pub total_chunks: u32,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberPatch {
    pub nickname: Option<String>,
    pub talk_status: Option<TalkStatus>,
    pub input_muted: Option<bool>,
    pub output_muted: Option<bool>,
    pub input_hardware_disabled: Option<bool>,
    pub away: Option<bool>,
    pub is_recording: Option<bool>,
    pub priority_speaker: Option<bool>,
    /// Outer `None` means absent; `Some(None)` is an explicit JSON `null`.
    pub talk_started_at_ms: Option<Option<u64>>,
    pub last_talk_ended_at_ms: Option<Option<u64>>,
    pub avatar_cache_hint: Option<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaPayload {
    pub kind: DeltaKind,
    pub client_id: u64,
    pub timestamp_ms: u64,
    pub talk_status: Option<TalkStatus>,
    pub properties: Option<MemberPatch>,
    pub member: Option<SnapshotMember>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaFrame {
    pub header: DataFrameHeader,
    pub payload: DeltaPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResyncReq {
    pub bridge_session_id: String,
    pub reason: ResyncReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Hello(Hello),
    Challenge(Challenge),
    Auth(Auth),
    AuthOk(AuthOk),
    AuthErr(AuthErr),
    Ping(Ping),
    Pong(Pong),
    Snapshot(SnapshotFrame),
    SnapshotChunk(SnapshotChunk),
    Delta(DeltaFrame),
    ResyncReq(ResyncReq),
}
