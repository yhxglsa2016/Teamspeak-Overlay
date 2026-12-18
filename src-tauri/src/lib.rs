pub mod domain;
pub mod logging;
pub mod overlay;
pub mod platform;
pub mod sources;
pub mod tray;
pub mod voice;

mod commands;
mod config;
mod instance;
mod window_auth;

use std::sync::Arc;

use tauri::{Manager, WindowEvent};
use thiserror::Error;
use window_auth::{MAIN, OVERLAY_VOICE};

#[derive(Debug, Error)]
pub enum StartupError {
    #[error("日志初始化失败")]
    Logging,
    #[error("TeamSpeak Overlay 启动失败")]
    Runtime(#[source] tauri::Error),
}

pub fn run() -> Result<(), StartupError> {
    logging::initialize()?;
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            instance::activate_existing_main(app);
        }))
        .setup(|app| {
            let config = config::ConfigStore::open_app_data();
            let initial_voice = match &config {
                Ok(store) => store
                    .get()
                    .map(|cfg| cfg.overlays.voice)
                    .unwrap_or_else(|_| config::AppConfig::default().overlays.voice),
                Err(error) => {
                    tracing::error!(%error, "配置存储初始化失败");
                    config::AppConfig::default().overlays.voice
                }
            };
            app.manage(config);

            let initial_voice_visible = initial_voice.visible;
            let overlay_manager = overlay::OverlayManager::new(app.handle().clone(), initial_voice);
            app.manage(overlay_manager);

            let handle = app.handle().clone();
            let voice_store = Arc::new(voice::VoiceStateStore::new(move |event| {
                voice::events::emit(&handle, event);
                match event {
                    voice::VoiceEvent::Snapshot(snapshot) => {
                        let valid = snapshot.sync_state == domain::SyncState::Ready
                            && !snapshot.members.is_empty();
                        handle
                            .state::<overlay::OverlayManager>()
                            .set_has_valid_data(valid);
                    }
                    voice::VoiceEvent::Delta(delta) => {
                        if matches!(
                            delta.kind,
                            domain::VoiceDeltaKind::MemberJoined
                                | domain::VoiceDeltaKind::MemberLeft
                        ) {
                            let app = handle.clone();
                            let _ = handle.run_on_main_thread(move || {
                                if let Ok(snapshot) =
                                    app.state::<Arc<voice::VoiceStateStore>>().snapshot()
                                {
                                    let valid = snapshot.sync_state == domain::SyncState::Ready
                                        && !snapshot.members.is_empty();
                                    app.state::<overlay::OverlayManager>()
                                        .set_has_valid_data(valid);
                                }
                            });
                        }
                    }
                    voice::VoiceEvent::Activity(_) => {}
                    voice::VoiceEvent::SourceStatus(status) => {
                        let active_source = status.active_source;
                        let app = handle.clone();
                        if let Err(error) = handle.run_on_main_thread(move || {
                            if let Some(tray) = app.try_state::<tray::TrayController>() {
                                tray.sync_active_source(active_source);
                            }
                        }) {
                            tracing::warn!(%error, "调度托盘状态同步失败");
                        }
                    }
                }
            }));
            app.manage(Arc::clone(&voice_store));
            app.manage(sources::mock::MockEngine::new(voice_store));

            let window = app
                .get_webview_window(OVERLAY_VOICE)
                .ok_or("缺少语音悬浮窗配置")?;
            app.state::<overlay::OverlayManager>()
                .initialize_voice_window(window.hwnd()?.0)?;

            let active_source = app
                .state::<Arc<voice::VoiceStateStore>>()
                .source_status()
                .map(|status| status.active_source)
                .unwrap_or_default();
            let tray = tray::TrayController::new(
                app.handle(),
                true,
                initial_voice_visible,
                active_source,
            )?;
            app.manage(tray);
            tracing::info!("应用窗口、多悬浮窗管理器与系统托盘初始化完成");
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == MAIN && matches!(event, WindowEvent::CloseRequested { .. }) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::overlay::overlay_ready,
            commands::overlay::overlay_status,
            commands::overlay::get_overlay_state,
            commands::overlay::set_voice_overlay_locked,
            commands::overlay::lock_voice_overlay,
            commands::overlay::set_voice_overlay_visible,
            commands::overlay::reset_voice_overlay_position,
            commands::overlay::recover_voice_overlay_topmost,
            commands::overlay::set_voice_overlay_content_size,
            commands::config::get_config,
            commands::config::update_config,
            commands::config::save_voice_overlay_position,
            commands::voice::get_voice_snapshot,
            commands::voice::get_source_status,
            commands::mock::get_mock_state,
            commands::mock::start_mock_preset,
            commands::mock::run_mock_script,
            commands::mock::start_mock_random,
            commands::mock::trigger_mock_action,
            commands::mock::stop_mock,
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
                "allow-get-overlay-state",
                "allow-set-voice-overlay-locked",
                "allow-lock-voice-overlay",
                "allow-set-voice-overlay-visible",
                "allow-reset-voice-overlay-position",
                "allow-recover-voice-overlay-topmost",
                "allow-get-config",
                "allow-update-config",
                "allow-save-voice-overlay-position",
                "allow-get-voice-snapshot",
                "allow-get-source-status",
                "allow-get-mock-state",
                "allow-start-mock-preset",
                "allow-run-mock-script",
                "allow-start-mock-random",
                "allow-trigger-mock-action",
                "allow-stop-mock"
            ])
        );
        assert_eq!(
            voice["permissions"],
            json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "allow-overlay-ready",
                "allow-get-overlay-state",
                "allow-lock-voice-overlay",
                "allow-set-voice-overlay-content-size",
                "allow-save-voice-overlay-position",
                "allow-get-voice-snapshot"
            ])
        );
    }
}
