use std::fmt;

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

/// A u64 represented as a decimal string on the wire (v1.0 compatibility).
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

/// v1.1 IPC 使用的规范无前导零十进制 u64。
///
/// 供连接 ID、五层版本计数（`viewEpoch`、`collectionRevision`、`sessionId`、
/// `revision`、`sequence`）以及恢复令牌使用；跨 IPC 边界始终序列化为十进制字符串，
/// 禁止按浮点数或字符串字典序比较。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecimalU64(pub u64);

impl DecimalU64 {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1);

    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub fn checked_increment(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }

    /// 仅接受 `"0"` 或无前导零的正十进制字符串。
    pub fn parse(value: &str) -> Option<Self> {
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if value.len() > 1 && value.starts_with('0') {
            return None;
        }
        value.parse::<u64>().ok().map(Self)
    }
}

impl fmt::Display for DecimalU64 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl From<u64> for DecimalU64 {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl From<DecimalU64> for u64 {
    fn from(value: DecimalU64) -> Self {
        value.0
    }
}

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DecimalU64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| serde::de::Error::custom("expected a canonical decimal u64 string"))
    }
}

/// 连接键的来源部分，不含 `"none"`。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionSource {
    #[default]
    Ts6,
    Ts3,
    Mock,
}

impl ConnectionSource {
    pub fn from_data_source_kind(kind: DataSourceKind) -> Option<Self> {
        match kind {
            DataSourceKind::Ts6 => Some(Self::Ts6),
            DataSourceKind::Ts3 => Some(Self::Ts3),
            DataSourceKind::Mock => Some(Self::Mock),
            DataSourceKind::None => None,
        }
    }

    pub const fn as_data_source_kind(self) -> DataSourceKind {
        match self {
            Self::Ts6 => DataSourceKind::Ts6,
            Self::Ts3 => DataSourceKind::Ts3,
            Self::Mock => DataSourceKind::Mock,
        }
    }
}

/// 统一连接键 `ConnectionKey = { source, connectionId }`。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionKey {
    pub source: ConnectionSource,
    pub connection_id: DecimalU64,
}

impl ConnectionKey {
    pub fn new(source: ConnectionSource, connection_id: u64) -> Option<Self> {
        (connection_id > 0).then_some(Self {
            source,
            connection_id: DecimalU64(connection_id),
        })
    }

    pub const fn is_positive(&self) -> bool {
        self.connection_id.0 > 0
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionKeyWire {
    source: ConnectionSource,
    connection_id: DecimalU64,
}

impl<'de> Deserialize<'de> for ConnectionKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = ConnectionKeyWire::deserialize(deserializer)?;
        if wire.connection_id.0 == 0 {
            return Err(serde::de::Error::custom("connectionId must be positive"));
        }
        Ok(Self {
            source: wire.source,
            connection_id: wire.connection_id,
        })
    }
}

/// `DataSourceStatus.activeSources` 的固定展示顺序：TS6 → TS3 → Mock。
pub const ACTIVE_SOURCE_ORDER: [DataSourceKind; 3] = [
    DataSourceKind::Ts6,
    DataSourceKind::Ts3,
    DataSourceKind::Mock,
];

/// 去重、过滤 `"none"` 并按 TS6 → TS3 → Mock 固定顺序归一化活动来源列表。
pub fn canonical_active_sources(
    sources: impl IntoIterator<Item = DataSourceKind>,
) -> Vec<DataSourceKind> {
    let mut present = [false; 3];
    for source in sources {
        match source {
            DataSourceKind::Ts6 => present[0] = true,
            DataSourceKind::Ts3 => present[1] = true,
            DataSourceKind::Mock => present[2] = true,
            DataSourceKind::None => {}
        }
    }
    ACTIVE_SOURCE_ORDER
        .into_iter()
        .zip(present)
        .filter_map(|(source, present)| present.then_some(source))
        .collect()
}

/// v1.0 兼容的 `activeSource` 投影：取 `activeSources` 首项，空列表为 `"none"`。
pub fn project_legacy_active_source(active_sources: &[DataSourceKind]) -> DataSourceKind {
    active_sources
        .iter()
        .copied()
        .find(|source| *source != DataSourceKind::None)
        .unwrap_or(DataSourceKind::None)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub mode: DataSourceMode,
    pub active_source: DataSourceKind,
    #[serde(default)]
    pub active_sources: Vec<DataSourceKind>,
    pub ts6: Ts6Status,
    pub ts3: Ts3Status,
    pub mock_enabled: bool,
}

impl SourceStatus {
    /// 设置 `activeSources` 并同步旧的 `activeSource` 首项/`"none"` 投影。
    pub fn with_active_sources(
        mut self,
        sources: impl IntoIterator<Item = DataSourceKind>,
    ) -> Self {
        self.active_sources = canonical_active_sources(sources);
        self.active_source = project_legacy_active_source(&self.active_sources);
        self
    }

    /// 归一化 `activeSources` 顺序并重建 legacy 投影。
    pub fn normalize_active_sources(&mut self) {
        self.active_sources = canonical_active_sources(self.active_sources.iter().copied());
        self.active_source = project_legacy_active_source(&self.active_sources);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ts6Status {
    pub auth_state: Ts6AuthState,
    pub in_server: bool,
    pub ready: bool,
    #[serde(default)]
    pub ready_connection_count: u64,
    #[serde(default)]
    pub syncing: bool,
    pub last_error: Option<String>,
}

/// TS3 Bridge 鉴权协商后固定的实际线协议版本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeProtocolVersion {
    V1,
    V2,
}

impl BridgeProtocolVersion {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
        }
    }

    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            _ => None,
        }
    }
}

impl Serialize for BridgeProtocolVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.as_u8())
    }
}

impl<'de> Deserialize<'de> for BridgeProtocolVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u8::deserialize(deserializer)?;
        Self::from_u8(value)
            .ok_or_else(|| serde::de::Error::custom("bridgeProtocolVersion must be 1 or 2"))
    }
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
    #[serde(default)]
    pub ready_connection_count: u64,
    pub plugin_version: Option<String>,
    #[serde(default)]
    pub bridge_protocol_version: Option<BridgeProtocolVersion>,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceDeltaKind {
    TalkChanged,
    #[default]
    MemberUpdated,
    MemberJoined,
    MemberLeft,
}

/// v1.0 成员增量结构；v1.1 新增可选连接归属路由字段并以 `None` 保持旧构造/线格式兼容。
///
/// v1.1 集合模式的字符串版本增量见 [`VoiceCollectionDeltaEvent`]。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_epoch: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_revision: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_key: Option<ConnectionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ConnectionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_label: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    #[default]
    Join,
    Leave,
}

/// v1.0 进出频道动态事件；v1.1 可选字段承载集合版本、连接归属与服务器简称前缀。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_epoch: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_revision: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_key: Option<ConnectionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_label: Option<String>,
}

/// 与 [`ChannelActivityEvent`] 同义的 v1.1 命名。
pub type VoiceActivityEvent = ChannelActivityEvent;

/// 麦克风证据三态；缺失或未知必须落到 `None`，不得退化为“可用/true”。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicEvidence {
    High,
    Medium,
    #[default]
    None,
}

/// 已入选分组进入 2s 断线占位的保留时长。
pub const RECONNECTING_PLACEHOLDER_TTL_MS: u64 = 2_000;

/// 五层版本计数（v1.1 IPC 均为规范十进制字符串）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceVersionCounters {
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    pub session_id: DecimalU64,
    pub revision: DecimalU64,
    pub sequence: DecimalU64,
}

/// 集合版本 `(viewEpoch, collectionRevision)`，按整数数值单调比较。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionVersion {
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
}

/// 组级版本游标 `(sessionId, revision, sequence)`，按十进制数值元组比较。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroupCursor {
    pub session_id: DecimalU64,
    pub revision: DecimalU64,
    pub sequence: DecimalU64,
}

/// 集合模式下的分组快照：与 `VoiceSnapshot` 字段一一对应，`revision` 为十进制字符串。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionGroupSnapshot {
    pub session_id: DecimalU64,
    pub source: ConnectionSource,
    pub connection_id: DecimalU64,
    pub self_client_id: Option<DecimalU64>,
    pub sync_state: SyncState,
    pub revision: DecimalU64,
    pub server_name: Option<String>,
    pub channel_id: Option<DecimalU64>,
    pub channel_name: Option<String>,
    pub members: Vec<ChannelMember>,
    pub updated_at_ms: u64,
}

pub type VoiceGroupSnapshot = VoiceCollectionGroupSnapshot;

/// 集合中的分组展示项。`groups` 数组顺序即稳定展示顺序；
/// 断线占位组发布 `invalidated` 空成员快照、`micEvidence: "none"` 与 `reconnecting: true`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionGroup {
    pub key: ConnectionKey,
    pub snapshot: VoiceCollectionGroupSnapshot,
    pub sequence: DecimalU64,
    #[serde(default)]
    pub mic_evidence: MicEvidence,
    pub reconnecting: bool,
}

impl VoiceCollectionGroup {
    pub fn cursor(&self) -> VoiceGroupCursor {
        VoiceGroupCursor {
            session_id: self.snapshot.session_id,
            revision: self.snapshot.revision,
            sequence: self.sequence,
        }
    }

    pub fn is_ready(&self) -> bool {
        !self.reconnecting && self.snapshot.sync_state == SyncState::Ready
    }

    /// 2s 断线占位：新会话 `invalidated` 空成员快照、`micEvidence: "none"` 且 `reconnecting: true`。
    pub fn is_reconnecting_placeholder(&self) -> bool {
        self.reconnecting
            && self.snapshot.sync_state == SyncState::Invalidated
            && self.snapshot.members.is_empty()
            && self.mic_evidence == MicEvidence::None
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiServerLayout {
    pub enabled: bool,
    pub max_visible_servers: u8,
    pub max_visible_users_per_group: u8,
    pub max_visible_users_total: u8,
}

impl Default for MultiServerLayout {
    fn default() -> Self {
        Self {
            enabled: false,
            max_visible_servers: 3,
            max_visible_users_per_group: 5,
            max_visible_users_total: 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionLayout {
    pub multi_server: MultiServerLayout,
    pub max_visible_users: u8,
    pub scale: f64,
    pub activity_feed_enabled: bool,
    /// 通过来源与隐藏过滤、因组数上限未入选的合格连接数。
    pub overflow_server_count: u32,
    /// 高至低排列，与展示顺序分离；仅随集合结构提交重采样。
    pub height_priority_keys: Vec<ConnectionKey>,
}

impl Default for VoiceCollectionLayout {
    fn default() -> Self {
        Self {
            multi_server: MultiServerLayout::default(),
            max_visible_users: 8,
            scale: 1.0,
            activity_feed_enabled: true,
            overflow_server_count: 0,
            height_priority_keys: Vec::new(),
        }
    }
}

/// 集合快照 `{ viewEpoch, collectionRevision, groups, layout }`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionSnapshot {
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    #[serde(default)]
    pub groups: Vec<VoiceCollectionGroup>,
    pub layout: VoiceCollectionLayout,
}

impl VoiceCollectionSnapshot {
    pub fn version(&self) -> VoiceCollectionVersion {
        VoiceCollectionVersion {
            view_epoch: self.view_epoch,
            collection_revision: self.collection_revision,
        }
    }

    pub fn ordered_keys(&self) -> Vec<ConnectionKey> {
        self.groups.iter().map(|group| group.key.clone()).collect()
    }

    pub fn group_order(&self, key: &ConnectionKey) -> Option<usize> {
        self.groups.iter().position(|group| &group.key == key)
    }
}

/// `voice://collection` 集合变更事件。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionEvent {
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    #[serde(default)]
    pub keys: Vec<ConnectionKey>,
    #[serde(default)]
    pub added_groups: Vec<VoiceCollectionGroup>,
    /// 本次转为断线占位的既有组基线。
    #[serde(default)]
    pub updated_groups: Vec<VoiceCollectionGroup>,
    pub layout: VoiceCollectionLayout,
}

pub type VoiceCollectionChangedEvent = VoiceCollectionEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCollectionDeltaKind {
    TalkChanged,
    MemberUpdated,
    MemberJoined,
    MemberLeft,
    GroupUpdated,
}

/// `voice://delta` 的 v1.1 严格字符串版本结构，支持成员增量与组级 `group_updated`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionDeltaEvent {
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    pub key: ConnectionKey,
    pub session_id: DecimalU64,
    pub revision: DecimalU64,
    pub sequence: DecimalU64,
    pub kind: VoiceCollectionDeltaKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ConnectionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<VoiceMemberPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<ChannelMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mic_evidence: Option<MicEvidence>,
    pub timestamp_ms: u64,
}

/// 单组局部重拉请求令牌。单飞请求与响应按令牌、epoch、键与同次入选标识匹配。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroupRecoveryRequest {
    pub token: DecimalU64,
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    pub key: ConnectionKey,
    /// 该键本次入选的集合版本（同次入选标识）。
    pub admission: DecimalU64,
    /// 发起请求时客户端已知的组游标。
    pub known_cursor: VoiceGroupCursor,
}

impl VoiceGroupRecoveryRequest {
    pub fn accepts(&self, response: &VoiceGroupRecoveryResponse) -> bool {
        response.token == self.token
            && response.view_epoch == self.view_epoch
            && response.key == self.key
            && response.admission == self.admission
    }

    pub fn is_superseded_by(&self, group: &VoiceCollectionGroup) -> bool {
        group.cursor() > self.known_cursor
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroupRecoveryResponse {
    pub token: DecimalU64,
    pub view_epoch: DecimalU64,
    pub collection_revision: DecimalU64,
    pub key: ConnectionKey,
    pub admission: DecimalU64,
    pub group: Option<VoiceCollectionGroup>,
}

impl VoiceGroupRecoveryResponse {
    pub fn cursor(&self) -> Option<VoiceGroupCursor> {
        self.group.as_ref().map(VoiceCollectionGroup::cursor)
    }

    /// 迟到的局部回包是否已被更高 `(sessionId, revision, sequence)` 基线覆盖。
    pub fn is_regression_against(&self, current: &VoiceGroupCursor) -> bool {
        self.cursor().is_some_and(|candidate| candidate < *current)
    }
}

/// 移除屏障记录 `(viewEpoch, key, removalCollectionRevision)`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCollectionRemovalBarrier {
    pub view_epoch: DecimalU64,
    pub key: ConnectionKey,
    pub removal_collection_revision: DecimalU64,
}

/// 连接管理只读投影项；不含原始 Server UID、地址或传输标识。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceConnectionStatus {
    pub key: ConnectionKey,
    pub server_name: Option<String>,
    pub in_server: bool,
    pub sync_state: SyncState,
    pub selected: bool,
    pub hidden: bool,
    pub reconnecting: bool,
}

/// `get_voice_connections()` 的只读响应，按连接 ID 的整数升序返回。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceConnectionsSnapshot {
    #[serde(default)]
    pub connections: Vec<VoiceConnectionStatus>,
}

impl VoiceConnectionsSnapshot {
    pub fn sort_by_connection_id(&mut self) {
        self.connections
            .sort_by_key(|connection| connection.key.connection_id.0);
    }
}

/// `set_voice_connection_hidden({ key, hidden })` 请求载荷。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetVoiceConnectionHiddenRequest {
    pub key: ConnectionKey,
    pub hidden: bool,
}

#[cfg(test)]
mod tests;
