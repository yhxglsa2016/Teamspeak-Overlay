pub mod domain;
pub mod logging;
pub mod platform;
pub mod voice;

mod commands;
mod config;
mod instance;
mod window_auth;

use platform::windows as overlay;
use tauri::{Emitter, Manager, WebviewWindow, WindowEvent};
use thiserror::Error;
use window_auth::{WindowRole, MAIN, OVERLAY_VOICE};

#[derive(Debug, Error)]
pub enum StartupError {
    #[error("日志初始化失败")]
    Logging,
    #[error("TeamSpeak Overlay 启动失败")]
    Runtime(#[source] tauri::Error),
}

#[tauri::command]
fn overlay_ready(window: WebviewWindow) -> Result<(), String> {
    WindowRole::OverlayVoice.require(window.label())?;
    overlay::ready()?;
    window
        .emit_to(MAIN, "overlay-ready", ())
        .map_err(|_| "发送悬浮窗就绪通知失败".into())
}

#[tauri::command]
fn overlay_status(window: WebviewWindow) -> Result<bool, String> {
    WindowRole::Main.require(window.label())?;
    Ok(overlay::is_ready())
}

pub fn run() -> Result<(), StartupError> {
    logging::initialize()?;
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            instance::activate_existing_main(app);
        }))
        .setup(|app| {
            let config = config::ConfigStore::open_app_data();
            if let Err(error) = &config {
                tracing::error!(%error, "配置存储初始化失败");
            }
            app.manage(config);
            let handle = app.handle().clone();
            app.manage(voice::VoiceStateStore::new(move |event| {
                voice::events::emit(&handle, event);
            }));
            let window = app
                .get_webview_window(OVERLAY_VOICE)
                .ok_or("缺少语音悬浮窗配置")?;
            overlay::initialize(window.hwnd()?.0)?;
            tracing::info!("应用窗口初始化完成");
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == MAIN && matches!(event, WindowEvent::CloseRequested { .. }) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            overlay_ready,
            overlay_status,
            commands::config::get_config,
            commands::config::update_config,
            commands::config::save_voice_overlay_position,
            commands::voice::get_voice_snapshot,
            commands::voice::get_source_status,
        ])
        .run(tauri::generate_context!())
        .map_err(StartupError::Runtime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn startup_config_creates_only_main_and_a_hidden_nonactivating_overlay() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["label"], MAIN);
        let voice = &windows[1];
        assert_eq!(voice["label"], OVERLAY_VOICE);
        for flag in ["visible", "decorations", "shadow", "focus", "focusable"] {
            assert_eq!(voice[flag], false, "{flag}");
        }
        for flag in ["transparent", "alwaysOnTop", "skipTaskbar"] {
            assert_eq!(voice[flag], true, "{flag}");
        }
    }

    #[test]
    fn command_capabilities_are_scoped_to_the_intended_windows() {
        let main: Value = serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        let voice: Value =
            serde_json::from_str(include_str!("../capabilities/overlay-voice.json")).unwrap();
        assert_eq!(main["windows"], json!([MAIN]));
        assert_eq!(voice["windows"], json!([OVERLAY_VOICE]));
        assert_eq!(
            main["permissions"],
            json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "allow-overlay-status",
                "allow-get-config",
                "allow-update-config",
                "allow-save-voice-overlay-position",
                "allow-get-voice-snapshot",
                "allow-get-source-status"
            ])
        );
        assert_eq!(
            voice["permissions"],
            json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "allow-overlay-ready",
                "allow-save-voice-overlay-position",
                "allow-get-voice-snapshot"
            ])
        );
    }
}
