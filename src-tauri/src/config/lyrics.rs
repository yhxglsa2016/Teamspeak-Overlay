//! Validation and defaults for the public, non-sensitive lyrics configuration.

use reqwest::Url;
use serde::{Deserialize, Deserializer, Serialize};

use super::{ConfigError, LyricsOverlayConfig, OverlayAlign};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricsAuthMode {
    #[default]
    ApiKey,
    Session,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricsDisplayMode {
    #[default]
    DoubleLine,
    SingleLine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricsLockMode {
    #[default]
    Linked,
    Independent,
}

/// Settings patch excludes window geometry, visibility and live lock state.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LyricsOverlayPatch {
    enabled: Option<bool>,
    bg_opacity: Option<f64>,
    scale: Option<f64>,
    align: Option<OverlayAlign>,
    #[serde(
        default,
        deserialize_with = "deserialize_service_patch",
        skip_serializing_if = "Option::is_none"
    )]
    service_url: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_bot_patch",
        skip_serializing_if = "Option::is_none"
    )]
    bot_id: Option<Option<String>>,
    auth_mode: Option<LyricsAuthMode>,
    display_mode: Option<LyricsDisplayMode>,
    font_size: Option<u8>,
    primary_color: Option<String>,
    secondary_color: Option<String>,
    outline_strength: Option<u8>,
    opacity: Option<f64>,
    max_width: Option<u16>,
    lock_mode: Option<LyricsLockMode>,
}

fn deserialize_service_patch<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    deserialize_service_origin(deserializer).map(Some)
}

fn deserialize_bot_patch<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

impl LyricsOverlayPatch {
    pub(crate) fn disables_window(&self) -> bool {
        self.enabled == Some(false)
    }

    pub(super) fn apply_to(&self, target: &mut LyricsOverlayConfig) {
        target.enabled = self.enabled.unwrap_or(target.enabled);
        target.bg_opacity = self.bg_opacity.unwrap_or(target.bg_opacity);
        target.scale = self.scale.unwrap_or(target.scale);
        target.align = self.align.unwrap_or(target.align);
        if let Some(url) = &self.service_url {
            target.service_url.clone_from(url);
        }
        if let Some(bot) = &self.bot_id {
            target.bot_id.clone_from(bot);
        }
        target.auth_mode = self.auth_mode.unwrap_or(target.auth_mode);
        target.display_mode = self.display_mode.unwrap_or(target.display_mode);
        target.font_size = self.font_size.unwrap_or(target.font_size);
        if let Some(color) = &self.primary_color {
            target.primary_color.clone_from(color);
        }
        if let Some(color) = &self.secondary_color {
            target.secondary_color.clone_from(color);
        }
        target.outline_strength = self.outline_strength.unwrap_or(target.outline_strength);
        target.opacity = self.opacity.unwrap_or(target.opacity);
        target.max_width = self.max_width.unwrap_or(target.max_width);
        target.lock_mode = self.lock_mode.unwrap_or(target.lock_mode);
    }
}

pub(super) fn default_font_size() -> u8 {
    28
}

pub(super) fn default_primary_color() -> String {
    "#FFFFFF".into()
}

pub(super) fn default_secondary_color() -> String {
    "#CFD4E0".into()
}

pub(super) fn default_outline_strength() -> u8 {
    2
}

pub(super) fn default_opacity() -> f64 {
    1.0
}

pub(super) fn default_max_width() -> u16 {
    960
}

pub(super) fn deserialize_service_origin<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|value| {
            parse_service_origin(&value)
                .map(|url| url.origin().ascii_serialization())
                .map_err(serde::de::Error::custom)
        })
        .transpose()
}

pub(crate) fn parse_service_origin(value: &str) -> Result<Url, ConfigError> {
    let invalid = || ConfigError::InvalidField("overlays.lyrics.serviceUrl");
    if value.len() > 2048
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || value.contains(['\\', '?', '#'])
    {
        return Err(invalid());
    }
    let (scheme, rest) = value.split_once("://").ok_or_else(invalid)?;
    let (http_scheme, allow_ws_path) = match scheme.to_ascii_lowercase().as_str() {
        "http" => ("http", false),
        "https" => ("https", false),
        "ws" => ("http", true),
        "wss" => ("https", true),
        _ => return Err(invalid()),
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty()
        || authority.contains('@')
        || authority.ends_with(':')
        || !(path.is_empty() || (allow_ws_path && path == "ws"))
    {
        return Err(invalid());
    }
    let url = Url::parse(&format!("{http_scheme}://{authority}")).map_err(|_| invalid())?;
    if !url.has_host() || url.port() == Some(0) {
        return Err(invalid());
    }
    Ok(url)
}

impl LyricsOverlayConfig {
    pub(super) fn validate_source_and_appearance(&self) -> Result<(), ConfigError> {
        if let Some(url) = &self.service_url {
            parse_service_origin(url)?;
        }
        fn color(value: &str) -> bool {
            value.strip_prefix('#').is_some_and(|hex| {
                hex.len() == 6 && hex.as_bytes().iter().all(u8::is_ascii_hexdigit)
            })
        }
        for (valid, field) in [
            (
                self.bot_id.as_ref().is_none_or(|id| {
                    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
                }),
                "overlays.lyrics.botId",
            ),
            (
                (12..=64).contains(&self.font_size),
                "overlays.lyrics.fontSize",
            ),
            (color(&self.primary_color), "overlays.lyrics.primaryColor"),
            (
                color(&self.secondary_color),
                "overlays.lyrics.secondaryColor",
            ),
            (
                self.outline_strength <= 4,
                "overlays.lyrics.outlineStrength",
            ),
            (
                (0.0..=1.0).contains(&self.opacity),
                "overlays.lyrics.opacity",
            ),
            (
                (240..=1920).contains(&self.max_width),
                "overlays.lyrics.maxWidth",
            ),
        ] {
            if !valid {
                return Err(ConfigError::InvalidField(field));
            }
        }
        Ok(())
    }
}
