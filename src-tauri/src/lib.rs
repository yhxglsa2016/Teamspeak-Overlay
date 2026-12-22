pub mod domain;
pub mod errors;
pub mod logging;
pub mod overlay;
pub mod platform;
pub mod security;
pub mod sources;
pub mod tray;
pub mod voice;

mod avatar;
mod commands;
mod config;
mod instance;
mod system;
mod window_auth;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use thiserror::Error;
use window_auth::{MAIN, OVERLAY_VOICE};

use crate::sources::{
    coordinator::{ArbiterDeadlineTimer, SourceCoordinator},
    status::PreferredSource,
    ts6::{auth::Ts6AuthConfig, runtime::Ts6Runtime},
};

#[derive(Default)]
struct ShutdownState {
    started: AtomicBool,
    pending_config: Mutex<Option<tokio::sync::oneshot::Sender<ExitConfig>>>,
}

type ExitConfig = Option<config::AppConfigPatch>;
const PREPARE_EXIT_EVENT: &str = "system://prepare-exit";

impl ShutdownState {
    fn begin(&self) -> Option<tokio::sync::oneshot::Receiver<ExitConfig>> {
        if self.started.swap(true, Ordering::AcqRel) {
            return None;
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        *self.pending_config.lock().ok()? = Some(send);
        Some(receive)
    }

    fn draining_config(&self) -> bool {
        self.pending_config
            .lock()
            .is_ok_and(|sender| sender.is_some())
    }
}

fn is_shutting_down(app: &AppHandle) -> bool {
    app.try_state::<ShutdownState>()
        .is_some_and(|state| state.started.load(Ordering::Acquire))
}

fn accept_exit_config(app: &AppHandle, patch: ExitConfig) -> Result<(), String> {
    app.state::<ShutdownState>()
        .pending_config
        .lock()
        .map_err(|_| "退出配置交接暂不可用".to_owned())?
        .take()
        .ok_or_else(|| "当前没有待确认的退出请求".to_owned())?
        .send(patch)
        .map_err(|_| "退出配置交接已超时".to_owned())
}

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

pub(crate) fn apply_exit_config(app: &AppHandle, patch: Option<config::AppConfigPatch>) {
    if let Some(patch) = patch {
        if let Err(error) = app
            .state::<Result<config::ConfigStore, config::ConfigError>>()
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|store| store.apply_patch(patch).map_err(|error| error.to_string()))
        {
            tracing::warn!(%error, "退出前保存设置失败");
        }
    }
}

pub(crate) fn shutdown_app(app: &AppHandle) {
    let state = app.state::<ShutdownState>();
    let Some(pending_config) = state.begin() else {
        return;
    };
    if let Some(system) = app.try_state::<system::SystemIntegration>() {
        system.shutdown();
    }
    if let Err(error) = app.emit_to(MAIN, PREPARE_EXIT_EVENT, ()) {
        tracing::warn!(%error, "无法通知主窗口交接退出配置");
        let _ = accept_exit_config(app, None);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(lyrics) = app.try_state::<Arc<sources::lyrics::LyricsRuntime>>() {
            lyrics.shutdown().await;
        }
        let patch = match tokio::time::timeout(Duration::from_millis(1200), pending_config).await {
            Ok(result) => result.ok().flatten(),
            Err(_) => {
                let _ = accept_exit_config(&app, None);
                tracing::warn!("等待主窗口交接退出配置超时");
                None
            }
        };
        if let Some(bridge) = app
            .try_state::<Option<Arc<config::bridge::BridgeRuntime>>>()
            .as_deref()
            .and_then(Option::as_ref)
        {
            bridge.shutdown().await;
        }
        let runtime_state = app.try_state::<Option<Arc<Ts6Runtime>>>();
        let runtime = runtime_state.as_deref().and_then(Option::as_deref);
        let mock_state = app.try_state::<sources::mock::MockEngine>();
        let timer_state = app.try_state::<Option<ArbiterDeadlineTimer>>();
        let timer = timer_state.as_deref().and_then(Option::as_ref);
        stop_all_background_services(runtime, mock_state.as_deref(), timer).await;

        let handle = app.clone();
        let patch_slot = Arc::new(Mutex::new(patch));
        let main_patch = Arc::clone(&patch_slot);
        let scheduled = app.run_on_main_thread(move || {
            if let Some(overlay) = handle.try_state::<overlay::OverlayManager>() {
                overlay.flush_pending_drag_save();
            }
            platform::windows::overlay_hwnd::for_lyrics(platform::windows::flush_pending_drag_save);
            let patch = main_patch.lock().ok().and_then(|mut slot| slot.take());
            apply_exit_config(&handle, patch);
            logging::shutdown();
            handle.exit(0);
        });
        if let Err(error) = scheduled {
            tracing::warn!(%error, "调度退出操作失败，执行非 UI 收尾后退出");
            let patch = patch_slot.lock().ok().and_then(|mut slot| slot.take());
            apply_exit_config(&app, patch);
            logging::shutdown();
            app.exit(0);
        }
    });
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
    voice::perf::initialize();
    let invoke: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        commands::overlay::overlay_ready,
        commands::overlay::overlay_status,
        commands::overlay::get_overlay_state,
        commands::overlay::set_voice_overlay_locked,
        commands::overlay::lock_voice_overlay,
        commands::overlay::set_voice_overlay_visible,
        commands::overlay::reset_voice_overlay_position,
        commands::overlay::recover_voice_overlay_topmost,
        commands::overlay::set_voice_overlay_content_size,
        commands::lyrics::get_lyrics_overlay_projection,
        commands::lyrics::lyrics_overlay_ready,
        commands::lyrics::save_lyrics_overlay_position,
        commands::lyrics::lock_lyrics_overlay,
        commands::lyrics::set_lyrics_overlay_locked,
        commands::lyrics::set_lyrics_overlay_visible,
        commands::lyrics::reset_lyrics_overlay_position,
        commands::lyrics::get_lyrics_snapshot,
        commands::lyrics::get_lyrics_status,
        commands::lyrics::set_lyrics_credential,
        commands::lyrics::clear_lyrics_credential,
        commands::lyrics::reconnect_lyrics,
        commands::config::get_config,
        commands::config::update_config,
        commands::config::patch_config,
        commands::config::submit_exit_config,
        commands::config::save_voice_overlay_position,
        system::get_system_status,
        system::set_system_setting,
        system::confirm_main_close,
        system::set_hotkey_recording,
        avatar::get_local_avatar,
        commands::voice::get_voice_snapshot,
        commands::voice::get_voice_collection,
        commands::voice::get_voice_group,
        commands::voice::get_voice_connections,
        commands::voice::set_voice_connection_hidden,
        commands::voice::get_source_status,
        voice::perf::record_perf_frame,
        commands::mock::get_mock_state,
        commands::mock::start_mock_preset,
        commands::mock::run_mock_script,
        commands::mock::start_mock_random,
        commands::mock::trigger_mock_action,
        commands::mock::stop_mock,
        commands::ts6::repair_ts6_pairing,
        commands::bridge::set_ts3_bridge_port,
        commands::bridge::open_ts3_plugin_directory,
        commands::logging::open_logs_directory,
        commands::logging::get_diagnostics_info,
        commands::project::open_project_link,
        commands::updates::check_for_updates,
        commands::updates::open_release_page,
    ];
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            instance::activate_existing_main(app);
        }))
        .setup(|app| {
            app.manage(ShutdownState::default());
            app.manage(Arc::new(avatar::AvatarService::default()));

            let config = config::ConfigStore::open_app_data();
            let initial_config = match &config {
                Ok(store) => store.get().unwrap_or_else(|_| config::AppConfig::default()),
                Err(error) => {
                    tracing::error!(%error, "配置存储初始化失败");
                    config::AppConfig::default()
                }
            };
            system::sync_language(app.handle(), initial_config.system.language);
            let config_ready = config.is_ok();
            app.manage(Arc::new(sources::lyrics::LyricsRuntime::new(
                tauri::async_runtime::handle().inner().clone(),
                config_ready
                    .then(security::lyrics::LyricsCredentialStore::open_app_data)
                    .flatten(),
                &initial_config.overlays.lyrics,
            )));
            app.manage(config);
            app.manage(overlay::lyrics::LyricsOverlay::default());
            app.manage(commands::config::ConfigSyncCoordinator::new());
            let initial_source_mode: domain::DataSourceMode =
                initial_config.data_source.mode.into();
            let initial_preferred = match initial_config.data_source.default_preferred {
                config::PreferredSource::Ts6 => PreferredSource::Ts6,
                config::PreferredSource::Ts3 => PreferredSource::Ts3,
            };
            let initial_voice = initial_config.overlays.voice.clone();
            let initial_voice_visible = initial_voice.visible;
            let initial_layout = commands::config::voice_collection_layout(&initial_voice);
            let overlay_manager = overlay::OverlayManager::new(app.handle().clone(), initial_voice);
            app.manage(overlay_manager);

            let handle = app.handle().clone();
            let collection_handle = handle.clone();
            let voice_store = Arc::new(voice::VoiceStateStore::with_collection_publisher(
                move |event| {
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
                            let sources = tray::TraySources::from(status);
                            let app = handle.clone();
                            if let Err(error) = handle.run_on_main_thread(move || {
                                if let Some(tray) = app.try_state::<tray::TrayController>() {
                                    tray.sync_active_source(sources);
                                }
                            }) {
                                tracing::warn!(%error, "调度托盘状态同步失败");
                            }
                        }
                    }
                },
                move |event| {
                    use voice::CollectionVoiceEvent;
                    voice::events::emit_collection(&collection_handle, event);
                    match event {
                        CollectionVoiceEvent::Collection { has_valid_data, .. }
                        | CollectionVoiceEvent::Snapshot { has_valid_data, .. }
                        | CollectionVoiceEvent::Delta { has_valid_data, .. } => {
                            collection_handle
                                .state::<overlay::OverlayManager>()
                                .set_has_valid_data(has_valid_data);
                        }
                        CollectionVoiceEvent::Activity(_)
                        | CollectionVoiceEvent::ConnectionsChanged => {}
                    }
                },
            ));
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
            if let Err(error) = coordinator.apply_voice_config(
                initial_source_mode,
                initial_preferred,
                initial_layout,
            ) {
                tracing::warn!(%error, "初始化语音展示策略失败");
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
                        match Ts6Runtime::spawn_with_mode(
                            Arc::clone(&coordinator),
                            auth_config,
                            key_store,
                            initial_config.data_source.mode.connects_ts6(),
                        ) {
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

            overlay::lyrics::observe(app.handle());

            let sources = app
                .state::<Arc<voice::VoiceStateStore>>()
                .source_status()
                .map(|status| tray::TraySources::from(&status))
                .unwrap_or_default();
            let tray =
                tray::TrayController::new(app.handle(), true, initial_voice_visible, sources)?;
            tray.set_language(initial_config.system.language)?;
            app.manage(tray);
            let bridge_runtime = if config_ready {
                let driver = std::sync::Mutex::new(sources::ts3::runtime::Ts3Runtime::new(
                    Arc::clone(&coordinator),
                    Arc::clone(&app.state::<Arc<avatar::AvatarService>>()),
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
            let main = app.get_webview_window(MAIN).ok_or("缺少主窗口配置")?;
            app.manage(system::SystemIntegration::start(
                &main,
                config_ready.then_some(&initial_config),
            ));
            if initial_config.overlays.lyrics.enabled {
                overlay::lyrics::schedule_config(app.handle());
            }
            let start_in_tray = initial_config.system.auto_start
                && std::env::args_os()
                    .skip(1)
                    .any(|argument| argument == system::LOGIN_ARGUMENT);
            if !start_in_tray {
                main.show()?;
            }
            tracing::info!("应用窗口、多悬浮窗管理器与系统托盘初始化完成");
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != MAIN {
                return;
            }
            let app = window.app_handle();
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    system::on_main_close(window);
                }
                WindowEvent::Focused(false) => system::SystemIntegration::cancel_recording(app),
                _ => {}
            }
        })
        .invoke_handler(move |request| {
            let webview = request.message.webview();
            let app = webview.app_handle();
            if is_shutting_down(app) {
                let can_drain = matches!(
                    request.message.command(),
                    "patch_config" | "get_config" | "submit_exit_config"
                ) && app.state::<ShutdownState>().draining_config();
                if !can_drain {
                    request.resolver.reject("程序正在退出");
                    return true;
                }
            }
            invoke(request)
        })
        .run(tauri::generate_context!())
        .map_err(StartupError::Runtime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn shutdown_cleanup_starts_once_even_if_quit_is_requested_again() {
        let state = ShutdownState::default();
        assert!(!state.draining_config());
        let mut receive = state.begin().unwrap();
        assert!(state.draining_config());
        assert!(state.begin().is_none());
        let sender = state.pending_config.lock().unwrap().take().unwrap();
        sender
            .send(Some(config::AppConfigPatch::default()))
            .unwrap();
        assert_eq!(
            receive.try_recv().unwrap(),
            Some(config::AppConfigPatch::default())
        );
        assert!(!state.draining_config());
    }

    #[test]
    fn nsis_offers_both_ui_languages_with_chinese_fallback() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let nsis = &config["bundle"]["windows"]["nsis"];
        let languages = nsis["languages"].as_array().unwrap();
        assert_eq!(languages[0], "SimpChinese");
        assert!(languages.iter().any(|language| language == "English"));
        assert_eq!(nsis["displayLanguageSelector"], true);
        assert_eq!(nsis["installerHooks"], "windows/release-metadata.nsh");
        let hooks = include_str!("../windows/release-metadata.nsh");
        assert!(hooks
            .lines()
            .any(|line| line.trim() == "!define MUI_LANGDLL_ALWAYSSHOW"));
    }

    #[test]
    fn startup_config_creates_only_main_and_a_hidden_nonactivating_overlay() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["label"], MAIN);
        assert_eq!(windows[0]["visible"], false);
        assert_eq!(windows[0]["width"], 860);
        assert_eq!(windows[0]["height"], 610);
        assert_eq!(windows[0]["resizable"], false);
        assert_eq!(windows[0]["maximizable"], false);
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
                "core:window:allow-available-monitors",
                "allow-overlay-status",
                "allow-get-overlay-state",
                "allow-set-voice-overlay-locked",
                "allow-lock-voice-overlay",
                "allow-set-voice-overlay-visible",
                "allow-reset-voice-overlay-position",
                "allow-recover-voice-overlay-topmost",
                "allow-set-lyrics-overlay-locked",
                "allow-set-lyrics-overlay-visible",
                "allow-reset-lyrics-overlay-position",
                "allow-get-lyrics-snapshot",
                "allow-get-lyrics-status",
                "allow-set-lyrics-credential",
                "allow-clear-lyrics-credential",
                "allow-reconnect-lyrics",
                "allow-get-config",
                "allow-update-config",
                "allow-patch-config",
                "allow-submit-exit-config",
                "allow-save-voice-overlay-position",
                "allow-get-system-status",
                "allow-set-system-setting",
                "allow-confirm-main-close",
                "allow-set-hotkey-recording",
                "allow-get-local-avatar",
                "allow-get-voice-snapshot",
                "allow-get-voice-collection",
                "allow-get-voice-group",
                "allow-get-voice-connections",
                "allow-set-voice-connection-hidden",
                "allow-get-source-status",
                "allow-get-mock-state",
                "allow-start-mock-preset",
                "allow-run-mock-script",
                "allow-start-mock-random",
                "allow-trigger-mock-action",
                "allow-stop-mock",
                "allow-repair-ts6-pairing",
                "allow-set-ts3-bridge-port",
                "allow-open-ts3-plugin-directory",
                "allow-open-logs-directory",
                "allow-get-diagnostics-info",
                "allow-open-project-link",
                "allow-check-for-updates",
                "allow-open-release-page"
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
                "allow-get-local-avatar",
                "allow-get-voice-snapshot",
                "allow-get-voice-collection",
                "allow-get-voice-group",
                "allow-record-perf-frame"
            ])
        );
    }
}
