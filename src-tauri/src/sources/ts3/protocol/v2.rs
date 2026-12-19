//! Bridge v2 wire types. The original protocol entry points remain v1 for the
//! existing worker and server. New transports opt in through BridgeFrame.
use std::fmt::Write as _;

use serde_json::{Map, Value};

use super::codec::*;
use super::types::*;
use super::SnapshotReassembler;
use crate::sources::ts3::auth::constant_time_eq;

pub const PROTOCOL_VERSION_V2: u64 = 2;
pub const MAX_WIRE_BYTES: usize = MAX_FRAME_BYTES + 1;
pub const CAPABILITIES: [&str; 3] = ["connection_batch", "multi_connection", "scoped_resync"];
const CAPABILITIES_FIELD: &str =
    r#","capabilities":["connection_batch","multi_connection","scoped_resync"]"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V1 = 1,
    V2 = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeFrame {
    V1(Message),
    V2(V2Message),
}

impl BridgeFrame {
    pub fn version(&self) -> Version {
        match self {
            Self::V1(_) => Version::V1,
            Self::V2(_) => Version::V2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum V2Message {
    /// Hello, Challenge, Auth, AuthOk, AuthErr, Ping or Pong.
    /// The mandatory capabilities are implicit in the four handshake variants.
    Control(Message),
    UnsupportedCapabilities(Option<String>),
    SyncBegin {
        header: BatchHeader,
        connection_ids: Vec<u64>,
    },
    SyncEnd(BatchHeader),
    Connection(ConnectionFrame),
    Resync {
        bridge_session_id: String,
        scope: ResyncScope,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchHeader {
    pub bridge_session_id: String,
    pub seq: u64,
    pub batch_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionHeader {
    pub bridge_session_id: String,
    pub connection_id: u64,
    pub voice_session_id: u64,
    pub revision: u64,
    pub seq: u64,
    pub batch_id: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionFrame {
    pub header: ConnectionHeader,
    pub data: ConnectionData,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionData {
    Snapshot(SnapshotPayload),
    SnapshotChunk {
        chunk_index: u32,
        total_chunks: u32,
        data: String,
    },
    Delta(DeltaPayload),
    Removed,
    Invalidated(InvalidationReason),
    Mic(MicEvidence),
    Focus(bool),
}

macro_rules! wire_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl $name {
            fn parse(text: &str, field: &'static str) -> Result<Self, ProtocolError> {
                match text {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(ProtocolError::InvalidField(field)),
                }
            }

            fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }
        }
    };
}

wire_enum!(ConnectionKind {
    Snapshot => "snapshot",
    SnapshotChunk => "snapshot_chunk",
    Delta => "delta",
    Removed => "connection_removed",
    Invalidated => "connection_invalidated",
    Mic => "connection_mic",
    Focus => "connection_focus",
});

wire_enum!(InvalidationReason {
    Syncing => "syncing",
    CaptureFailed => "capture_failed",
    ResourceLimit => "resource_limit",
});
wire_enum!(MicEvidence { High => "high", Medium => "medium", None => "none" });
wire_enum!(ScopedReason {
    ServerRequest => "server_request",
    InvalidSnapshot => "invalid_snapshot",
    ChunkTimeout => "chunk_timeout",
    BaseMismatch => "base_mismatch",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResyncScope {
    All,
    Connection {
        connection_id: u64,
        reason: ScopedReason,
    },
}

fn positive(value: u64, field: &'static str) -> Result<u64, ProtocolError> {
    if value == 0 {
        return Err(ProtocolError::InvalidField(field));
    }
    Ok(value)
}

fn canonical_id(value: &Value, name: &'static str) -> Result<u64, ProtocolError> {
    let text = value.as_str().ok_or(ProtocolError::InvalidField(name))?;
    if text.starts_with('0') {
        return Err(ProtocolError::InvalidField(name));
    }
    positive(decimal_id(text, name)?, name)
}

fn batch_header(object: &Map<String, Value>) -> Result<BatchHeader, ProtocolError> {
    Ok(BatchHeader {
        bridge_session_id: decode_bridge_session_id(object)?,
        seq: positive(u64_field(object, "seq")?, "seq")?,
        batch_id: canonical_id(field(object, "batchId")?, "batchId")?,
    })
}

fn connection_header(
    object: &Map<String, Value>,
    kind: &str,
) -> Result<ConnectionHeader, ProtocolError> {
    let revision = u64_field(object, "revision")?;
    if kind != "connection_removed" {
        positive(revision, "revision")?;
    }
    let batch_id = match field(object, "batchId")? {
        Value::Null => None,
        value => Some(canonical_id(value, "batchId")?),
    };
    if kind == "delta" && batch_id.is_some() {
        return Err(ProtocolError::InvalidField("batchId"));
    }
    Ok(ConnectionHeader {
        bridge_session_id: decode_bridge_session_id(object)?,
        connection_id: canonical_id(field(object, "connectionId")?, "connectionId")?,
        voice_session_id: canonical_id(field(object, "voiceSessionId")?, "voiceSessionId")?,
        revision,
        seq: positive(u64_field(object, "seq")?, "seq")?,
        batch_id,
    })
}

fn validate_snapshot(
    header: &ConnectionHeader,
    payload: &SnapshotPayload,
) -> Result<(), ProtocolError> {
    if payload.connection_id != header.connection_id
        || payload.revision != header.revision
        || payload.sync_state != SyncState::Ready
    {
        return Err(ProtocolError::InvalidSnapshot);
    }
    Ok(())
}

fn decode_v2_snapshot(value: &Value) -> Result<SnapshotPayload, ProtocolError> {
    let payload = decode_snapshot_payload_value(value, true)?;
    let object = value.as_object().ok_or(ProtocolError::InvalidSnapshot)?;
    canonical_id(field(object, "connectionId")?, "connectionId")?;
    Ok(payload)
}

fn decode_connection_data(
    object: &Map<String, Value>,
    kind: &str,
    header: &ConnectionHeader,
) -> Result<ConnectionData, ProtocolError> {
    Ok(match kind {
        "snapshot" => {
            let payload = decode_v2_snapshot(field(object, "payload")?)?;
            validate_snapshot(header, &payload)?;
            ConnectionData::Snapshot(payload)
        }
        "snapshot_chunk" => {
            let (chunk_index, total_chunks, data) = decode_chunk_fields(object)?;
            ConnectionData::SnapshotChunk {
                chunk_index,
                total_chunks,
                data,
            }
        }
        "delta" => ConnectionData::Delta(decode_delta_payload(field(object, "payload")?, true)?),
        "connection_removed" => ConnectionData::Removed,
        "connection_invalidated" => ConnectionData::Invalidated(InvalidationReason::parse(
            string_field(object, "reason")?,
            "reason",
        )?),
        "connection_mic" => ConnectionData::Mic(MicEvidence::parse(
            string_field(object, "evidence")?,
            "evidence",
        )?),
        "connection_focus" => ConnectionData::Focus(bool_field(object, "current")?),
        _ => return Err(ProtocolError::UnknownType),
    })
}

/// A malformed connection body with a valid common header can be handled locally.
/// All other decoding errors are transport errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceivedFrame {
    Frame(BridgeFrame),
    InvalidConnectionData {
        header: ConnectionHeader,
        kind: ConnectionKind,
        chunk_position: Option<(u32, u32)>,
        error: ProtocolError,
    },
}

pub fn decode_received(
    line: &[u8],
    expected: Option<Version>,
) -> Result<ReceivedFrame, ProtocolError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge);
    }
    let line = std::str::from_utf8(line).map_err(|_| ProtocolError::InvalidUtf8)?;
    let object = decode_object(line)?;
    let version = match u64_field(&object, "v")? {
        PROTOCOL_VERSION => Version::V1,
        PROTOCOL_VERSION_V2 => Version::V2,
        _ => return Err(ProtocolError::UnsupportedVersion),
    };
    if expected.is_some_and(|expected| expected != version) {
        return Err(ProtocolError::UnsupportedVersion);
    }
    let kind = string_field(&object, "type")?;
    if version == Version::V1 {
        return decode_message_object(&object, kind)
            .map(|message| ReceivedFrame::Frame(BridgeFrame::V1(message)));
    }
    let object = &object;
    let message = match kind {
        "hello" | "challenge" | "auth" | "auth_ok" => {
            let valid = object
                .get("capabilities")
                .and_then(Value::as_array)
                .is_some_and(|list| {
                    list.len() == CAPABILITIES.len()
                        && list
                            .iter()
                            .zip(CAPABILITIES)
                            .all(|(actual, expected)| actual.as_str() == Some(expected))
                });
            if !valid {
                return Err(ProtocolError::UnsupportedCapabilities);
            }
            V2Message::Control(decode_message_object(object, kind)?)
        }
        "auth_err" if string_field(object, "code")? == "unsupported_capabilities" => {
            let mut common = object.clone();
            common.insert("code".into(), Value::String("unsupported_version".into()));
            let Message::AuthErr(error) = decode_message_object(&common, kind)? else {
                return Err(ProtocolError::UnknownType);
            };
            V2Message::UnsupportedCapabilities(error.message)
        }
        "auth_err" | "ping" | "pong" => V2Message::Control(decode_message_object(object, kind)?),
        "sync_begin" => {
            let header = batch_header(object)?;
            let ids = field(object, "connectionIds")?
                .as_array()
                .ok_or(ProtocolError::InvalidField("connectionIds"))?;
            let connection_ids = ids
                .iter()
                .map(|id| canonical_id(id, "connectionIds"))
                .collect::<Result<Vec<_>, _>>()?;
            if connection_ids.windows(2).any(|ids| ids[0] >= ids[1]) {
                return Err(ProtocolError::InvalidField("connectionIds"));
            }
            V2Message::SyncBegin {
                header,
                connection_ids,
            }
        }
        "sync_end" => V2Message::SyncEnd(batch_header(object)?),
        "resync_req" => {
            let bridge_session_id = decode_bridge_session_id(object)?;
            let reason = ScopedReason::parse(string_field(object, "reason")?, "reason")?;
            let scope = match string_field(object, "scope")? {
                "all"
                    if !object.contains_key("connectionId")
                        && reason == ScopedReason::ServerRequest =>
                {
                    ResyncScope::All
                }
                "connection" => ResyncScope::Connection {
                    connection_id: canonical_id(field(object, "connectionId")?, "connectionId")?,
                    reason,
                },
                _ => return Err(ProtocolError::InvalidField("scope")),
            };
            V2Message::Resync {
                bridge_session_id,
                scope,
            }
        }
        "snapshot"
        | "snapshot_chunk"
        | "delta"
        | "connection_removed"
        | "connection_invalidated"
        | "connection_mic"
        | "connection_focus" => {
            let header = connection_header(object, kind)?;
            match decode_connection_data(object, kind, &header) {
                Ok(data) => V2Message::Connection(ConnectionFrame { header, data }),
                Err(error) => {
                    return Ok(ReceivedFrame::InvalidConnectionData {
                        header,
                        kind: ConnectionKind::parse(kind, "type")?,
                        chunk_position: (kind == "snapshot_chunk")
                            .then(|| decode_chunk_position(object).ok())
                            .flatten(),
                        error,
                    })
                }
            }
        }
        _ => return Err(ProtocolError::UnknownType),
    };
    Ok(ReceivedFrame::Frame(BridgeFrame::V2(message)))
}

pub fn decode(line: &[u8], expected: Option<Version>) -> Result<BridgeFrame, ProtocolError> {
    match decode_received(line, expected)? {
        ReceivedFrame::Frame(frame) => Ok(frame),
        ReceivedFrame::InvalidConnectionData { error, .. } => Err(error),
    }
}

#[derive(Default)]
pub struct BridgeFrameDecoder(FrameDecoder);

impl BridgeFrameDecoder {
    pub fn feed(
        &mut self,
        chunk: &[u8],
        expected: Option<Version>,
    ) -> Result<Vec<ReceivedFrame>, ProtocolError> {
        self.0
            .feed_with(chunk, |line| decode_received(line, expected))
    }

    pub fn finish(&mut self) -> Result<(), ProtocolError> {
        self.0.finish().map(|_| ())
    }

    pub fn pending_bytes(&self) -> usize {
        self.0.pending_bytes()
    }
}

fn prefix(out: &mut String, kind: &str, session: &str) {
    let _ = write!(
        out,
        "{{\"v\":{PROTOCOL_VERSION_V2},\"type\":\"{kind}\",\"bridgeSessionId\":"
    );
    write_json_string(out, session);
}

fn write_batch(out: &mut String, kind: &str, header: &BatchHeader) {
    prefix(out, kind, &header.bridge_session_id);
    let _ = write!(
        out,
        ",\"seq\":{},\"batchId\":\"{}\"",
        header.seq, header.batch_id
    );
}

fn encode_connection(out: &mut String, frame: &ConnectionFrame) {
    let header = &frame.header;
    let kind = match &frame.data {
        ConnectionData::Snapshot(_) => ConnectionKind::Snapshot,
        ConnectionData::SnapshotChunk { .. } => ConnectionKind::SnapshotChunk,
        ConnectionData::Delta(_) => ConnectionKind::Delta,
        ConnectionData::Removed => ConnectionKind::Removed,
        ConnectionData::Invalidated(_) => ConnectionKind::Invalidated,
        ConnectionData::Mic(_) => ConnectionKind::Mic,
        ConnectionData::Focus(_) => ConnectionKind::Focus,
    };
    prefix(out, kind.as_str(), &header.bridge_session_id);
    let _ = write!(
        out, ",\"connectionId\":\"{}\",\"voiceSessionId\":\"{}\",\"revision\":{},\"seq\":{},\"batchId\":",
        header.connection_id, header.voice_session_id, header.revision, header.seq
    );
    if let Some(id) = header.batch_id {
        let _ = write!(out, "\"{id}\"");
    } else {
        out.push_str("null");
    }
    match &frame.data {
        ConnectionData::Snapshot(payload) => {
            out.push_str(",\"payload\":");
            out.push_str(&encode_snapshot_payload_version(payload, true));
        }
        ConnectionData::SnapshotChunk {
            chunk_index,
            total_chunks,
            data,
        } => {
            let _ = write!(
                out,
                ",\"chunkIndex\":{chunk_index},\"totalChunks\":{total_chunks},\"data\":"
            );
            write_json_string(out, data);
        }
        ConnectionData::Delta(payload) => {
            out.push_str(",\"payload\":");
            out.push_str(&encode_delta_payload(payload, true));
        }
        ConnectionData::Removed => {}
        ConnectionData::Invalidated(reason) => {
            let _ = write!(out, ",\"reason\":\"{}\"", reason.as_str());
        }
        ConnectionData::Mic(evidence) => {
            let _ = write!(out, ",\"evidence\":\"{}\"", evidence.as_str());
        }
        ConnectionData::Focus(current) => {
            let _ = write!(out, ",\"current\":{current}");
        }
    }
}

fn encode_v2(message: &V2Message) -> Result<String, ProtocolError> {
    let mut out = String::new();
    match message {
        V2Message::Control(message) => match message {
            Message::Hello(_) | Message::Challenge(_) | Message::Auth(_) | Message::AuthOk(_) => {
                out = encode_message_version(message, PROTOCOL_VERSION_V2);
                out.pop();
                out.push_str(CAPABILITIES_FIELD);
            }
            Message::AuthErr(_) | Message::Ping(_) | Message::Pong(_) => {
                return Ok(encode_message_version(message, PROTOCOL_VERSION_V2));
            }
            _ => return Err(ProtocolError::UnknownType),
        },
        V2Message::UnsupportedCapabilities(message) => {
            out.push_str(r#"{"v":2,"type":"auth_err","code":"unsupported_capabilities""#);
            if let Some(message) = message {
                out.push_str(",\"message\":");
                write_json_string(&mut out, message);
            }
        }
        V2Message::SyncBegin {
            header,
            connection_ids,
        } => {
            write_batch(&mut out, "sync_begin", header);
            out.push_str(",\"connectionIds\":[");
            for (index, id) in connection_ids.iter().enumerate() {
                if index != 0 {
                    out.push(',');
                }
                let _ = write!(out, "\"{id}\"");
            }
            out.push(']');
        }
        V2Message::SyncEnd(header) => write_batch(&mut out, "sync_end", header),
        V2Message::Connection(frame) => encode_connection(&mut out, frame),
        V2Message::Resync {
            bridge_session_id,
            scope,
        } => {
            prefix(&mut out, "resync_req", bridge_session_id);
            match scope {
                ResyncScope::All => out.push_str(r#","scope":"all","reason":"server_request""#),
                ResyncScope::Connection {
                    connection_id,
                    reason,
                } => {
                    let _ = write!(out, ",\"scope\":\"connection\",\"connectionId\":\"{connection_id}\",\"reason\":\"{}\"", reason.as_str());
                }
            }
        }
    }
    out.push('}');
    Ok(out)
}

/// Canonical JSON, with the separate LF terminator excluded from the byte budget.
pub fn encode(frame: &BridgeFrame) -> Result<String, ProtocolError> {
    let line = match frame {
        BridgeFrame::V1(message) => encode_message(message),
        BridgeFrame::V2(message) => encode_v2(message)?,
    };
    decode(line.as_bytes(), Some(frame.version()))?;
    Ok(line)
}

pub fn encode_line(frame: &BridgeFrame) -> Result<String, ProtocolError> {
    let mut line = encode(frame)?;
    line.push('\n');
    Ok(line)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Negotiated {
    pub protocol_version: Version,
    pub plugin_version: String,
    pub bridge_session_id: String,
}

enum HandshakeStep {
    Hello,
    Challenge(Hello),
    Auth(Hello, String),
    AuthOk(Hello),
    Established,
    Failed,
}

/// Observe each sent or received handshake frame in wire order. The token is
/// borrowed for proof checks and never retained. Any error is terminal.
pub struct Negotiation {
    version: Option<Version>,
    step: HandshakeStep,
}

impl Negotiation {
    pub fn server() -> Self {
        Self {
            version: None,
            step: HandshakeStep::Hello,
        }
    }

    pub fn v2_plugin() -> Self {
        Self {
            version: Some(Version::V2),
            step: HandshakeStep::Hello,
        }
    }

    pub fn version(&self) -> Option<Version> {
        self.version
    }

    /// Decode and observe a wire frame. A decode failure also closes negotiation.
    pub fn observe_line(
        &mut self,
        line: &[u8],
        token: &[u8; 32],
    ) -> Result<Option<Negotiated>, ProtocolError> {
        match decode(line, self.version) {
            Ok(frame) => self.observe(&frame, token),
            Err(error) => {
                self.step = HandshakeStep::Failed;
                Err(error)
            }
        }
    }

    /// Observe a successfully decoded or encoded handshake frame.
    pub fn observe(
        &mut self,
        frame: &BridgeFrame,
        token: &[u8; 32],
    ) -> Result<Option<Negotiated>, ProtocolError> {
        let step = std::mem::replace(&mut self.step, HandshakeStep::Failed);
        let version = frame.version();
        if self.version.is_some_and(|expected| expected != version) {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let control = match frame {
            BridgeFrame::V1(message) | BridgeFrame::V2(V2Message::Control(message)) => message,
            _ => return Err(ProtocolError::InvalidHandshake),
        };
        let (next, negotiated) = match (step, control) {
            (HandshakeStep::Hello, Message::Hello(hello)) => {
                (HandshakeStep::Challenge(hello.clone()), None)
            }
            (HandshakeStep::Challenge(hello), Message::Challenge(challenge)) => {
                let expected =
                    super::server_proof(token, &hello.client_nonce, &challenge.server_nonce);
                if !constant_time_eq(expected.as_bytes(), challenge.server_proof.as_bytes()) {
                    return Err(ProtocolError::InvalidHandshake);
                }
                (
                    HandshakeStep::Auth(hello, challenge.server_nonce.clone()),
                    None,
                )
            }
            (HandshakeStep::Auth(hello, server_nonce), Message::Auth(auth)) => {
                let expected = super::client_proof(token, &hello.client_nonce, &server_nonce);
                if !constant_time_eq(expected.as_bytes(), auth.client_proof.as_bytes()) {
                    return Err(ProtocolError::InvalidHandshake);
                }
                (HandshakeStep::AuthOk(hello), None)
            }
            (HandshakeStep::AuthOk(hello), Message::AuthOk(ok)) => (
                HandshakeStep::Established,
                Some(Negotiated {
                    protocol_version: version,
                    plugin_version: hello.plugin_version,
                    bridge_session_id: ok.bridge_session_id.clone(),
                }),
            ),
            _ => return Err(ProtocolError::InvalidHandshake),
        };
        self.version = Some(version);
        self.step = next;
        Ok(negotiated)
    }
}

/// There is at most one in-flight snapshot per TCP. The caller checks global
/// seq and connection lifecycle (including tombstones) before passing a chunk.
#[derive(Default)]
pub struct ChunkAssembler {
    header: Option<ConnectionHeader>,
    inner: SnapshotReassembler,
}

impl ChunkAssembler {
    pub fn discard_connection(&mut self, bridge_session_id: &str, connection_id: u64) {
        if self.header.as_ref().is_some_and(|header| {
            header.connection_id == connection_id && header.bridge_session_id == bridge_session_id
        }) {
            self.header = None;
            self.inner.reset();
        }
    }

    pub fn finish(&mut self) -> Result<(), ProtocolError> {
        self.header = None;
        self.inner.finish()
    }

    pub fn push(
        &mut self,
        frame: &ConnectionFrame,
    ) -> Result<Option<SnapshotPayload>, ProtocolError> {
        let ConnectionData::SnapshotChunk {
            chunk_index,
            total_chunks,
            data,
        } = &frame.data
        else {
            return Err(ProtocolError::UnknownType);
        };
        let result = self.push_chunk(&frame.header, *chunk_index, *total_chunks, data);
        if !matches!(result, Ok(None)) {
            self.header = None;
            self.inner.reset();
        }
        result
    }

    fn push_chunk(
        &mut self,
        header: &ConnectionHeader,
        chunk_index: u32,
        total_chunks: u32,
        data: &str,
    ) -> Result<Option<SnapshotPayload>, ProtocolError> {
        if total_chunks == 0 || total_chunks > MAX_SNAPSHOT_CHUNKS || chunk_index >= total_chunks {
            return Err(ProtocolError::InvalidField("totalChunks"));
        }
        if data.len() > MAX_SNAPSHOT_BYTES {
            return Err(ProtocolError::SnapshotTooLarge);
        }
        if let Some(first) = &self.header {
            if first.connection_id != header.connection_id
                || first.revision != header.revision
                || first.batch_id != header.batch_id
            {
                return Err(ProtocolError::ChunkMetadataMismatch);
            }
        } else {
            self.header = Some(header.clone());
        }
        let snapshot = self.inner.push_with(
            &SnapshotChunk {
                header: DataFrameHeader {
                    bridge_session_id: header.bridge_session_id.clone(),
                    voice_session_id: header.voice_session_id,
                    seq: header.seq,
                },
                chunk_index,
                total_chunks,
                data: data.to_owned(),
            },
            |text| decode_v2_snapshot(&decode_snapshot_json(text)?),
        )?;
        if let Some(snapshot) = snapshot {
            validate_snapshot(header, &snapshot.payload)?;
            Ok(Some(snapshot.payload))
        } else {
            Ok(None)
        }
    }
}
