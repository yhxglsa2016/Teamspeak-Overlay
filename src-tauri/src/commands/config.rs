use std::sync::Arc;

use serde_json::Value;
use tauri::{State, WebviewWindow};

use crate::{
    config::{AppConfig, ConfigError, ConfigStore},
    domain::DataSourceMode,
    overlay::OverlayManager,
    voice::VoiceStateStore,
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;

fn available(store: &ConfigState) -> Result<&ConfigStore, String> {
    store.as_ref().map_err(ToString::to_string)
}

#[derive(Clone, Copy)]
enum ConfigAccess {
    Full,
    VoicePosition,
}

impl ConfigAccess {
    fn require(self, label: &str) -> Result<(), WindowAccessDenied> {
        match self {
            Self::Full => WindowRole::Main.require(label),
            Self::VoicePosition => WindowRole::Main
                .require(label)
                .or_else(|_| WindowRole::OverlayVoice.require(label)),
        }
    }
}

#[tauri::command]
pub fn get_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
) -> Result<AppConfig, String> {
    ConfigAccess::Full.require(window.label())?;
    available(&store)?.get().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn update_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    overlay: State<'_, OverlayManager>,
    voice: State<'_, Arc<VoiceStateStore>>,
    config: Value,
) -> Result<(), String> {
    ConfigAccess::Full.require(window.label())?;
    let config = AppConfig::from_wire(config).map_err(|error| error.to_string())?;
    let next_voice = config.overlays.voice.clone();
    let next_source_mode: DataSourceMode = config.data_source.mode.into();
    available(&store)?
        .update(config)
        .map_err(|error| error.to_string())?;
    if let Err(error) = overlay.sync_from_config(next_voice) {
        tracing::warn!(%error, "配置保存后同步悬浮窗状态失败");
    }
    if let Err(error) = voice.set_source_mode(next_source_mode) {
        tracing::warn!(%error, "配置保存后同步数据源模式失败");
    }
    Ok(())
}

#[tauri::command]
pub fn save_voice_overlay_position(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    position: Value,
) -> Result<(), String> {
    ConfigAccess::VoicePosition.require(window.label())?;
    if !position.is_object() {
        return Err(ConfigError::InvalidStructure.to_string());
    }
    let position =
        serde_json::from_value(position).map_err(|_| ConfigError::InvalidStructure.to_string())?;
    available(&store)?
        .save_voice_position(position)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn full_config_is_main_only_and_voice_position_accepts_both_windows() {
        assert_eq!(ConfigAccess::Full.require(MAIN), Ok(()));
        assert_eq!(
            ConfigAccess::Full.require(OVERLAY_VOICE),
            Err(WindowAccessDenied)
        );
        assert_eq!(ConfigAccess::VoicePosition.require(MAIN), Ok(()));
        assert_eq!(ConfigAccess::VoicePosition.require(OVERLAY_VOICE), Ok(()));
        for access in [ConfigAccess::Full, ConfigAccess::VoicePosition] {
            for label in ["overlay-lyrics", "Main", "main-preview", ""] {
                assert_eq!(access.require(label), Err(WindowAccessDenied));
            }
        }
    }
}
