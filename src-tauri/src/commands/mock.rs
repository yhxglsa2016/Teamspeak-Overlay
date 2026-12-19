use tauri::{State, WebviewWindow};

use crate::{
    config::{ConfigError, ConfigStore},
    sources::mock::{
        MockAction, MockEngine, MockError, MockPreset, MockRuntimeState, MockScriptId,
    },
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;

fn require_main_window(label: &str) -> Result<(), WindowAccessDenied> {
    WindowRole::Main.require(label)
}

#[tauri::command]
pub fn get_mock_state(
    window: WebviewWindow,
    engine: State<'_, MockEngine>,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    engine.state().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn start_mock_preset(
    window: WebviewWindow,
    engine: State<'_, MockEngine>,
    preset: MockPreset,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    engine
        .start_preset(preset)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn run_mock_script(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    engine: State<'_, MockEngine>,
    script: MockScriptId,
    max_visible_users: Option<u8>,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    let config = store.as_ref().ok().and_then(|store| store.get().ok());
    if script.is_multi()
        && !config
            .as_ref()
            .is_some_and(|config| config.overlays.voice.multi_server.enabled)
    {
        return Err(MockError::MultiServerDisabled.to_string());
    }
    let max_visible_users = max_visible_users
        .unwrap_or_else(|| config.map_or(8, |config| config.overlays.voice.max_visible_users));
    engine
        .run_script_for_max_visible_users(script, max_visible_users)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn start_mock_random(
    window: WebviewWindow,
    engine: State<'_, MockEngine>,
    seed: Option<u64>,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    engine.start_random(seed).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn trigger_mock_action(
    window: WebviewWindow,
    engine: State<'_, MockEngine>,
    action: MockAction,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    engine
        .trigger_action(action)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn stop_mock(
    window: WebviewWindow,
    engine: State<'_, MockEngine>,
) -> Result<MockRuntimeState, String> {
    require_main_window(window.label())?;
    engine.stop().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn mock_commands_are_scoped_to_the_main_window() {
        assert_eq!(require_main_window(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_main_window(label), Err(WindowAccessDenied));
        }
    }
}
