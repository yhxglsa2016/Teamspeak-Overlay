use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{lyrics::*, ConfigError};

pub const SCHEMA_VERSION: u32 = 2;
pub(super) const LEGACY_SCHEMA_VERSION: u32 = 1;
const PORT_RANGE: std::ops::RangeInclusive<u16> = 1024..=65535;
const MAX_VISIBLE_USERS_RANGE: std::ops::RangeInclusive<u8> = 3..=20;
const MAX_VISIBLE_SERVERS_RANGE: std::ops::RangeInclusive<u8> = 2..=5;
const MAX_VISIBLE_USERS_PER_GROUP_RANGE: std::ops::RangeInclusive<u8> = 2..=10;
const MAX_VISIBLE_USERS_TOTAL_RANGE: std::ops::RangeInclusive<u8> = 4..=20;
const BG_OPACITY_RANGE: std::ops::RangeInclusive<f64> = 0.0..=0.90;
const SCALE_RANGE: std::ops::RangeInclusive<f64> = 0.75..=1.50;
const ACTIVITY_FEED_DURATION_RANGE: std::ops::RangeInclusive<u8> = 2..=10;

const CURRENT_OBJECT_PATHS: &[&str] = &[
    "",
    "/dataSource",
    "/overlays",
    "/overlays/voice",
    "/overlays/voice/multiServer",
    "/overlays/lyrics",
    "/system",
];

const LEGACY_OBJECT_PATHS: &[&str] = &[
    "",
    "/dataSource",
    "/overlays",
    "/overlays/voice",
    "/overlays/lyrics",
    "/system",
];

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppConfig {
    pub schema_version: u32,
    pub data_source: DataSourceConfig,
    pub overlays: OverlaysConfig,
    pub system: SystemConfig,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DataSourceConfig {
    pub mode: DataSourceMode,
    pub default_preferred: PreferredSource,
    pub ts6_port: u16,
    pub ts3_bridge_port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DataSourceMode {
    Auto,
    Ts6,
    Ts3,
}

impl DataSourceMode {
    pub fn connects_ts6(self) -> bool {
        self != Self::Ts3
    }
    pub fn listens_ts3(self) -> bool {
        self != Self::Ts6
    }
}

impl From<DataSourceMode> for crate::domain::DataSourceMode {
    fn from(mode: DataSourceMode) -> Self {
        match mode {
            DataSourceMode::Auto => Self::Auto,
            DataSourceMode::Ts6 => Self::Ts6,
            DataSourceMode::Ts3 => Self::Ts3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PreferredSource {
    Ts6,
    Ts3,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverlaysConfig {
    pub voice: VoiceOverlayConfig,
    pub lyrics: LyricsOverlayConfig,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceOverlayConfig {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub monitor_id: Option<String>,
    pub max_visible_users: u8,
    pub bg_opacity: f64,
    pub scale: f64,
    pub accent_color: String,
    pub align: OverlayAlign,
    pub activity_feed_enabled: bool,
    pub activity_feed_duration_sec: u8,
    pub multi_server: MultiServerConfig,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiServerConfig {
    pub enabled: bool,
    pub max_visible_servers: u8,
    pub max_visible_users_per_group: u8,
    pub max_visible_users_total: u8,
}

impl Default for MultiServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_visible_servers: 3,
            max_visible_users_per_group: 5,
            max_visible_users_total: 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LyricsOverlayConfig {
    pub enabled: bool,
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub monitor_id: Option<String>,
    pub bg_opacity: f64,
    pub scale: f64,
    pub align: OverlayAlign,
    #[serde(default, deserialize_with = "deserialize_service_origin")]
    pub service_url: Option<String>,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub auth_mode: LyricsAuthMode,
    #[serde(default)]
    pub display_mode: LyricsDisplayMode,
    #[serde(default = "default_font_size")]
    pub font_size: u8,
    #[serde(default = "default_primary_color")]
    pub primary_color: String,
    #[serde(default = "default_secondary_color")]
    pub secondary_color: String,
    #[serde(default = "default_outline_strength")]
    pub outline_strength: u8,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_max_width")]
    pub max_width: u16,
    #[serde(default)]
    pub lock_mode: LyricsLockMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayAlign {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en-US")]
    English,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemConfig {
    #[serde(default)]
    pub language: Language,
    pub auto_start: bool,
    #[serde(default = "auto_check_default")]
    pub auto_check_updates: bool,
    pub minimize_to_tray_on_close: bool,
    #[serde(default)]
    pub close_behavior_remembered: bool,
    pub hotkey_enabled: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub toggle_lock_hotkey: Option<String>,
    #[serde(default)]
    pub toggle_visibility_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle_lyrics_lock_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle_lyrics_visibility_hotkey: Option<String>,
}

fn auto_check_default() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceOverlayPosition {
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub monitor_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppConfigPatch {
    #[serde(default)]
    pub data_source: Option<DataSourcePatch>,
    #[serde(default)]
    pub overlays: Option<OverlaysPatch>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DataSourcePatch {
    #[serde(default)]
    pub mode: Option<DataSourceMode>,
    #[serde(default)]
    pub default_preferred: Option<PreferredSource>,
    #[serde(default)]
    pub ts6_port: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverlaysPatch {
    #[serde(default)]
    pub voice: Option<VoiceOverlayPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<LyricsOverlayPatch>,
}

/// 仅包含外观与行为字段的语音悬浮窗补丁。
///
/// 运行态字段（`visible` / `x` / `y` / `monitorId`）与锁定态由悬浮窗管理器专用命令维护，
/// 不通过配置补丁提交，避免旧整份配置覆盖最新的拖拽/托盘状态。
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceOverlayPatch {
    #[serde(default)]
    pub max_visible_users: Option<u8>,
    #[serde(default)]
    pub bg_opacity: Option<f64>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub accent_color: Option<String>,
    #[serde(default)]
    pub align: Option<OverlayAlign>,
    #[serde(default)]
    pub activity_feed_enabled: Option<bool>,
    #[serde(default)]
    pub activity_feed_duration_sec: Option<u8>,
    #[serde(default)]
    pub multi_server: Option<MultiServerPatch>,
}

/// 多服务器设置的部分补丁，字段名与 [`MultiServerConfig`] 一致。
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiServerPatch {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub max_visible_servers: Option<u8>,
    #[serde(default)]
    pub max_visible_users_per_group: Option<u8>,
    #[serde(default)]
    pub max_visible_users_total: Option<u8>,
}

impl AppConfigPatch {
    pub fn from_wire(value: Value) -> Result<Self, ConfigError> {
        let object = value.as_object().ok_or(ConfigError::InvalidStructure)?;
        if let Some(source) = object.get("dataSource") {
            if !source.is_object() {
                return Err(ConfigError::InvalidStructure);
            }
        }
        if let Some(overlays) = object.get("overlays") {
            if !overlays.is_object() {
                return Err(ConfigError::InvalidStructure);
            }
            if let Some(voice) = overlays.get("voice") {
                if !voice.is_object() {
                    return Err(ConfigError::InvalidStructure);
                }
                if let Some(multi_server) = voice.get("multiServer") {
                    if !multi_server.is_object() {
                        return Err(ConfigError::InvalidStructure);
                    }
                }
            }
            if let Some(lyrics) = overlays.get("lyrics") {
                if lyrics.as_object().is_none_or(serde_json::Map::is_empty) {
                    return Err(ConfigError::InvalidStructure);
                }
            }
        }
        serde_json::from_value(value).map_err(|_| ConfigError::InvalidStructure)
    }

    pub(super) fn apply_to(&self, config: &mut AppConfig) {
        if let Some(lyrics) = self.overlays.as_ref().and_then(|item| item.lyrics.as_ref()) {
            lyrics.apply_to(&mut config.overlays.lyrics);
        }
        if let Some(source) = &self.data_source {
            if let Some(mode) = source.mode {
                config.data_source.mode = mode;
            }
            if let Some(default_preferred) = source.default_preferred {
                config.data_source.default_preferred = default_preferred;
            }
            if let Some(ts6_port) = source.ts6_port {
                config.data_source.ts6_port = ts6_port;
            }
        }
        if let Some(voice) = self.overlays.as_ref().and_then(|item| item.voice.as_ref()) {
            let target = &mut config.overlays.voice;
            if let Some(max_visible_users) = voice.max_visible_users {
                target.max_visible_users = max_visible_users;
            }
            if let Some(bg_opacity) = voice.bg_opacity {
                target.bg_opacity = bg_opacity;
            }
            if let Some(scale) = voice.scale {
                target.scale = scale;
            }
            if let Some(accent_color) = &voice.accent_color {
                target.accent_color = accent_color.clone();
            }
            if let Some(align) = voice.align {
                target.align = align;
            }
            if let Some(activity_feed_enabled) = voice.activity_feed_enabled {
                target.activity_feed_enabled = activity_feed_enabled;
            }
            if let Some(activity_feed_duration_sec) = voice.activity_feed_duration_sec {
                target.activity_feed_duration_sec = activity_feed_duration_sec;
            }
            if let Some(multi_server) = &voice.multi_server {
                let target = &mut target.multi_server;
                if let Some(enabled) = multi_server.enabled {
                    target.enabled = enabled;
                }
                if let Some(max_visible_servers) = multi_server.max_visible_servers {
                    target.max_visible_servers = max_visible_servers;
                }
                if let Some(max_visible_users_per_group) = multi_server.max_visible_users_per_group
                {
                    target.max_visible_users_per_group = max_visible_users_per_group;
                }
                if let Some(max_visible_users_total) = multi_server.max_visible_users_total {
                    target.max_visible_users_total = max_visible_users_total;
                }
            }
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            data_source: DataSourceConfig {
                mode: DataSourceMode::Auto,
                default_preferred: PreferredSource::Ts6,
                ts6_port: 5899,
                ts3_bridge_port: 23579,
            },
            overlays: OverlaysConfig {
                voice: VoiceOverlayConfig {
                    visible: true,
                    x: 24,
                    y: 24,
                    monitor_id: None,
                    max_visible_users: 8,
                    bg_opacity: 0.58,
                    scale: 1.0,
                    accent_color: "#22C55E".into(),
                    align: OverlayAlign::Left,
                    activity_feed_enabled: true,
                    activity_feed_duration_sec: 4,
                    multi_server: MultiServerConfig::default(),
                },
                lyrics: LyricsOverlayConfig {
                    enabled: false,
                    visible: false,
                    x: 24,
                    y: 320,
                    monitor_id: None,
                    bg_opacity: 0.58,
                    scale: 1.0,
                    align: OverlayAlign::Left,
                    service_url: None,
                    bot_id: None,
                    auth_mode: LyricsAuthMode::default(),
                    display_mode: LyricsDisplayMode::default(),
                    font_size: default_font_size(),
                    primary_color: default_primary_color(),
                    secondary_color: default_secondary_color(),
                    outline_strength: default_outline_strength(),
                    opacity: default_opacity(),
                    max_width: default_max_width(),
                    lock_mode: LyricsLockMode::default(),
                },
            },
            system: SystemConfig {
                auto_start: false,
                language: Language::default(),
                auto_check_updates: auto_check_default(),
                minimize_to_tray_on_close: true,
                close_behavior_remembered: false,
                hotkey_enabled: false,
                toggle_lock_hotkey: None,
                toggle_visibility_hotkey: None,
                toggle_lyrics_lock_hotkey: None,
                toggle_lyrics_visibility_hotkey: None,
            },
        }
    }
}

impl AppConfig {
    pub fn from_wire(value: Value) -> Result<Self, ConfigError> {
        Self::require_wire_objects(&value)?;
        serde_json::from_value(value).map_err(|_| ConfigError::InvalidStructure)
    }

    pub(super) fn require_wire_objects(value: &Value) -> Result<(), ConfigError> {
        // Serde's derived struct deserializer also accepts positional arrays.
        require_objects(value, CURRENT_OBJECT_PATHS)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(ConfigError::InvalidField("schemaVersion"));
        }
        let voice = &self.overlays.voice;
        validate_common(
            &self.data_source,
            &self.overlays.lyrics,
            voice.max_visible_users,
            voice.bg_opacity,
            voice.scale,
            &voice.accent_color,
            voice.activity_feed_duration_sec,
        )?;
        let multi_server = &voice.multi_server;
        for (valid, field) in [
            (
                MAX_VISIBLE_SERVERS_RANGE.contains(&multi_server.max_visible_servers),
                "overlays.voice.multiServer.maxVisibleServers",
            ),
            (
                MAX_VISIBLE_USERS_PER_GROUP_RANGE
                    .contains(&multi_server.max_visible_users_per_group),
                "overlays.voice.multiServer.maxVisibleUsersPerGroup",
            ),
            (
                MAX_VISIBLE_USERS_TOTAL_RANGE.contains(&multi_server.max_visible_users_total),
                "overlays.voice.multiServer.maxVisibleUsersTotal",
            ),
        ] {
            if !valid {
                return Err(ConfigError::InvalidField(field));
            }
        }
        Ok(())
    }
}

fn require_objects(value: &Value, paths: &[&str]) -> Result<(), ConfigError> {
    for path in paths {
        if !value.pointer(path).is_some_and(Value::is_object) {
            return Err(ConfigError::InvalidStructure);
        }
    }
    Ok(())
}

fn validate_common(
    source: &DataSourceConfig,
    lyrics: &LyricsOverlayConfig,
    max_visible_users: u8,
    bg_opacity: f64,
    scale: f64,
    accent_color: &str,
    activity_feed_duration_sec: u8,
) -> Result<(), ConfigError> {
    let valid_accent = accent_color.len() == 7
        && accent_color.starts_with('#')
        && accent_color.as_bytes()[1..]
            .iter()
            .all(u8::is_ascii_hexdigit);
    for (valid, field) in [
        (PORT_RANGE.contains(&source.ts6_port), "dataSource.ts6Port"),
        (
            PORT_RANGE.contains(&source.ts3_bridge_port),
            "dataSource.ts3BridgePort",
        ),
        (
            source.ts6_port != source.ts3_bridge_port,
            "dataSource.ts6Port / dataSource.ts3BridgePort",
        ),
        (
            MAX_VISIBLE_USERS_RANGE.contains(&max_visible_users),
            "overlays.voice.maxVisibleUsers",
        ),
        (
            BG_OPACITY_RANGE.contains(&bg_opacity),
            "overlays.voice.bgOpacity",
        ),
        (SCALE_RANGE.contains(&scale), "overlays.voice.scale"),
        (valid_accent, "overlays.voice.accentColor"),
        (
            ACTIVITY_FEED_DURATION_RANGE.contains(&activity_feed_duration_sec),
            "overlays.voice.activityFeedDurationSec",
        ),
        (
            BG_OPACITY_RANGE.contains(&lyrics.bg_opacity),
            "overlays.lyrics.bgOpacity",
        ),
        (SCALE_RANGE.contains(&lyrics.scale), "overlays.lyrics.scale"),
    ] {
        if !valid {
            return Err(ConfigError::InvalidField(field));
        }
    }
    lyrics.validate_source_and_appearance()
}

/// `schemaVersion: 1` 的独立配置模型：仅用于读取旧配置并在显式 `v1 → v2` 迁移前严格校验，
/// 不包含 v2 新增的 `overlays.voice.multiServer`。
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct LegacyV1AppConfig {
    pub schema_version: u32,
    pub data_source: DataSourceConfig,
    pub overlays: LegacyV1OverlaysConfig,
    pub system: SystemConfig,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct LegacyV1OverlaysConfig {
    pub voice: LegacyV1VoiceOverlayConfig,
    pub lyrics: LyricsOverlayConfig,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct LegacyV1VoiceOverlayConfig {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub monitor_id: Option<String>,
    pub max_visible_users: u8,
    pub bg_opacity: f64,
    pub scale: f64,
    pub accent_color: String,
    pub align: OverlayAlign,
    pub activity_feed_enabled: bool,
    pub activity_feed_duration_sec: u8,
}

impl LegacyV1AppConfig {
    pub(super) fn from_wire(value: Value) -> Result<Self, ConfigError> {
        require_objects(&value, LEGACY_OBJECT_PATHS)?;
        serde_json::from_value(value).map_err(|_| ConfigError::InvalidStructure)
    }

    pub(super) fn from_slice(bytes: &[u8], value: &Value) -> Result<Self, ConfigError> {
        require_objects(value, LEGACY_OBJECT_PATHS)?;
        // Parse the original bytes so duplicate fields cannot mask invalid input.
        serde_json::from_slice(bytes).map_err(|_| ConfigError::InvalidStructure)
    }

    pub(super) fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != LEGACY_SCHEMA_VERSION {
            return Err(ConfigError::InvalidField("schemaVersion"));
        }
        let voice = &self.overlays.voice;
        validate_common(
            &self.data_source,
            &self.overlays.lyrics,
            voice.max_visible_users,
            voice.bg_opacity,
            voice.scale,
            &voice.accent_color,
            voice.activity_feed_duration_sec,
        )
    }

    pub(super) fn migrate(self) -> AppConfig {
        let voice = self.overlays.voice;
        AppConfig {
            schema_version: SCHEMA_VERSION,
            data_source: self.data_source,
            overlays: OverlaysConfig {
                voice: VoiceOverlayConfig {
                    visible: voice.visible,
                    x: voice.x,
                    y: voice.y,
                    monitor_id: voice.monitor_id,
                    max_visible_users: voice.max_visible_users,
                    bg_opacity: voice.bg_opacity,
                    scale: voice.scale,
                    accent_color: voice.accent_color,
                    align: voice.align,
                    activity_feed_enabled: voice.activity_feed_enabled,
                    activity_feed_duration_sec: voice.activity_feed_duration_sec,
                    multi_server: MultiServerConfig::default(),
                },
                lyrics: self.overlays.lyrics,
            },
            system: self.system,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DataSourceMode;
    use crate::domain::DataSourceMode as DomainDataSourceMode;

    #[test]
    fn data_source_mode_converts_to_domain_mode() {
        assert_eq!(
            DomainDataSourceMode::from(DataSourceMode::Auto),
            DomainDataSourceMode::Auto
        );
        assert_eq!(
            DomainDataSourceMode::from(DataSourceMode::Ts6),
            DomainDataSourceMode::Ts6
        );
        assert_eq!(
            DomainDataSourceMode::from(DataSourceMode::Ts3),
            DomainDataSourceMode::Ts3
        );
    }
}
