use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::types::{
    AuthConnectionStatusField, AuthResponse, ChannelInfo, ClientMoved, ClientPropertiesUpdated,
    ClientSelfPropertyUpdated, ClientSnapshot, ConnectStatusChanged, ConnectionSnapshot,
    ConnectionStatus, IgnoreReason, InvalidMicFields, ParsedFrame, PropertyUpdate, ProtocolError,
    ProtocolEvent, SelfPropertyFlag, TalkStatusChanged,
};

pub fn parse_json(payload: &str) -> Result<ParsedFrame, ProtocolError> {
    let value: Value = serde_json::from_str(payload).map_err(|_| ProtocolError::MalformedJson)?;
    parse_frame(&value)
}

pub fn parse_frame(frame: &Value) -> Result<ParsedFrame, ProtocolError> {
    let map = frame.as_object().ok_or(ProtocolError::NotObject)?;
    let frame_type = match map.get("type") {
        Some(Value::String(text)) => text.as_str(),
        Some(Value::Null) | None => return Err(ProtocolError::MissingField("type")),
        Some(_) => return Err(ProtocolError::InvalidField("type")),
    };
    if frame_type == "[REDACTED]" {
        return Ok(ParsedFrame::Ignored(IgnoreReason::RedactedEventType));
    }
    let event = match frame_type {
        "auth" => ProtocolEvent::Auth(parse_auth(map)?),
        "connectStatusChanged" | "connectionStatusChanged" | "connect_status_changed" => {
            ProtocolEvent::ConnectStatusChanged(parse_connect_status_changed(map)?)
        }
        "currentConnectionIdChanged"
        | "currentConnectionChanged"
        | "activeConnectionChanged"
        | "current_connection_changed" => parse_current_connection_changed(map)?,
        "serverPropertiesUpdated" | "server_properties_updated" => {
            parse_server_properties_updated(map)?
        }
        "channels" => parse_channels(map)?,
        "channelPropertiesUpdated" | "channel_properties_updated" => {
            parse_channel_properties_updated(map)?
        }
        "clientMoved" | "client_moved" => ProtocolEvent::ClientMoved(parse_client_moved(map)?),
        "channelsSubscribed" | "channels_subscribed" => ProtocolEvent::ChannelsSubscribed {
            connection_id: parse_channels_subscribed(map)?,
        },
        "clientPropertiesUpdated" | "client_properties_updated" => {
            ProtocolEvent::ClientPropertiesUpdated(parse_client_properties_updated(map)?)
        }
        "clientSelfPropertyUpdated" | "client_self_property_updated" => {
            ProtocolEvent::ClientSelfPropertyUpdated(parse_client_self_property_updated(map)?)
        }
        "talkStatusChanged" | "clientTalkStatusChanged" | "talk_status_changed" => {
            ProtocolEvent::TalkStatusChanged(parse_talk_status_changed(map)?)
        }
        _ => return Ok(ParsedFrame::Ignored(IgnoreReason::UnknownEventType)),
    };
    Ok(ParsedFrame::Event(event))
}

fn payload_object(frame: &Map<String, Value>) -> Result<&Map<String, Value>, ProtocolError> {
    match frame.get("payload") {
        Some(Value::Object(payload)) => Ok(payload),
        Some(Value::Null) | None => Err(ProtocolError::MissingField("payload")),
        Some(_) => Err(ProtocolError::InvalidField("payload")),
    }
}

fn first_present<'a>(
    map: &'a Map<String, Value>,
    keys: &[&'static str],
) -> Option<(&'static str, &'a Value)> {
    keys.iter()
        .find_map(|key| map.get(*key).map(|value| (*key, value)))
}

fn find_bool_field(map: &Map<String, Value>, keys: &[&'static str]) -> Option<bool> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(parse_bool))
}

fn parse_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::Number(number) => match number.as_i64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        Value::String(text) if text.eq_ignore_ascii_case("true") => Some(true),
        Value::String(text) if text.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

fn own_u64(value: &Value, field: &'static str) -> Result<u64, ProtocolError> {
    match value {
        Value::Number(number) => number.as_u64().ok_or(ProtocolError::InvalidField(field)),
        Value::String(text) => {
            if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
                text.parse::<u64>()
                    .map_err(|_| ProtocolError::InvalidField(field))
            } else {
                Err(ProtocolError::InvalidField(field))
            }
        }
        _ => Err(ProtocolError::InvalidField(field)),
    }
}

fn required_u64(
    map: &Map<String, Value>,
    keys: &[&'static str],
    field: &'static str,
) -> Result<u64, ProtocolError> {
    match first_present(map, keys) {
        None => Err(ProtocolError::MissingField(field)),
        Some((_, Value::Null)) => Err(ProtocolError::InvalidField(field)),
        Some((_, value)) => own_u64(value, field),
    }
}

fn optional_u64(
    map: &Map<String, Value>,
    keys: &[&'static str],
    field: &'static str,
) -> Result<Option<u64>, ProtocolError> {
    match first_present(map, keys) {
        None | Some((_, Value::Null)) => Ok(None),
        Some((_, value)) => own_u64(value, field).map(Some),
    }
}

fn channel_value(value: &Value, field: &'static str) -> Result<Option<u64>, ProtocolError> {
    if value.is_null() {
        return Ok(None);
    }
    let id = own_u64(value, field)?;
    Ok((id != 0).then_some(id))
}

fn parse_connection_status_lenient(value: &Value) -> Option<ConnectionStatus> {
    match value {
        Value::Number(number) => number.as_i64().and_then(ConnectionStatus::from_code),
        Value::String(label) => ConnectionStatus::from_label(label),
        _ => None,
    }
}

fn parse_connection_status_strict(value: &Value) -> Result<ConnectionStatus, ProtocolError> {
    parse_connection_status_lenient(value).ok_or(ProtocolError::InvalidEnum("status"))
}

fn parse_auth_connection_status(value: &Value) -> AuthConnectionStatusField {
    match value {
        Value::String(text) if text == "[REDACTED]" => AuthConnectionStatusField::Redacted,
        Value::Number(number) => number
            .as_i64()
            .and_then(ConnectionStatus::from_code)
            .map(AuthConnectionStatusField::Known)
            .unwrap_or(AuthConnectionStatusField::Unknown),
        Value::String(label) => ConnectionStatus::from_label(label)
            .map(AuthConnectionStatusField::Known)
            .unwrap_or(AuthConnectionStatusField::Unknown),
        _ => AuthConnectionStatusField::Unknown,
    }
}

fn auth_payload_error(status_code: i64, error: ProtocolError) -> ProtocolError {
    if status_code == 0 {
        ProtocolError::IncompatiblePayload
    } else {
        error
    }
}

fn parse_properties_map(properties: &Map<String, Value>) -> PropertyUpdate {
    let input_hardware = ["inputHardware", "input_hardware"];
    let input_deactivated = ["inputDeactivated", "input_deactivated"];
    let input_hardware_disabled = ["inputHardwareDisabled", "input_hardware_disabled"];
    let input_muted = ["inputMuted", "input_muted"];
    let flag_talking = ["flagTalking", "isTalking", "talking", "flag_talking"];
    let read = |keys: &[&'static str]| {
        first_present(properties, keys).and_then(|(_, value)| parse_bool(value))
    };
    let invalid = |keys: &[&'static str]| {
        first_present(properties, keys).is_some_and(|(_, value)| parse_bool(value).is_none())
    };
    PropertyUpdate {
        avatar: properties
            .get("flagAvatar")
            .map(|v| v.as_str().and_then(crate::avatar::Checksum::parse)),
        nickname: properties
            .get("nickname")
            .and_then(Value::as_str)
            .map(str::to_owned),
        away: find_bool_field(properties, &["away"]),
        flag_talking: read(&flag_talking),
        input_deactivated: read(&input_deactivated),
        input_hardware: read(&input_hardware),
        input_hardware_disabled: read(&input_hardware_disabled),
        input_muted: read(&input_muted),
        invalid_mic_fields: InvalidMicFields {
            input_hardware: invalid(&input_hardware),
            input_deactivated: invalid(&input_deactivated),
            input_hardware_disabled: invalid(&input_hardware_disabled),
            input_muted: invalid(&input_muted),
            flag_talking: invalid(&flag_talking),
        },
        output_hardware: find_bool_field(properties, &["outputHardware", "output_hardware"]),
        output_muted: find_bool_field(properties, &["outputMuted", "output_muted"]),
        is_recording: find_bool_field(properties, &["isRecording", "is_recording"]),
        priority_speaker: find_bool_field(
            properties,
            &[
                "isPrioritySpeaker",
                "prioritySpeaker",
                "priority_speaker",
                "is_priority_speaker",
            ],
        ),
    }
}

fn parse_optional_properties(
    map: &Map<String, Value>,
    keys: &[&'static str],
    field: &'static str,
) -> Result<Option<PropertyUpdate>, ProtocolError> {
    match first_present(map, keys) {
        None | Some((_, Value::Null)) => Ok(None),
        Some((_, Value::Object(properties))) => Ok(Some(parse_properties_map(properties))),
        Some((_, _)) => Err(ProtocolError::InvalidField(field)),
    }
}

fn parse_channel_node(node: &Value) -> Option<ChannelInfo> {
    let map = node.as_object()?;
    let id = own_u64(map.get("id")?, "channelId").ok()?;
    let parent_id = first_present(map, &["parentId", "parent_id"]).and_then(|(_, value)| {
        if value.is_null() {
            return None;
        }
        let id = own_u64(value, "parentId").ok()?;
        (id != 0).then_some(id)
    });
    let properties = map.get("properties").and_then(Value::as_object);
    let name = properties
        .and_then(|props| props.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let subscribed = properties.and_then(|props| {
        find_bool_field(
            props,
            &[
                "flagAreSubscribed",
                "isSubscribed",
                "subscribed",
                "flag_are_subscribed",
            ],
        )
    });
    Some(ChannelInfo {
        id,
        parent_id,
        name,
        subscribed,
    })
}

fn parse_channel_infos(info: &Map<String, Value>) -> Vec<ChannelInfo> {
    let mut channels = BTreeMap::new();
    if let Some(roots) = info.get("rootChannels").and_then(Value::as_array) {
        for node in roots {
            if let Some(channel) = parse_channel_node(node) {
                channels.insert(channel.id, channel);
            }
        }
    }
    if let Some(sub_channels) = info.get("subChannels").and_then(Value::as_object) {
        for children in sub_channels.values() {
            if let Some(nodes) = children.as_array() {
                for node in nodes {
                    if let Some(channel) = parse_channel_node(node) {
                        channels.insert(channel.id, channel);
                    }
                }
            }
        }
    }
    channels.into_values().collect()
}

fn parse_auth(frame: &Map<String, Value>) -> Result<AuthResponse, ProtocolError> {
    let payload = payload_object(frame)?;
    let status_code = frame
        .get("status")
        .and_then(Value::as_object)
        .and_then(|status| status.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let current_connection_id =
        match first_present(payload, &["currentConnectionId", "current_connection_id"]) {
            None | Some((_, Value::Null)) => 0,
            Some((_, value)) => own_u64(value, "currentConnectionId")
                .map_err(|error| auth_payload_error(status_code, error))?,
        };
    let connections = match first_present(payload, &["connections"]) {
        None | Some((_, Value::Null)) => Vec::new(),
        Some((_, Value::Array(items))) => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                parsed.push(
                    parse_connection_snapshot(item)
                        .map_err(|error| auth_payload_error(status_code, error))?,
                );
            }
            parsed
        }
        Some((_, _)) => {
            return Err(auth_payload_error(
                status_code,
                ProtocolError::InvalidField("connections"),
            ))
        }
    };
    Ok(AuthResponse {
        status_code,
        current_connection_id,
        connections,
    })
}

fn parse_connection_snapshot(value: &Value) -> Result<ConnectionSnapshot, ProtocolError> {
    let map = value
        .as_object()
        .ok_or(ProtocolError::InvalidField("connections"))?;
    let id = required_u64(
        map,
        &["id", "connectionId", "connection_id"],
        "connections.id",
    )?;
    let client_id = optional_u64(
        map,
        &["clientId", "client_id", "selfClientId"],
        "connections.clientId",
    )?;
    let status = match first_present(map, &["status", "connectStatus", "connectionStatus"]) {
        None | Some((_, Value::Null)) => AuthConnectionStatusField::Missing,
        Some((_, value)) => parse_auth_connection_status(value),
    };
    let server_name = first_present(map, &["properties", "serverProperties"])
        .and_then(|(_, value)| value.as_object())
        .and_then(|props| first_present(props, &["name", "serverName", "server_name"]))
        .and_then(|(_, value)| value.as_str())
        .map(str::to_owned);
    let channels = match first_present(map, &["channelInfos", "channelInfo", "channels"]) {
        None | Some((_, Value::Null)) => Vec::new(),
        Some((_, Value::Object(info))) => parse_channel_infos(info),
        Some((_, _)) => return Err(ProtocolError::InvalidField("channelInfos")),
    };
    let clients = match first_present(map, &["clientInfos", "clients"]) {
        None | Some((_, Value::Null)) => Vec::new(),
        Some((_, Value::Array(items))) => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                parsed.push(parse_client_snapshot(item)?);
            }
            parsed
        }
        Some((_, _)) => return Err(ProtocolError::InvalidField("clientInfos")),
    };
    Ok(ConnectionSnapshot {
        id,
        client_id,
        status,
        server_name,
        channels,
        clients,
    })
}

fn parse_client_snapshot(value: &Value) -> Result<ClientSnapshot, ProtocolError> {
    let map = value
        .as_object()
        .ok_or(ProtocolError::InvalidField("clientInfos"))?;
    let id = required_u64(map, &["id", "clientId", "client_id"], "clientInfos.id")?;
    let channel_id = match first_present(map, &["channelId", "channel_id"]) {
        None | Some((_, Value::Null)) => None,
        Some((_, value)) => channel_value(value, "clientInfos.channelId")?,
    };
    let properties = match first_present(
        map,
        &["properties", "clientProperties", "client_properties"],
    ) {
        None | Some((_, Value::Null)) => PropertyUpdate::default(),
        Some((_, Value::Object(properties))) => parse_properties_map(properties),
        Some((_, _)) => return Err(ProtocolError::InvalidField("clientInfos.properties")),
    };
    Ok(ClientSnapshot {
        id,
        channel_id,
        properties,
    })
}

fn parse_connect_status_changed(
    frame: &Map<String, Value>,
) -> Result<ConnectStatusChanged, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let status = match first_present(payload, &["status", "connectStatus", "connectionStatus"]) {
        None | Some((_, Value::Null)) => return Err(ProtocolError::MissingField("status")),
        Some((_, value)) => parse_connection_status_strict(value)?,
    };
    let mut self_client_id = None;
    let mut server_name = None;
    match payload.get("info") {
        None | Some(Value::Null) => {}
        Some(Value::Object(info)) => {
            self_client_id = optional_u64(
                info,
                &["clientId", "client_id", "selfClientId"],
                "info.clientId",
            )?;
            server_name = first_present(info, &["serverName", "server_name", "name"])
                .and_then(|(_, value)| value.as_str())
                .map(str::to_owned);
        }
        Some(_) => return Err(ProtocolError::InvalidField("info")),
    }
    if self_client_id.is_none() {
        self_client_id = optional_u64(
            payload,
            &["clientId", "client_id", "selfClientId"],
            "clientId",
        )?;
    }
    Ok(ConnectStatusChanged {
        connection_id,
        status,
        self_client_id,
        server_name,
    })
}

fn parse_current_connection_changed(
    frame: &Map<String, Value>,
) -> Result<ProtocolEvent, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = match first_present(
        payload,
        &[
            "connectionId",
            "connection_id",
            "currentConnectionId",
            "current_connection_id",
            "activeConnectionId",
            "active_connection_id",
            "id",
        ],
    ) {
        None => return Err(ProtocolError::MissingField("connectionId")),
        Some((_, Value::Null)) => None,
        Some((_, value)) => {
            let id = own_u64(value, "connectionId")?;
            (id != 0).then_some(id)
        }
    };
    Ok(ProtocolEvent::CurrentConnectionChanged { connection_id })
}

fn parse_server_properties_updated(
    frame: &Map<String, Value>,
) -> Result<ProtocolEvent, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let properties = match first_present(
        payload,
        &["properties", "serverProperties", "server_properties"],
    ) {
        None | Some((_, Value::Null)) => None,
        Some((_, Value::Object(properties))) => Some(properties),
        Some((_, _)) => return Err(ProtocolError::InvalidField("properties")),
    };
    let name = properties
        .and_then(|props| first_present(props, &["name", "serverName", "server_name"]))
        .and_then(|(_, value)| value.as_str())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    Ok(ProtocolEvent::ServerPropertiesUpdated {
        connection_id,
        name,
    })
}

fn parse_channels(frame: &Map<String, Value>) -> Result<ProtocolEvent, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let info = match payload.get("info") {
        None | Some(Value::Null) => payload,
        Some(Value::Object(info)) => info,
        Some(_) => return Err(ProtocolError::InvalidField("info")),
    };
    Ok(ProtocolEvent::Channels {
        connection_id,
        channels: parse_channel_infos(info),
    })
}

fn parse_channel_properties_updated(
    frame: &Map<String, Value>,
) -> Result<ProtocolEvent, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let channel_id = required_u64(payload, &["channelId", "channel_id"], "channelId")?;
    let properties = match first_present(
        payload,
        &["properties", "channelProperties", "channel_properties"],
    ) {
        None | Some((_, Value::Null)) => None,
        Some((_, Value::Object(properties))) => Some(properties),
        Some((_, _)) => return Err(ProtocolError::InvalidField("properties")),
    };
    let name = properties
        .and_then(|props| first_present(props, &["name", "channelName", "channel_name"]))
        .and_then(|(_, value)| value.as_str())
        .map(str::to_owned);
    let subscribed = properties.and_then(|props| {
        find_bool_field(
            props,
            &[
                "flagAreSubscribed",
                "isSubscribed",
                "subscribed",
                "flag_are_subscribed",
            ],
        )
    });
    Ok(ProtocolEvent::ChannelPropertiesUpdated {
        connection_id,
        channel_id,
        name,
        subscribed,
    })
}

fn parse_client_moved(frame: &Map<String, Value>) -> Result<ClientMoved, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let client_id = required_u64(payload, &["clientId", "client_id"], "clientId")?;
    let new_channel_id = match first_present(
        payload,
        &[
            "newChannelId",
            "new_channel_id",
            "newChannel",
            "toChannelId",
            "to_channel_id",
            "channelId",
            "channel_id",
        ],
    ) {
        None => return Err(ProtocolError::MissingField("newChannelId")),
        Some((_, value)) => channel_value(value, "newChannelId")?,
    };
    let old_channel_id = match first_present(
        payload,
        &[
            "oldChannelId",
            "old_channel_id",
            "fromChannelId",
            "from_channel_id",
        ],
    ) {
        None | Some((_, Value::Null)) => None,
        Some((_, value)) => channel_value(value, "oldChannelId")?,
    };
    let properties = parse_optional_properties(
        payload,
        &["properties", "clientProperties", "client_properties"],
        "properties",
    )?;
    Ok(ClientMoved {
        connection_id,
        client_id,
        new_channel_id,
        old_channel_id,
        properties,
    })
}

fn parse_channels_subscribed(frame: &Map<String, Value>) -> Result<u64, ProtocolError> {
    let payload = payload_object(frame)?;
    required_u64(payload, &["connectionId", "connection_id"], "connectionId")
}

fn parse_client_properties_updated(
    frame: &Map<String, Value>,
) -> Result<ClientPropertiesUpdated, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let client_id = required_u64(payload, &["clientId", "client_id"], "clientId")?;
    let properties = parse_optional_properties(
        payload,
        &["properties", "clientProperties", "client_properties"],
        "properties",
    )?
    .unwrap_or_default();
    Ok(ClientPropertiesUpdated {
        connection_id,
        client_id,
        properties,
    })
}

fn parse_self_property_flag(text: &str) -> Option<SelfPropertyFlag> {
    match text {
        "flagTalking" | "isTalking" | "talking" | "flag_talking" => {
            Some(SelfPropertyFlag::FlagTalking)
        }
        "inputMuted" | "input_muted" => Some(SelfPropertyFlag::InputMuted),
        "outputMuted" | "output_muted" => Some(SelfPropertyFlag::OutputMuted),
        "away" => Some(SelfPropertyFlag::Away),
        "inputDeactivated" | "input_deactivated" => Some(SelfPropertyFlag::InputDeactivated),
        "inputHardware" | "input_hardware" => Some(SelfPropertyFlag::InputHardware),
        "inputHardwareDisabled" | "input_hardware_disabled" => {
            Some(SelfPropertyFlag::InputHardwareDisabled)
        }
        "outputHardware" | "output_hardware" => Some(SelfPropertyFlag::OutputHardware),
        "isRecording" | "is_recording" => Some(SelfPropertyFlag::IsRecording),
        "isPrioritySpeaker" | "prioritySpeaker" | "priority_speaker" => {
            Some(SelfPropertyFlag::PrioritySpeaker)
        }
        _ => None,
    }
}

fn parse_client_self_property_updated(
    frame: &Map<String, Value>,
) -> Result<ClientSelfPropertyUpdated, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let flag = match first_present(payload, &["flag", "property"]) {
        None => return Err(ProtocolError::MissingField("flag")),
        Some((_, Value::String(text))) => {
            if text == "flagAvatar" {
                let raw = payload
                    .get("properties")
                    .and_then(|p| p.get("flagAvatar"))
                    .or_else(|| payload.get("newValue"))
                    .or_else(|| payload.get("value"))
                    .ok_or(ProtocolError::MissingField("flagAvatar"))?;
                return Ok(ClientSelfPropertyUpdated {
                    connection_id,
                    flag: SelfPropertyFlag::Avatar(
                        raw.as_str().and_then(crate::avatar::Checksum::parse),
                    ),
                    new_value: None,
                });
            }
            parse_self_property_flag(text).ok_or(ProtocolError::InvalidEnum("flag"))?
        }
        Some((_, _)) => return Err(ProtocolError::InvalidField("flag")),
    };
    let new_value = match first_present(payload, &["newValue", "new_value", "value"]) {
        None => return Err(ProtocolError::MissingField("newValue")),
        Some((_, value)) => parse_bool(value),
    };
    Ok(ClientSelfPropertyUpdated {
        connection_id,
        flag,
        new_value,
    })
}

fn parse_talk_status_changed(
    frame: &Map<String, Value>,
) -> Result<TalkStatusChanged, ProtocolError> {
    let payload = payload_object(frame)?;
    let connection_id = required_u64(payload, &["connectionId", "connection_id"], "connectionId")?;
    let client_id = required_u64(payload, &["clientId", "client_id"], "clientId")?;
    let status = match first_present(payload, &["status", "talkStatus", "talk_status"]) {
        None | Some((_, Value::Null)) => return Err(ProtocolError::MissingField("status")),
        Some((_, Value::Number(number))) => match number.as_i64() {
            Some(0) => 0,
            Some(1) => 1,
            _ => return Err(ProtocolError::InvalidEnum("status")),
        },
        Some((_, _)) => return Err(ProtocolError::InvalidEnum("status")),
    };
    let is_whisper = match first_present(
        payload,
        &["isWhisper", "isWhispering", "whispering", "is_whisper"],
    ) {
        None | Some((_, Value::Null)) => false,
        Some((_, value)) => parse_bool(value).ok_or(ProtocolError::InvalidField("isWhisper"))?,
    };
    Ok(TalkStatusChanged {
        connection_id,
        client_id,
        status,
        is_whisper,
    })
}
