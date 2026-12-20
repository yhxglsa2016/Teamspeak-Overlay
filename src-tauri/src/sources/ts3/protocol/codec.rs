use std::fmt::{self, Write as _};

use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::{Map, Value};

use super::types::*;

/// Value 的默认反序列化会覆盖重复键。Bridge 要求在所有嵌套层级拒绝它们。
struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueJsonVisitor)
    }
}

struct UniqueJsonVisitor;

impl<'de> Visitor<'de> for UniqueJsonVisitor {
    type Value = UniqueJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("没有重复对象键的 JSON 值")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Bool(value)))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::from(value)))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::from(value)))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::from(value)))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::from(value)))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::String(value)))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Null))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::new();
        while let Some(UniqueJson(value)) = entries.next_element()? {
            values.push(value);
        }
        Ok(UniqueJson(Value::Array(values)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
        let mut values = Map::new();
        while let Some((key, UniqueJson(value))) = entries.next_entry()? {
            if values.insert(key, value).is_some() {
                return Err(de::Error::custom("JSON 对象包含重复键"));
            }
        }
        Ok(UniqueJson(Value::Object(values)))
    }
}

pub(super) fn write_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn write_header(out: &mut String, kind: &str, header: &DataFrameHeader) {
    let _ = write!(
        out,
        "{{\"v\":{PROTOCOL_VERSION},\"type\":\"{kind}\",\"bridgeSessionId\":"
    );
    write_json_string(out, &header.bridge_session_id);
    let _ = write!(
        out,
        ",\"voiceSessionId\":\"{}\",\"seq\":{}",
        header.voice_session_id, header.seq
    );
}

fn write_snapshot_member(out: &mut String, member: &SnapshotMember, with_avatar: bool) {
    out.push_str("{\"clientId\":\"");
    let _ = write!(out, "{}", member.client_id);
    out.push_str("\",\"nickname\":");
    write_json_string(out, &member.nickname);
    let _ = write!(
        out,
        ",\"isSelf\":{},\"talkStatus\":\"{}\",\"inputMuted\":{},\"outputMuted\":{},\"inputHardwareDisabled\":{},\"away\":{},\"isRecording\":{},\"prioritySpeaker\":{}",
        member.is_self,
        member.talk_status.as_str(),
        member.input_muted,
        member.output_muted,
        member.input_hardware_disabled,
        member.away,
        member.is_recording,
        member.priority_speaker
    );
    out.push_str(",\"talkStartedAtMs\":");
    write_nullable_u64(out, member.talk_started_at_ms);
    out.push_str(",\"lastTalkEndedAtMs\":");
    write_nullable_u64(out, member.last_talk_ended_at_ms);
    if with_avatar {
        write_optional_string(out, "avatarCacheHint", &member.avatar_cache_hint);
    }
    out.push('}');
}

fn write_nullable_u64(out: &mut String, value: Option<u64>) {
    match value {
        Some(value) => {
            let _ = write!(out, "{value}");
        }
        None => out.push_str("null"),
    }
}

fn write_optional_string(out: &mut String, key: &str, value: &Option<String>) {
    if let Some(value) = value {
        let _ = write!(out, ",\"{key}\":");
        write_json_string(out, value);
    }
}

fn write_member_patch(out: &mut String, patch: &MemberPatch, with_avatar: bool) {
    out.push('{');
    let mut needs_comma = false;
    let mut field = |out: &mut String, name: &str| {
        if needs_comma {
            out.push(',');
        }
        needs_comma = true;
        let _ = write!(out, "\"{name}\":");
    };
    if let Some(value) = &patch.nickname {
        field(out, "nickname");
        write_json_string(out, value);
    }
    if let Some(value) = patch.talk_status {
        field(out, "talkStatus");
        let _ = write!(out, "\"{}\"", value.as_str());
    }
    if let Some(value) = patch.input_muted {
        field(out, "inputMuted");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.output_muted {
        field(out, "outputMuted");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.input_hardware_disabled {
        field(out, "inputHardwareDisabled");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.away {
        field(out, "away");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.is_recording {
        field(out, "isRecording");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.priority_speaker {
        field(out, "prioritySpeaker");
        let _ = write!(out, "{value}");
    }
    if let Some(value) = patch.talk_started_at_ms {
        field(out, "talkStartedAtMs");
        write_nullable_u64(out, value);
    }
    if let Some(value) = patch.last_talk_ended_at_ms {
        field(out, "lastTalkEndedAtMs");
        write_nullable_u64(out, value);
    }
    if with_avatar {
        if let Some(hint) = &patch.avatar_cache_hint {
            field(out, "avatarCacheHint");
            if let Some(hint) = hint {
                write_json_string(out, hint);
            } else {
                out.push_str("null");
            }
        }
    }
    out.push('}');
}

pub fn encode_snapshot_payload(payload: &SnapshotPayload) -> String {
    encode_snapshot_payload_version(payload, false)
}

pub(super) fn encode_snapshot_payload_version(
    payload: &SnapshotPayload,
    with_avatar: bool,
) -> String {
    let mut out = String::new();
    out.push_str("{\"connectionId\":\"");
    let _ = write!(out, "{}", payload.connection_id);
    out.push_str("\",\"selfClientId\":\"");
    let _ = write!(out, "{}", payload.self_client_id);
    let _ = write!(
        out,
        "\",\"syncState\":\"{}\",\"revision\":{},\"serverName\":",
        payload.sync_state.as_str(),
        payload.revision
    );
    match &payload.server_name {
        Some(name) => write_json_string(&mut out, name),
        None => out.push_str("null"),
    }
    out.push_str(",\"channelId\":\"");
    let _ = write!(out, "{}", payload.channel_id);
    out.push_str("\",\"channelName\":");
    match &payload.channel_name {
        Some(name) => write_json_string(&mut out, name),
        None => out.push_str("null"),
    }
    let _ = write!(
        out,
        ",\"updatedAtMs\":{},\"members\":[",
        payload.updated_at_ms
    );
    for (index, member) in payload.members.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_snapshot_member(&mut out, member, with_avatar);
    }
    out.push_str("]}");
    out
}

pub(super) fn encode_delta_payload(payload: &DeltaPayload, with_avatar: bool) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"kind\":\"{}\",\"clientId\":\"{}\",\"timestampMs\":{}",
        payload.kind.as_str(),
        payload.client_id,
        payload.timestamp_ms
    );
    if let Some(talk_status) = payload.talk_status {
        let _ = write!(out, ",\"talkStatus\":\"{}\"", talk_status.as_str());
    }
    if let Some(properties) = &payload.properties {
        out.push_str(",\"properties\":");
        write_member_patch(&mut out, properties, with_avatar);
    }
    if let Some(member) = &payload.member {
        out.push_str(",\"member\":");
        write_snapshot_member(&mut out, member, with_avatar);
    }
    write_optional_string(&mut out, "reason", &payload.reason);
    out.push('}');
    out
}

pub fn encode_message(message: &Message) -> String {
    encode_message_version(message, PROTOCOL_VERSION)
}

pub(super) fn encode_message_version(message: &Message, version: u64) -> String {
    let mut out = String::new();
    match message {
        Message::Hello(hello) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"hello\",\"pluginVersion\":"
            );
            write_json_string(&mut out, &hello.plugin_version);
            let _ = write!(
                out,
                ",\"ts3ApiVersion\":{},\"clientNonce\":",
                hello.ts3_api_version
            );
            write_json_string(&mut out, &hello.client_nonce);
            let _ = write!(out, ",\"tsMs\":{}}}", hello.ts_ms);
        }
        Message::Challenge(challenge) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"challenge\",\"serverNonce\":"
            );
            write_json_string(&mut out, &challenge.server_nonce);
            out.push_str(",\"serverProof\":");
            write_json_string(&mut out, &challenge.server_proof);
            out.push('}');
        }
        Message::Auth(auth) => {
            let _ = write!(out, "{{\"v\":{version},\"type\":\"auth\",\"clientProof\":");
            write_json_string(&mut out, &auth.client_proof);
            out.push('}');
        }
        Message::AuthOk(auth_ok) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"auth_ok\",\"bridgeSessionId\":"
            );
            write_json_string(&mut out, &auth_ok.bridge_session_id);
            out.push('}');
        }
        Message::AuthErr(auth_err) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"auth_err\",\"code\":\"{}\"",
                auth_err.code.as_str()
            );
            if let Some(message) = &auth_err.message {
                out.push_str(",\"message\":");
                write_json_string(&mut out, message);
            }
            out.push('}');
        }
        Message::Ping(ping) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"ping\",\"tsMs\":{}}}",
                ping.ts_ms
            );
        }
        Message::Pong(pong) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"pong\",\"tsMs\":{}}}",
                pong.ts_ms
            );
        }
        Message::Snapshot(snapshot) => {
            write_header(&mut out, "snapshot", &snapshot.header);
            out.push_str(",\"payload\":");
            out.push_str(&encode_snapshot_payload(&snapshot.payload));
            out.push('}');
        }
        Message::SnapshotChunk(chunk) => {
            write_header(&mut out, "snapshot_chunk", &chunk.header);
            let _ = write!(
                out,
                ",\"chunkIndex\":{},\"totalChunks\":{},\"data\":",
                chunk.chunk_index, chunk.total_chunks
            );
            write_json_string(&mut out, &chunk.data);
            out.push('}');
        }
        Message::Delta(delta) => {
            write_header(&mut out, "delta", &delta.header);
            out.push_str(",\"payload\":");
            out.push_str(&encode_delta_payload(&delta.payload, false));
            out.push('}');
        }
        Message::ResyncReq(resync) => {
            let _ = write!(
                out,
                "{{\"v\":{version},\"type\":\"resync_req\",\"bridgeSessionId\":"
            );
            write_json_string(&mut out, &resync.bridge_session_id);
            let _ = write!(out, ",\"reason\":\"{}\"}}", resync.reason.as_str());
        }
    }
    out
}

pub(super) fn field<'a>(
    object: &'a Map<String, Value>,
    name: &'static str,
) -> Result<&'a Value, ProtocolError> {
    object.get(name).ok_or(ProtocolError::MissingField(name))
}

pub(super) fn string_field<'a>(
    object: &'a Map<String, Value>,
    name: &'static str,
) -> Result<&'a str, ProtocolError> {
    field(object, name)?
        .as_str()
        .ok_or(ProtocolError::InvalidField(name))
}

pub(super) fn u64_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<u64, ProtocolError> {
    field(object, name)?
        .as_u64()
        .ok_or(ProtocolError::InvalidField(name))
}

pub(super) fn u32_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<u32, ProtocolError> {
    let value = field(object, name)?
        .as_u64()
        .ok_or(ProtocolError::InvalidField(name))?;
    u32::try_from(value).map_err(|_| ProtocolError::InvalidField(name))
}

pub(super) fn bool_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<bool, ProtocolError> {
    field(object, name)?
        .as_bool()
        .ok_or(ProtocolError::InvalidField(name))
}

fn nullable_u64_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<Option<u64>, ProtocolError> {
    let value = field(object, name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value
            .as_u64()
            .map(Some)
            .ok_or(ProtocolError::InvalidField(name))
    }
}

fn optional_object<'a>(
    object: &'a Map<String, Value>,
    name: &'static str,
) -> Result<Option<&'a Map<String, Value>>, ProtocolError> {
    match object.get(name) {
        None => Ok(None),
        Some(value) => value
            .as_object()
            .map(Some)
            .ok_or(ProtocolError::InvalidField(name)),
    }
}

fn nullable_string_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<Option<String>, ProtocolError> {
    let value = field(object, name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or(ProtocolError::InvalidField(name))
    }
}

fn optional_string(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<Option<String>, ProtocolError> {
    match object.get(name) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or(ProtocolError::InvalidField(name)),
    }
}

pub(super) fn decimal_id(value: &str, name: &'static str) -> Result<u64, ProtocolError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ProtocolError::InvalidField(name));
    }
    value
        .parse::<u64>()
        .map_err(|_| ProtocolError::InvalidField(name))
}

fn validate_lower_hex(
    value: &str,
    expected_len: usize,
    name: &'static str,
) -> Result<(), ProtocolError> {
    if value.len() != expected_len
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ProtocolError::InvalidField(name));
    }
    Ok(())
}

fn validate_bridge_session_id(value: &str) -> Result<(), ProtocolError> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(ProtocolError::InvalidField("bridgeSessionId"));
    }
    Ok(())
}

fn validate_plugin_version(value: &str) -> Result<(), ProtocolError> {
    if value.is_empty() || value.len() > 64 || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(ProtocolError::InvalidField("pluginVersion"));
    }
    Ok(())
}

fn validate_text_length(value: &str, name: &'static str) -> Result<(), ProtocolError> {
    if value.chars().count() > 128 {
        return Err(ProtocolError::InvalidField(name));
    }
    Ok(())
}

fn decode_header(object: &Map<String, Value>) -> Result<DataFrameHeader, ProtocolError> {
    let bridge_session_id = string_field(object, "bridgeSessionId")?.to_owned();
    validate_bridge_session_id(&bridge_session_id)?;
    let voice_session_id = decimal_id(string_field(object, "voiceSessionId")?, "voiceSessionId")?;
    let seq = u64_field(object, "seq")?;
    if seq == 0 {
        return Err(ProtocolError::InvalidField("seq"));
    }
    Ok(DataFrameHeader {
        bridge_session_id,
        voice_session_id,
        seq,
    })
}

fn decode_snapshot_member(
    value: &Value,
    with_avatar: bool,
) -> Result<SnapshotMember, ProtocolError> {
    let object = value
        .as_object()
        .ok_or(ProtocolError::InvalidField("member"))?;
    let talk_status_raw = string_field(object, "talkStatus")?;
    let talk_status =
        TalkStatus::parse(talk_status_raw).ok_or(ProtocolError::InvalidField("talkStatus"))?;
    Ok(SnapshotMember {
        client_id: decimal_id(string_field(object, "clientId")?, "clientId")?,
        nickname: string_field(object, "nickname")?.to_owned(),
        is_self: bool_field(object, "isSelf")?,
        talk_status,
        input_muted: bool_field(object, "inputMuted")?,
        output_muted: bool_field(object, "outputMuted")?,
        input_hardware_disabled: bool_field(object, "inputHardwareDisabled")?,
        away: bool_field(object, "away")?,
        is_recording: bool_field(object, "isRecording")?,
        priority_speaker: bool_field(object, "prioritySpeaker")?,
        talk_started_at_ms: nullable_u64_field(object, "talkStartedAtMs")?,
        last_talk_ended_at_ms: nullable_u64_field(object, "lastTalkEndedAtMs")?,
        avatar_cache_hint: object
            .get("avatarCacheHint")
            .filter(|_| with_avatar)
            .and_then(avatar_hint),
    })
}

pub(super) fn decode_snapshot_payload_value(
    value: &Value,
    with_avatar: bool,
) -> Result<SnapshotPayload, ProtocolError> {
    let object = value
        .as_object()
        .ok_or(ProtocolError::InvalidField("payload"))?;
    let sync_state_raw = string_field(object, "syncState")?;
    let sync_state =
        SyncState::parse(sync_state_raw).ok_or(ProtocolError::InvalidField("syncState"))?;
    let members_value = field(object, "members")?;
    let members_array = members_value
        .as_array()
        .ok_or(ProtocolError::InvalidField("members"))?;
    let mut members = Vec::with_capacity(members_array.len());
    for member in members_array {
        members.push(decode_snapshot_member(member, with_avatar)?);
    }
    Ok(SnapshotPayload {
        connection_id: decimal_id(string_field(object, "connectionId")?, "connectionId")?,
        self_client_id: decimal_id(string_field(object, "selfClientId")?, "selfClientId")?,
        sync_state,
        revision: u64_field(object, "revision")?,
        server_name: nullable_string_field(object, "serverName")?,
        channel_id: decimal_id(string_field(object, "channelId")?, "channelId")?,
        channel_name: nullable_string_field(object, "channelName")?,
        updated_at_ms: u64_field(object, "updatedAtMs")?,
        members,
    })
}

pub(crate) fn parse_snapshot_payload(text: &str) -> Result<SnapshotPayload, ProtocolError> {
    decode_snapshot_payload_value(&decode_snapshot_json(text)?, false)
        .map_err(|_| ProtocolError::InvalidSnapshot)
}

pub(super) fn decode_snapshot_json(text: &str) -> Result<Value, ProtocolError> {
    let UniqueJson(value) =
        serde_json::from_str(text).map_err(|_| ProtocolError::InvalidSnapshot)?;
    Ok(value)
}

fn avatar_hint(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|path| matches!(path.len(), 56 | 96))
        .map(str::to_owned)
}

fn decode_member_patch(
    object: &Map<String, Value>,
    with_avatar: bool,
) -> Result<MemberPatch, ProtocolError> {
    let mut patch = MemberPatch::default();
    if let Some(value) = object.get("nickname") {
        patch.nickname = Some(
            value
                .as_str()
                .ok_or(ProtocolError::InvalidField("nickname"))?
                .to_owned(),
        );
    }
    if let Some(value) = object.get("talkStatus") {
        let raw = value
            .as_str()
            .ok_or(ProtocolError::InvalidField("talkStatus"))?;
        patch.talk_status =
            Some(TalkStatus::parse(raw).ok_or(ProtocolError::InvalidField("talkStatus"))?);
    }
    let read_bool = |name: &'static str, slot: &mut Option<bool>| {
        if let Some(value) = object.get(name) {
            *slot = Some(value.as_bool().ok_or(ProtocolError::InvalidField(name))?);
        }
        Ok::<(), ProtocolError>(())
    };
    read_bool("inputMuted", &mut patch.input_muted)?;
    read_bool("outputMuted", &mut patch.output_muted)?;
    read_bool("inputHardwareDisabled", &mut patch.input_hardware_disabled)?;
    read_bool("away", &mut patch.away)?;
    read_bool("isRecording", &mut patch.is_recording)?;
    read_bool("prioritySpeaker", &mut patch.priority_speaker)?;

    let read_timestamp = |name: &'static str, slot: &mut Option<Option<u64>>| {
        if let Some(value) = object.get(name) {
            if value.is_null() {
                *slot = Some(None);
            } else {
                *slot = Some(Some(
                    value.as_u64().ok_or(ProtocolError::InvalidField(name))?,
                ));
            }
        }
        Ok::<(), ProtocolError>(())
    };
    read_timestamp("talkStartedAtMs", &mut patch.talk_started_at_ms)?;
    read_timestamp("lastTalkEndedAtMs", &mut patch.last_talk_ended_at_ms)?;
    patch.avatar_cache_hint = object
        .get("avatarCacheHint")
        .filter(|_| with_avatar)
        .map(avatar_hint);
    Ok(patch)
}

pub(super) fn decode_delta_payload(
    value: &Value,
    with_avatar: bool,
) -> Result<DeltaPayload, ProtocolError> {
    let object = value
        .as_object()
        .ok_or(ProtocolError::InvalidField("payload"))?;
    let kind_raw = string_field(object, "kind")?;
    let kind = DeltaKind::parse(kind_raw).ok_or(ProtocolError::InvalidField("kind"))?;
    let client_id = decimal_id(string_field(object, "clientId")?, "clientId")?;
    let timestamp_ms = u64_field(object, "timestampMs")?;

    let talk_status = match object.get("talkStatus") {
        None => None,
        Some(value) => {
            let raw = value
                .as_str()
                .ok_or(ProtocolError::InvalidField("talkStatus"))?;
            Some(TalkStatus::parse(raw).ok_or(ProtocolError::InvalidField("talkStatus"))?)
        }
    };
    let properties = match optional_object(object, "properties")? {
        None => None,
        Some(patch) => Some(decode_member_patch(patch, with_avatar)?),
    };
    let member = match object.get("member") {
        None => None,
        Some(value) => Some(decode_snapshot_member(value, with_avatar)?),
    };
    let reason = optional_string(object, "reason")?;
    if let Some(reason) = &reason {
        validate_text_length(reason, "reason")?;
    }

    match kind {
        DeltaKind::Talk if talk_status.is_none() => {
            return Err(ProtocolError::MissingField("talkStatus"));
        }
        DeltaKind::MemberUpdate if properties.is_none() => {
            return Err(ProtocolError::MissingField("properties"));
        }
        DeltaKind::MemberJoined if member.is_none() => {
            return Err(ProtocolError::MissingField("member"));
        }
        _ => {}
    }

    Ok(DeltaPayload {
        kind,
        client_id,
        timestamp_ms,
        talk_status,
        properties,
        member,
        reason,
    })
}

pub(super) fn decode_bridge_session_id(
    object: &Map<String, Value>,
) -> Result<String, ProtocolError> {
    let bridge_session_id = string_field(object, "bridgeSessionId")?.to_owned();
    validate_bridge_session_id(&bridge_session_id)?;
    Ok(bridge_session_id)
}

pub fn decode_frame_str(line: &str) -> Result<Message, ProtocolError> {
    let object = decode_object(line)?;
    let version = u64_field(&object, "v")?;
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion);
    }
    let kind = string_field(&object, "type")?;
    decode_message_object(&object, kind)
}

pub(super) fn decode_object(line: &str) -> Result<Map<String, Value>, ProtocolError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge);
    }
    let UniqueJson(value) = serde_json::from_str(line).map_err(|_| ProtocolError::MalformedJson)?;
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(ProtocolError::NotObject),
    }
}

pub(super) fn decode_message_object(
    object: &Map<String, Value>,
    kind: &str,
) -> Result<Message, ProtocolError> {
    match kind {
        "hello" => {
            let plugin_version = string_field(object, "pluginVersion")?.to_owned();
            validate_plugin_version(&plugin_version)?;
            let ts3_api_version = u32_field(object, "ts3ApiVersion")?;
            let client_nonce = string_field(object, "clientNonce")?.to_owned();
            validate_lower_hex(&client_nonce, 32, "clientNonce")?;
            let ts_ms = u64_field(object, "tsMs")?;
            Ok(Message::Hello(Hello {
                plugin_version,
                ts3_api_version,
                client_nonce,
                ts_ms,
            }))
        }
        "challenge" => {
            let server_nonce = string_field(object, "serverNonce")?.to_owned();
            validate_lower_hex(&server_nonce, 32, "serverNonce")?;
            let server_proof = string_field(object, "serverProof")?.to_owned();
            validate_lower_hex(&server_proof, 64, "serverProof")?;
            Ok(Message::Challenge(Challenge {
                server_nonce,
                server_proof,
            }))
        }
        "auth" => {
            let client_proof = string_field(object, "clientProof")?.to_owned();
            validate_lower_hex(&client_proof, 64, "clientProof")?;
            Ok(Message::Auth(Auth { client_proof }))
        }
        "auth_ok" => {
            let bridge_session_id = decode_bridge_session_id(object)?;
            Ok(Message::AuthOk(AuthOk { bridge_session_id }))
        }
        "auth_err" => {
            let code_raw = string_field(object, "code")?;
            let code = AuthErrorCode::parse(code_raw).ok_or(ProtocolError::InvalidField("code"))?;
            let message = match object.get("message") {
                None => None,
                Some(value) => {
                    let text = value
                        .as_str()
                        .ok_or(ProtocolError::InvalidField("message"))?;
                    validate_text_length(text, "message")?;
                    Some(text.to_owned())
                }
            };
            Ok(Message::AuthErr(AuthErr { code, message }))
        }
        "ping" => Ok(Message::Ping(Ping {
            ts_ms: u64_field(object, "tsMs")?,
        })),
        "pong" => Ok(Message::Pong(Pong {
            ts_ms: u64_field(object, "tsMs")?,
        })),
        "snapshot" => {
            let header = decode_header(object)?;
            let payload = decode_snapshot_payload_value(field(object, "payload")?, false)?;
            Ok(Message::Snapshot(SnapshotFrame { header, payload }))
        }
        "snapshot_chunk" => {
            let header = decode_header(object)?;
            let (chunk_index, total_chunks, data) = decode_chunk_fields(object)?;
            Ok(Message::SnapshotChunk(SnapshotChunk {
                header,
                chunk_index,
                total_chunks,
                data,
            }))
        }
        "delta" => {
            let header = decode_header(object)?;
            let payload_value = field(object, "payload")?;
            let payload = decode_delta_payload(payload_value, false)?;
            Ok(Message::Delta(DeltaFrame { header, payload }))
        }
        "resync_req" => {
            let bridge_session_id = decode_bridge_session_id(object)?;
            let reason_raw = string_field(object, "reason")?;
            let reason =
                ResyncReason::parse(reason_raw).ok_or(ProtocolError::InvalidField("reason"))?;
            Ok(Message::ResyncReq(ResyncReq {
                bridge_session_id,
                reason,
            }))
        }
        _ => Err(ProtocolError::UnknownType),
    }
}

pub(super) fn decode_chunk_fields(
    object: &Map<String, Value>,
) -> Result<(u32, u32, String), ProtocolError> {
    let (chunk_index, total_chunks) = decode_chunk_position(object)?;
    let data = string_field(object, "data")?.to_owned();
    Ok((chunk_index, total_chunks, data))
}

pub(super) fn decode_chunk_position(
    object: &Map<String, Value>,
) -> Result<(u32, u32), ProtocolError> {
    let chunk_index = u32_field(object, "chunkIndex")?;
    let total_chunks = u32_field(object, "totalChunks")?;
    if total_chunks == 0 || total_chunks > MAX_SNAPSHOT_CHUNKS {
        return Err(ProtocolError::InvalidField("totalChunks"));
    }
    if chunk_index >= total_chunks {
        return Err(ProtocolError::InvalidField("chunkIndex"));
    }
    Ok((chunk_index, total_chunks))
}

pub fn decode_frame(line: &[u8]) -> Result<Message, ProtocolError> {
    let text = std::str::from_utf8(line).map_err(|_| ProtocolError::InvalidUtf8)?;
    decode_frame_str(text)
}

pub struct FrameDecoder {
    buffer: Vec<u8>,
    max_frame_bytes: usize,
    failed: bool,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new(MAX_FRAME_BYTES)
    }
}

impl FrameDecoder {
    pub fn new(max_frame_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_frame_bytes,
            failed: false,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Message>, ProtocolError> {
        self.feed_with(chunk, decode_frame)
    }

    pub(super) fn feed_with<T>(
        &mut self,
        chunk: &[u8],
        mut decode: impl FnMut(&[u8]) -> Result<T, ProtocolError>,
    ) -> Result<Vec<T>, ProtocolError> {
        if self.failed {
            return Err(ProtocolError::DecoderFailed);
        }
        let mut messages = Vec::new();
        let mut start = 0usize;
        for (index, &byte) in chunk.iter().enumerate() {
            if byte != b'\n' {
                continue;
            }
            let segment = &chunk[start..index];
            if self.buffer.len() + segment.len() > self.max_frame_bytes {
                self.fail();
                return Err(ProtocolError::FrameTooLarge);
            }
            self.buffer.extend_from_slice(segment);
            let decoded = decode(&self.buffer);
            self.buffer.clear();
            match decoded {
                Ok(message) => messages.push(message),
                Err(error) => {
                    self.fail();
                    return Err(error);
                }
            }
            start = index + 1;
        }
        let tail = &chunk[start..];
        if self.buffer.len() + tail.len() > self.max_frame_bytes {
            self.fail();
            return Err(ProtocolError::FrameTooLarge);
        }
        self.buffer.extend_from_slice(tail);
        Ok(messages)
    }

    pub fn finish(&mut self) -> Result<Vec<Message>, ProtocolError> {
        if self.failed {
            return Err(ProtocolError::DecoderFailed);
        }
        if !self.buffer.is_empty() {
            self.fail();
            return Err(ProtocolError::IncompleteFrame);
        }
        Ok(Vec::new())
    }

    pub fn pending_bytes(&self) -> usize {
        self.buffer.len()
    }

    fn fail(&mut self) {
        self.failed = true;
        self.buffer.clear();
    }
}
