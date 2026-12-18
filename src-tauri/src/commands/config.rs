use std::sync::Arc;

use serde_json::Value;
use tauri::{State, WebviewWindow};

use crate::{
    config::{
        AppConfig, AppConfigPatch, ConfigError, ConfigStore, PreferredSource as ConfigPreferred,
    },
    domain::DataSourceMode,
    overlay::OverlayManager,
    sources::{coordinator::SourceCoordinator, status::PreferredSource, ts6::runtime::Ts6Runtime},
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;
type Ts6RuntimeState = Option<Arc<Ts6Runtime>>;

fn available(store: &ConfigState) -> Result<&ConfigStore, String> {
    store.as_ref().map_err(ToString::to_string)
}

fn require_full_config_access(label: &str) -> Result<(), WindowAccessDenied> {
    ConfigAccess::Full.require(label)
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
    require_full_config_access(window.label())?;
    available(&store)?.get().map_err(|error| error.to_string())
}

fn preferred_from_config(preferred: ConfigPreferred) -> PreferredSource {
    match preferred {
        ConfigPreferred::Ts6 => PreferredSource::Ts6,
        ConfigPreferred::Ts3 => PreferredSource::Ts3,
    }
}

fn apply_runtime_sync(
    config: &AppConfig,
    overlay: &OverlayManager,
    coordinator: &SourceCoordinator,
    runtime: Option<&Ts6Runtime>,
) -> Result<(), String> {
    let next_voice = config.overlays.voice.clone();
    let next_source_mode: DataSourceMode = config.data_source.mode.into();
    let next_preferred = preferred_from_config(config.data_source.default_preferred);
    overlay
        .sync_from_config(next_voice)
        .map_err(|error| format!("配置已保存，但同步悬浮窗状态失败：{error}"))?;
    coordinator
        .set_mode(next_source_mode)
        .map_err(|error| format!("配置已保存，但同步数据源模式失败：{error}"))?;
    coordinator
        .set_default_preferred(next_preferred)
        .map_err(|error| format!("配置已保存，但同步默认优先源失败：{error}"))?;
    if let Some(runtime) = runtime {
        if runtime.port() != config.data_source.ts6_port {
            runtime
                .set_port(config.data_source.ts6_port)
                .map_err(|error| format!("配置已保存，但切换 TS6 端口失败：{error}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn update_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    overlay: State<'_, OverlayManager>,
    coordinator: State<'_, Arc<SourceCoordinator>>,
    runtime: State<'_, Ts6RuntimeState>,
    config: Value,
) -> Result<(), String> {
    require_full_config_access(window.label())?;
    let config = AppConfig::from_wire(config).map_err(|error| error.to_string())?;
    available(&store)?
        .update(config.clone())
        .map_err(|error| error.to_string())?;
    apply_runtime_sync(&config, &overlay, &coordinator, runtime.as_deref())
}

#[tauri::command]
pub fn patch_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    overlay: State<'_, OverlayManager>,
    coordinator: State<'_, Arc<SourceCoordinator>>,
    runtime: State<'_, Ts6RuntimeState>,
    patch: Value,
) -> Result<AppConfig, String> {
    require_full_config_access(window.label())?;
    let patch = AppConfigPatch::from_wire(patch).map_err(|error| error.to_string())?;
    let merged = available(&store)?
        .apply_patch(patch)
        .map_err(|error| error.to_string())?;
    apply_runtime_sync(&merged, &overlay, &coordinator, runtime.as_deref())?;
    Ok(merged)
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

    #[test]
    fn patch_config_is_main_only_and_rejects_overlay_voice() {
        assert_eq!(require_full_config_access(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_full_config_access(label), Err(WindowAccessDenied));
        }
    }
}
