pub mod domain;
pub mod logging;
pub mod overlay;
pub mod platform;
pub mod security;
pub mod sources;
pub mod tray;
pub mod voice;

mod commands;
mod config;
mod instance;
mod window_auth;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use thiserror::Error;
use window_auth::{MAIN, OVERLAY_VOICE};

use crate::sources::{
    coordinator::{ArbiterDeadlineTimer, SourceCoordinator},
    status::PreferredSource,
    ts6::{auth::Ts6AuthConfig, runtime::Ts6Runtime},
};

#[derive(Default)]
struct ShutdownState(AtomicBool);

#[cfg(test)]
pub(crate) async fn stop_background_services(
    runtime: Option<&Ts6Runtime>,
    mock_engine: Option<&sources::mock::MockEngine>,
) {
    stop_all_background_services(runtime, mock_engine, None).await;
}

pub(crate) async fn stop_all_background_services(
    runtime: Option<&Ts6Runtime>,
    mock_engine: Option<&sources::mock::MockEngine>,
    arbiter_timer: Option<&ArbiterDeadlineTimer>,
) {
    if let Some(timer) = arbiter_timer {
        timer.shutdown().await;
    }
    if let Some(runtime) = runtime {
        runtime.shutdown().await;
    }
    if let Some(engine) = mock_engine {
        if let Err(error) = engine.stop() {
            tracing::warn!(%error, "退出前停止 Mock 模拟失败");
        }
    }
}

pub(crate) fn shutdown_app(app: &AppHandle) {
    if let Some(state) = app.try_state::<ShutdownState>() {
        if state.0.swap(true, Ordering::AcqRel) {
            return;
        }
    }
    if let Some(overlay) = app.try_state::<overlay::OverlayManager>() {
        overlay.flush_pending_drag_save();
    }
    let runtime_state = app.try_state::<Option<Arc<Ts6Runtime>>>();
    let runtime = runtime_state.as_deref().and_then(Option::as_deref);
    let mock_state = app.try_state::<sources::mock::MockEngine>();
    let timer_state = app.try_state::<Option<ArbiterDeadlineTimer>>();
    let timer = timer_state.as_deref().and_then(Option::as_ref);
    let bridge_runtime = app
        .try_state::<Option<Arc<config::bridge::BridgeRuntime>>>()
        .and_then(|state| (*state).clone());
    tauri::async_runtime::block_on(async {
        stop_all_background_services(runtime, mock_state.as_deref(), timer).await;
        if let Some(bridge) = bridge_runtime {
            bridge.shutdown().await;
        }
    });
    app.exit(0);
}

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
            app.manage(ShutdownState::default());

            let config = config::ConfigStore::open_app_data();
            let initial_config = match &config {
                Ok(store) => store.get().unwrap_or_else(|_| config::AppConfig::default()),
                Err(error) => {
                    tracing::error!(%error, "配置存储初始化失败");
                    config::AppConfig::default()
                }
            };
            let config_ready = config.is_ok();
            app.manage(config);
            app.manage(commands::config::ConfigSyncCoordinator::new());
            let initial_source_mode: domain::DataSourceMode =
                initial_config.data_source.mode.into();
            let initial_preferred = match initial_config.data_source.default_preferred {
                config::PreferredSource::Ts6 => PreferredSource::Ts6,
                config::PreferredSource::Ts3 => PreferredSource::Ts3,
            };
            let initial_voice = initial_config.overlays.voice.clone();
            let initial_voice_visible = initial_voice.visible;
            let overlay_manager = overlay::OverlayManager::new(app.handle().clone(), initial_voice);
            app.manage(overlay_manager);

            let handle = app.handle().clone();
            let voice_store = Arc::new(voice::VoiceStateStore::new(move |event| {
                // Store 在持锁时调用此闭包。主线程调度可能内联执行，回调只使用事件载荷。
                voice::events::emit(&handle, event);
                match event {
                    voice::VoiceEvent::Snapshot { has_valid_data, .. }
                    | voice::VoiceEvent::Delta { has_valid_data, .. } => {
                        handle
                            .state::<overlay::OverlayManager>()
                            .set_has_valid_data(has_valid_data);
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
            if let Err(error) = voice_store.set_source_mode(initial_source_mode) {
                tracing::warn!(%error, "初始化数据源模式到语音状态存储失败");
            }
            let coordinator = Arc::new(SourceCoordinator::with_options(
                Arc::clone(&voice_store),
                initial_source_mode,
                initial_preferred,
            ));
            if let Err(error) = coordinator.initialize() {
                tracing::warn!(%error, "初始化多源仲裁器失败");
            }
            app.manage(Arc::clone(&coordinator));
            app.manage(Arc::clone(&voice_store));

            let arbiter_timer: Option<ArbiterDeadlineTimer> = {
                let async_handle = tauri::async_runtime::handle();
                let tokio_handle = async_handle.inner().clone();
                let _entered = tokio_handle.enter();
                match coordinator.spawn_deadline_timer() {
                    Ok(timer) => Some(timer),
                    Err(error) => {
                        tracing::warn!(%error, "启动多源仲裁到期重算计时器失败");
                        None
                    }
                }
            };
            app.manage(arbiter_timer);

            let ts6_runtime: Option<Arc<Ts6Runtime>> =
                match crate::security::Ts6ApiKeyStore::open_app_data() {
                    Ok(key_store) => {
                        let async_handle = tauri::async_runtime::handle();
                        let tokio_handle = async_handle.inner().clone();
                        let _entered = tokio_handle.enter();
                        let auth_config = Ts6AuthConfig {
                            port: initial_config.data_source.ts6_port,
                            ..Default::default()
                        };
                        match Ts6Runtime::spawn(Arc::clone(&coordinator), auth_config, key_store) {
                            Ok(runtime) => Some(Arc::new(runtime)),
                            Err(error) => {
                                tracing::warn!(%error, "TS6 运行时适配器启动失败");
                                None
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "打开 TS6 授权密钥存储失败，跳过 TS6 自动连接");
                        None
                    }
                };
            app.manage(ts6_runtime);

            let mock_event_handle = app.handle().clone();
            app.manage(
                sources::mock::MockEngine::with_coordinator_and_state_callback(
                    Arc::clone(&coordinator),
                    move |state| {
                        if let Err(error) =
                            mock_event_handle.emit_to(MAIN, sources::mock::MOCK_STATE_EVENT, &state)
                        {
                            tracing::warn!(%error, "推送 Mock 状态事件失败");
                        }
                    },
                ),
            );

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
            let bridge_runtime = if config_ready {
                let driver = std::sync::Mutex::new(sources::ts3::runtime::Ts3Runtime::new(
                    Arc::clone(&coordinator),
                ));
                let bridge = config::bridge::BridgeRuntime::for_app_data(move |event| {
                    if let Ok(mut driver) = driver.lock() {
                        driver.consume(event);
                    }
                });
                match bridge {
                    Ok(mut runtime) => {
                        let async_handle = tauri::async_runtime::handle();
                        let _entered = async_handle.inner().enter();
                        if let Err(error) = runtime.start(&initial_config) {
                            tracing::warn!(%error, "TS3 Bridge 初始化失败");
                            let _ = coordinator.update_ts3_status(domain::Ts3Status {
                                port: Some(initial_config.data_source.ts3_bridge_port),
                                last_error: Some(error.to_string()),
                                ..domain::Ts3Status::default()
                            });
                        }
                        Some(Arc::new(runtime))
                    }
                    Err(error) => {
                        let _ = coordinator.update_ts3_status(domain::Ts3Status {
                            last_error: Some(error.to_string()),
                            ..domain::Ts3Status::default()
                        });
                        None
                    }
                }
            } else {
                let _ = coordinator.update_ts3_status(domain::Ts3Status {
                    last_error: Some("配置存储不可用，无法启动 TS3 Bridge".into()),
                    ..domain::Ts3Status::default()
                });
                None
            };
            app.manage(bridge_runtime);
            tracing::info!("应用窗口、多悬浮窗管理器与系统托盘初始化完成");
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == MAIN && matches!(event, WindowEvent::CloseRequested { .. }) {
                shutdown_app(window.app_handle());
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
            commands::config::patch_config,
            commands::config::save_voice_overlay_position,
            commands::voice::get_voice_snapshot,
            commands::voice::get_source_status,
            commands::mock::get_mock_state,
            commands::mock::start_mock_preset,
            commands::mock::run_mock_script,
            commands::mock::start_mock_random,
            commands::mock::trigger_mock_action,
            commands::mock::stop_mock,
            commands::ts6::repair_ts6_pairing,
            commands::bridge::set_ts3_bridge_port,
            commands::bridge::open_ts3_plugin_directory,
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
                "allow-patch-config",
                "allow-save-voice-overlay-position",
                "allow-get-voice-snapshot",
                "allow-get-source-status",
                "allow-get-mock-state",
                "allow-start-mock-preset",
                "allow-run-mock-script",
                "allow-start-mock-random",
                "allow-trigger-mock-action",
                "allow-stop-mock",
                "allow-repair-ts6-pairing",
                "allow-set-ts3-bridge-port",
                "allow-open-ts3-plugin-directory"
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
