use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ConfigError;

pub const SCHEMA_VERSION: u32 = 1;
const PORT_RANGE: std::ops::RangeInclusive<u16> = 1024..=65535;
const MAX_VISIBLE_USERS_RANGE: std::ops::RangeInclusive<u8> = 3..=20;
const BG_OPACITY_RANGE: std::ops::RangeInclusive<f64> = 0.0..=0.90;
const SCALE_RANGE: std::ops::RangeInclusive<f64> = 0.75..=1.50;
const ACTIVITY_FEED_DURATION_RANGE: std::ops::RangeInclusive<u8> = 2..=10;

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
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayAlign {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemConfig {
    pub auto_start: bool,
    pub minimize_to_tray_on_close: bool,
    pub hotkey_enabled: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub toggle_lock_hotkey: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceOverlayPosition {
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub monitor_id: Option<String>,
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
                },
            },
            system: SystemConfig {
                auto_start: false,
                minimize_to_tray_on_close: true,
                hotkey_enabled: false,
                toggle_lock_hotkey: None,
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
        for path in [
            "",
            "/dataSource",
            "/overlays",
            "/overlays/voice",
            "/overlays/lyrics",
            "/system",
        ] {
            if !value.pointer(path).is_some_and(Value::is_object) {
                return Err(ConfigError::InvalidStructure);
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let source = &self.data_source;
        let voice = &self.overlays.voice;
        let lyrics = &self.overlays.lyrics;
        let valid_accent = voice.accent_color.len() == 7
            && voice.accent_color.starts_with('#')
            && voice.accent_color.as_bytes()[1..]
                .iter()
                .all(u8::is_ascii_hexdigit);

        for (valid, field) in [
            (self.schema_version == SCHEMA_VERSION, "schemaVersion"),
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
                MAX_VISIBLE_USERS_RANGE.contains(&voice.max_visible_users),
                "overlays.voice.maxVisibleUsers",
            ),
            (
                BG_OPACITY_RANGE.contains(&voice.bg_opacity),
                "overlays.voice.bgOpacity",
            ),
            (SCALE_RANGE.contains(&voice.scale), "overlays.voice.scale"),
            (valid_accent, "overlays.voice.accentColor"),
            (
                ACTIVITY_FEED_DURATION_RANGE.contains(&voice.activity_feed_duration_sec),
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
        Ok(())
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
