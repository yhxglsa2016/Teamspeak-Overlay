use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! wire_enum {
    ($name:ident, $default:ident $(, $variant:ident)* $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            #[default]
            $default,
            $($variant,)*
        }
    };
}

wire_enum!(DataSourceKind, None, Ts6, Ts3, Mock);
wire_enum!(DataSourceMode, Auto, Ts6, Ts3);
wire_enum!(TalkStatus, Silent, Talking, Whispering);
wire_enum!(SyncState, Invalidated, Syncing, Ready);
wire_enum!(
    Ts6AuthState,
    Disconnected,
    Connecting,
    Authenticating,
    AwaitingApproval,
    Authenticated,
    Synchronizing,
    Ready,
    Rejected,
    Incompatible
);

/// A u64 represented as a decimal string on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct DecimalId(pub u64);

impl Serialize for DecimalId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DecimalId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(serde::de::Error::custom("expected a decimal u64 string"));
        }
        value.parse().map(Self).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub mode: DataSourceMode,
    pub active_source: DataSourceKind,
    pub ts6: Ts6Status,
    pub ts3: Ts3Status,
    pub mock_enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ts6Status {
    pub auth_state: Ts6AuthState,
    pub in_server: bool,
    pub ready: bool,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ts3Status {
    pub port: Option<u16>,
    pub server_listening: bool,
    pub plugin_connected: bool,
    pub plugin_authenticated: bool,
    pub in_server: bool,
    pub syncing: bool,
    pub ready: bool,
    pub plugin_version: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMember {
    pub id: String,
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
    pub avatar_hash: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSnapshot {
    pub session_id: DecimalId,
    pub source: DataSourceKind,
    pub connection_id: Option<DecimalId>,
    pub self_client_id: Option<DecimalId>,
    pub sync_state: SyncState,
    pub revision: u64,
    pub server_name: Option<String>,
    pub channel_id: Option<DecimalId>,
    pub channel_name: Option<String>,
    pub members: Vec<ChannelMember>,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PatchField<T> {
    #[default]
    Missing,
    Null,
    Value(T),
}

impl<T> PatchField<T> {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    fn into_update(self) -> Option<Option<T>> {
        match self {
            Self::Missing => None,
            Self::Null => Some(None),
            Self::Value(value) => Some(Some(value)),
        }
    }
}

impl<T: Serialize> Serialize for PatchField<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Value(value) => value.serialize(serializer),
            Self::Missing | Self::Null => serializer.serialize_none(),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(value) => Self::Value(value),
            None => Self::Null,
        })
    }
}

// Keep field declarations, application and diffing on the same field list.
macro_rules! member_patch {
    ($($field:ident: $ty:ty),+; $($nullable:ident: $inner:ty),+) => {
        #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        pub struct VoiceMemberPatch {
            $(#[serde(skip_serializing_if = "Option::is_none")]
              pub $field: Option<$ty>,)+
            $(#[serde(skip_serializing_if = "PatchField::is_missing")]
              pub $nullable: PatchField<$inner>,)+
        }

        impl VoiceMemberPatch {
            pub(crate) fn apply(self, member: &mut ChannelMember) {
                $(if let Some(value) = self.$field { member.$field = value; })+
                $(if let Some(value) = self.$nullable.into_update() { member.$nullable = value; })+
            }

            pub(crate) fn between(old: &ChannelMember, new: &ChannelMember) -> Self {
                Self {
                    $($field: (old.$field != new.$field).then(|| new.$field.to_owned()),)+
                    $($nullable: if old.$nullable == new.$nullable {
                        PatchField::Missing
                    } else {
                        match &new.$nullable {
                            Some(value) => PatchField::Value(value.to_owned()),
                            None => PatchField::Null,
                        }
                    },)+
                }
            }
        }
    };
}

member_patch! {
    nickname: String, is_self: bool, talk_status: TalkStatus, input_muted: bool,
    output_muted: bool, input_hardware_disabled: bool, away: bool, is_recording: bool,
    priority_speaker: bool;
    talk_started_at_ms: u64, last_talk_ended_at_ms: u64, avatar_hash: String, avatar_url: String
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceDeltaKind {
    TalkChanged,
    MemberUpdated,
    MemberJoined,
    MemberLeft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDeltaEvent {
    pub session_id: DecimalId,
    pub revision: u64,
    pub sequence: u64,
    pub kind: VoiceDeltaKind,
    pub member_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<VoiceMemberPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<ChannelMember>,
    pub timestamp_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Join,
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelActivityEvent {
    pub event_id: String,
    pub session_id: DecimalId,
    pub source: DataSourceKind,
    pub kind: ActivityKind,
    pub member_id: String,
    pub nickname: String,
    pub reason: String,
    pub timestamp_ms: u64,
}

#[cfg(test)]
mod tests;
