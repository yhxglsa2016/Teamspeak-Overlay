use thiserror::Error;

/// TeamSpeak 6 connection lifecycle reported by `connectStatusChanged` /
/// `auth.connections[].status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Establishing,
    Ready,
}

impl ConnectionStatus {
    pub fn from_code(code: i64) -> Option<Self> {
        match code {
            0 => Some(Self::Disconnected),
            1 => Some(Self::Connecting),
            2 => Some(Self::Connected),
            3 => Some(Self::Establishing),
            4 => Some(Self::Ready),
            _ => None,
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label.to_ascii_lowercase().as_str() {
            "disconnected" => Some(Self::Disconnected),
            "connecting" => Some(Self::Connecting),
            "connected" => Some(Self::Connected),
            "establishing" | "negotiating" | "subscribing" => Some(Self::Establishing),
            "ready" => Some(Self::Ready),
            _ => None,
        }
    }
}

/// Raw `auth.connections[].status` field as received from the wire. Archive
/// sanitization redacts this field to `[REDACTED]`; missing, redacted and
/// unknown values must never be confused with a real lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthConnectionStatusField {
    Known(ConnectionStatus),
    Redacted,
    Missing,
    Unknown,
}

impl AuthConnectionStatusField {
    pub fn known(self) -> Option<ConnectionStatus> {
        match self {
            Self::Known(status) => Some(status),
            Self::Redacted | Self::Missing | Self::Unknown => None,
        }
    }

    pub fn is_ready(self) -> bool {
        matches!(self, Self::Known(ConnectionStatus::Ready))
    }
}

/// Snapshot returned by a successful `auth` response. `apiKey` is deliberately
/// not represented so credentials can never leak through this module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthResponse {
    pub status_code: i64,
    pub current_connection_id: u64,
    pub connections: Vec<ConnectionSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionSnapshot {
    pub id: u64,
    pub client_id: Option<u64>,
    pub status: AuthConnectionStatusField,
    pub server_name: Option<String>,
    pub channels: Vec<ChannelInfo>,
    pub clients: Vec<ClientSnapshot>,
}

impl ConnectionSnapshot {
    /// A connection that carries a snapshot payload may be treated as an
    /// active candidate during offline archive fixture replay when its status
    /// was sanitized to `[REDACTED]`. Real runtime sessions must pass
    /// `allow_redacted_status_fallback = false`.
    pub fn has_snapshot_payload(&self) -> bool {
        self.client_id.is_some() || !self.clients.is_empty() || !self.channels.is_empty()
    }

    pub fn is_active_snapshot(&self, allow_redacted_status_fallback: bool) -> bool {
        match self.status {
            AuthConnectionStatusField::Known(ConnectionStatus::Ready) => true,
            AuthConnectionStatusField::Redacted => {
                allow_redacted_status_fallback && self.has_snapshot_payload()
            }
            AuthConnectionStatusField::Known(_)
            | AuthConnectionStatusField::Missing
            | AuthConnectionStatusField::Unknown => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelInfo {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub name: Option<String>,
    pub subscribed: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSnapshot {
    pub id: u64,
    pub channel_id: Option<u64>,
    pub properties: PropertyUpdate,
}

/// Partial client property patch. `None` means the field was absent from the
/// frame and must preserve the existing value; `Some(false)` overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropertyUpdate {
    pub(crate) avatar: Option<Option<crate::avatar::Checksum>>,
    pub nickname: Option<String>,
    pub away: Option<bool>,
    pub flag_talking: Option<bool>,
    pub input_deactivated: Option<bool>,
    pub input_hardware: Option<bool>,
    pub input_hardware_disabled: Option<bool>,
    pub input_muted: Option<bool>,
    pub(crate) invalid_mic_fields: InvalidMicFields,
    pub output_hardware: Option<bool>,
    pub output_muted: Option<bool>,
    pub is_recording: Option<bool>,
    pub priority_speaker: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InvalidMicFields {
    pub input_hardware: bool,
    pub input_deactivated: bool,
    pub input_hardware_disabled: bool,
    pub input_muted: bool,
    pub flag_talking: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectStatusChanged {
    pub connection_id: u64,
    pub status: ConnectionStatus,
    pub self_client_id: Option<u64>,
    pub server_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientMoved {
    pub connection_id: u64,
    pub client_id: u64,
    pub new_channel_id: Option<u64>,
    pub old_channel_id: Option<u64>,
    pub properties: Option<PropertyUpdate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelfPropertyFlag {
    Avatar(Option<crate::avatar::Checksum>),
    FlagTalking,
    InputMuted,
    OutputMuted,
    Away,
    InputDeactivated,
    InputHardware,
    InputHardwareDisabled,
    OutputHardware,
    IsRecording,
    PrioritySpeaker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientPropertiesUpdated {
    pub connection_id: u64,
    pub client_id: u64,
    pub properties: PropertyUpdate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSelfPropertyUpdated {
    pub connection_id: u64,
    pub flag: SelfPropertyFlag,
    pub new_value: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TalkStatusChanged {
    pub connection_id: u64,
    pub client_id: u64,
    pub status: u8,
    pub is_whisper: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolEvent {
    Auth(AuthResponse),
    ConnectStatusChanged(ConnectStatusChanged),
    CurrentConnectionChanged {
        connection_id: Option<u64>,
    },
    ServerPropertiesUpdated {
        connection_id: u64,
        name: Option<String>,
    },
    Channels {
        connection_id: u64,
        channels: Vec<ChannelInfo>,
    },
    ChannelPropertiesUpdated {
        connection_id: u64,
        channel_id: u64,
        name: Option<String>,
        subscribed: Option<bool>,
    },
    ClientMoved(ClientMoved),
    ChannelsSubscribed {
        connection_id: u64,
    },
    ClientPropertiesUpdated(ClientPropertiesUpdated),
    ClientSelfPropertyUpdated(ClientSelfPropertyUpdated),
    TalkStatusChanged(TalkStatusChanged),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreReason {
    UnknownEventType,
    RedactedEventType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedFrame {
    Event(ProtocolEvent),
    Ignored(IgnoreReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("协议帧不是合法 JSON")]
    MalformedJson,
    #[error("协议帧不是 JSON 对象")]
    NotObject,
    #[error("协议帧缺少必要字段: {0}")]
    MissingField(&'static str),
    #[error("协议帧字段类型非法: {0}")]
    InvalidField(&'static str),
    #[error("协议帧枚举值非法: {0}")]
    InvalidEnum(&'static str),
    #[error("协议帧关键结构不兼容")]
    IncompatiblePayload,
}
