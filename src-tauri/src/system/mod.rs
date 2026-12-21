mod autostart;
mod hotkeys;
mod windows_hotkeys;

use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::{
    config::{AppConfig, ConfigError, ConfigStore, ControlMode, Language, SystemConfig},
    tray,
    window_auth::{WindowAccessDenied, WindowRole, MAIN, OVERLAY_LYRICS, OVERLAY_VOICE},
};

use autostart::WindowsAutostart;
use hotkeys::{Action, Bindings, Hotkeys};
use windows_hotkeys::WindowsHotkeys;

pub(crate) use autostart::LOGIN_ARGUMENT;

type ConfigState = Result<ConfigStore, ConfigError>;
const RECORDING_EVENT: &str = "system://hotkey-recording";
const STATUS_EVENT: &str = "system://status";
const CLOSE_PROMPT_EVENT: &str = "system://close-prompt";

pub(crate) fn window_title(label: &str, language: Language) -> &'static str {
    match (label, language) {
        (MAIN, Language::English) => "TeamSpeak Overlay Settings",
        (MAIN, Language::Chinese) => "TeamSpeak 悬浮窗设置",
        (OVERLAY_VOICE, Language::English) => "Voice overlay",
        (OVERLAY_VOICE, Language::Chinese) => "语音悬浮窗",
        (OVERLAY_LYRICS, Language::English) => "Lyrics overlay",
        (OVERLAY_LYRICS, Language::Chinese) => "歌词悬浮窗",
        _ => "TeamSpeak Overlay",
    }
}

pub(crate) fn sync_language(app: &AppHandle, language: Language) {
    crate::errors::set_language(language);
    for label in [MAIN, OVERLAY_VOICE, OVERLAY_LYRICS] {
        if let Some(window) = app.get_webview_window(label) {
            if let Err(error) = window.set_title(window_title(label, language)) {
                tracing::warn!(%error, "更新窗口标题失败");
            }
        }
    }
}

pub(crate) struct SystemIntegration(Mutex<Runtime>);

struct Runtime {
    mode: ControlMode,
    hotkeys: Result<Hotkeys<WindowsHotkeys>, String>,
    recording: Recording,
    autostart_error: Option<String>,
    hotkey_error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemStatus {
    config: SystemConfig,
    autostart_error: Option<String>,
    hotkey_error: Option<String>,
    recording_session: Option<u32>,
}

#[derive(Deserialize)]
#[serde(
    tag = "setting",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SystemChange {
    AutoStart(bool),
    Language(Language),
    AutoCheckUpdates(bool),
    MinimizeToTrayOnClose(bool),
    HotkeyEnabled(bool),
    ToggleLockHotkey(Option<String>),
    ToggleVisibilityHotkey(Option<String>),
    ToggleLyricsLockHotkey(Option<String>),
    ToggleLyricsVisibilityHotkey(Option<String>),
}

#[derive(Clone, Serialize)]
struct RecordingEvent {
    session: u32,
    shortcut: Option<String>,
}

#[derive(Default)]
struct Recording {
    latest: u32,
    active: Option<u32>,
}

impl Recording {
    fn start(&mut self, session: u32) -> Result<(), String> {
        if session <= self.latest {
            return Err("该快捷键录制已取消，请重新开始录制".into());
        }
        self.latest = session;
        self.active = Some(session);
        Ok(())
    }

    fn stop(&mut self, session: u32) {
        if session >= self.latest {
            self.latest = session;
            self.active = None;
        }
    }

    fn capture(&mut self, send: impl FnOnce(u32) -> bool) -> bool {
        let Some(session) = self.active else {
            return false;
        };
        if !send(session) {
            self.stop(session);
        }
        // Even if delivery fails, consume the key intended for recording.
        true
    }
}

fn format_binding(value: Option<String>) -> Result<Option<String>, String> {
    value
        .map(|value| value.parse::<hotkeys::Hotkey>().map(|key| key.to_string()))
        .transpose()
        .map_err(str::to_owned)
}

impl SystemIntegration {
    pub(crate) fn start(window: &WebviewWindow, config: Option<&AppConfig>) -> Self {
        let mut runtime = Runtime {
            mode: ControlMode::VoiceOnly,
            hotkeys: WindowsHotkeys::attach(window).map(Hotkeys::new),
            recording: Recording::default(),
            autostart_error: None,
            hotkey_error: None,
        };
        if let Some(config) = config {
            runtime.autostart_error = autostart::desired(config.system.auto_start)
                .and_then(|desired| autostart::apply(&mut WindowsAutostart, desired, || Ok(())))
                .err();
            runtime.reconcile(config);
        }
        for error in [&runtime.autostart_error, &runtime.hotkey_error]
            .into_iter()
            .flatten()
        {
            tracing::warn!(%error, "同步系统设置失败");
        }
        Self(Mutex::new(runtime))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Runtime>, String> {
        self.0.lock().map_err(|_| "系统设置暂不可用".to_owned())
    }

    // RegisterHotKey 与注销均在窗口所属线程执行。
    pub(crate) fn sync_mode(app: &AppHandle) {
        let Some(system) = app.try_state::<Self>() else {
            return;
        };
        let Ok(mut runtime) = system.lock() else {
            return;
        };
        let store = app.state::<ConfigState>();
        let Some(config) = store.as_ref().ok().and_then(|store| store.get().ok()) else {
            return;
        };
        if runtime.mode == ControlMode::from(&config.overlays.lyrics) {
            return;
        }
        runtime.reconcile(&config);
        let status = runtime.status(config.system);
        drop(runtime);
        if let Err(error) = app.emit_to(MAIN, STATUS_EVENT, status) {
            tracing::warn!(%error,"推送快捷键状态失败");
        }
    }

    pub(crate) fn shutdown(&self) {
        if let Ok(mut runtime) = self.lock() {
            runtime.recording.active = None;
            if let Ok(hotkeys) = &mut runtime.hotkeys {
                if let Err(error) = hotkeys.shutdown() {
                    tracing::warn!(%error, "退出前释放快捷键失败");
                }
            }
        }
    }

    pub(crate) fn cancel_recording(app: &AppHandle) {
        if let Some(session) = app
            .try_state::<Self>()
            .and_then(|system| system.lock().ok()?.recording.active.take())
        {
            emit_recording(app, session, None);
        }
    }
}

impl Runtime {
    fn reconcile(&mut self, config: &AppConfig) {
        self.mode = ControlMode::from(&config.overlays.lyrics);
        self.hotkey_error = Bindings::parse(&config.system, self.mode)
            .and_then(|wanted| match &mut self.hotkeys {
                Ok(keys) => keys.reconcile(wanted),
                Err(error) if wanted != Bindings::default() => Err(error.clone()),
                Err(_) => Ok(()),
            })
            .err();
    }

    fn apply_hotkeys(
        &mut self,
        previous: Bindings,
        wanted: Bindings,
        save: impl FnOnce() -> Result<(), String>,
        restore_config: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        match &mut self.hotkeys {
            Ok(hotkeys) => hotkeys.edit(previous, wanted, save, restore_config),
            Err(error) if wanted != Bindings::default() => Err(error.clone()),
            Err(_) => save().map(|()| None),
        }
    }

    fn status(&self, mut config: SystemConfig) -> SystemStatus {
        let mut hotkey_error = self.hotkey_error.clone();
        if let Ok(hotkeys) = &self.hotkeys {
            if let Some(error) = hotkeys.recovery_error() {
                hotkeys.show_active_bindings(&mut config);
                hotkey_error = Some(error.to_owned());
            }
        }
        SystemStatus {
            config,
            autostart_error: self.autostart_error.clone(),
            hotkey_error,
            recording_session: self.recording.active,
        }
    }

    fn change(
        &mut self,
        store: &ConfigStore,
        change: SystemChange,
    ) -> Result<SystemStatus, String> {
        let current = store.get().map_err(|error| error.to_string())?;
        let mode = ControlMode::from(&current.overlays.lyrics);
        let mut config = current.system;
        let previous = config.clone();
        let save = |config: &SystemConfig| {
            store
                .save_system(config.clone())
                .map_err(|error| error.to_string())
        };
        let disabling_hotkeys = matches!(change, SystemChange::HotkeyEnabled(false));
        match change {
            SystemChange::AutoStart(value) => {
                config.auto_start = value;
                autostart::apply(&mut WindowsAutostart, autostart::desired(value)?, || {
                    save(&config)
                })?;
                self.autostart_error = None;
                return Ok(self.status(config));
            }
            SystemChange::MinimizeToTrayOnClose(value) => {
                config.minimize_to_tray_on_close = value;
                config.close_behavior_remembered = true;
                save(&config)?;
                return Ok(self.status(config));
            }
            SystemChange::Language(value) => {
                config.language = value;
                save(&config)?;
                return Ok(self.status(config));
            }
            SystemChange::AutoCheckUpdates(value) => {
                config.auto_check_updates = value;
                save(&config)?;
                return Ok(self.status(config));
            }
            SystemChange::HotkeyEnabled(value) => config.hotkey_enabled = value,
            SystemChange::ToggleLockHotkey(value) => {
                config.toggle_lock_hotkey = format_binding(value)?;
            }
            SystemChange::ToggleLyricsLockHotkey(value) => {
                config.toggle_lyrics_lock_hotkey = format_binding(value)?;
            }
            SystemChange::ToggleLyricsVisibilityHotkey(value) => {
                config.toggle_lyrics_visibility_hotkey = format_binding(value)?;
            }
            SystemChange::ToggleVisibilityHotkey(value) => {
                config.toggle_visibility_hotkey = format_binding(value)?;
            }
        }
        let wanted = if disabling_hotkeys {
            Bindings::default()
        } else {
            Bindings::parse(&config, mode)?
        };
        let old = Bindings::parse(&previous, self.mode).unwrap_or_default();
        self.hotkey_error =
            self.apply_hotkeys(old, wanted, || save(&config), || save(&previous))?;
        self.mode = mode;
        Ok(self.status(config))
    }
}

fn emit_recording(app: &AppHandle, session: u32, shortcut: Option<String>) -> bool {
    if app.get_webview_window(MAIN).is_none() {
        return false;
    }
    if let Err(error) = app.emit_to(MAIN, RECORDING_EVENT, RecordingEvent { session, shortcut }) {
        tracing::warn!(%error, "发送快捷键录制状态失败");
        return false;
    }
    true
}

fn handle_hotkey(app: &AppHandle, id: i32) -> bool {
    let Some(system) = app.try_state::<SystemIntegration>() else {
        return false;
    };
    let Ok(mut runtime) = system.lock() else {
        return false;
    };
    let Some((action, key)) = runtime
        .hotkeys
        .as_ref()
        .ok()
        .and_then(|hotkeys| hotkeys.action(id))
    else {
        return false;
    };
    let captured = runtime
        .recording
        .capture(|session| emit_recording(app, session, Some(key.to_string())));
    drop(runtime);
    if !captured {
        let result = match action {
            Action::ToggleLock => tray::toggle_overlay_lock(app),
            Action::ToggleVisibility => tray::toggle_overlay_visibility(app),
            Action::LyricsLock => crate::overlay::lyrics::toggle_independent_lock(app),
            Action::LyricsVisibility => crate::overlay::lyrics::toggle_visibility(app),
        };
        if let Err(error) = result {
            tracing::warn!(%error, "快捷键操作悬浮窗失败");
        }
    }
    true
}

fn require_system_access(label: &str) -> Result<(), WindowAccessDenied> {
    WindowRole::Main.require(label)
}

async fn on_ui<T: Send + 'static>(
    app: AppHandle,
    apply: impl FnOnce(&AppHandle, &mut Runtime) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let result = if crate::is_shutting_down(&handle) {
            Err("程序正在退出".into())
        } else {
            let system = handle.state::<SystemIntegration>();
            system
                .lock()
                .and_then(|mut runtime| apply(&handle, &mut runtime))
        };
        let _ = send.send(result);
    })
    .map_err(|_| "无法调度系统设置操作")?;
    receive.await.map_err(|_| "系统设置操作已取消")?
}

#[tauri::command]
pub(crate) fn get_system_status(window: WebviewWindow) -> Result<SystemStatus, String> {
    require_system_access(window.label())?;
    let system = window.state::<SystemIntegration>();
    let runtime = system.lock()?;
    let store = window.state::<ConfigState>();
    let config = store
        .as_ref()
        .map_err(ToString::to_string)?
        .get()
        .map_err(|error| error.to_string())?;
    Ok(runtime.status(config.system))
}

#[tauri::command]
pub(crate) async fn set_system_setting(
    window: WebviewWindow,
    change: SystemChange,
) -> Result<SystemStatus, String> {
    require_system_access(window.label())?;
    on_ui(window.app_handle().clone(), move |app, runtime| {
        let store = app.state::<ConfigState>();
        let language_changed = matches!(change, SystemChange::Language(_));
        let status = runtime
            .change(store.as_ref().map_err(ToString::to_string)?, change)
            .map_err(crate::errors::command_error)?;
        if language_changed {
            sync_language(app, status.config.language);
            if let Err(error) = app
                .state::<tray::TrayController>()
                .set_language(status.config.language)
            {
                tracing::warn!(%error, "更新托盘语言失败");
            }
        }
        if let Err(error) = app.emit_to(MAIN, STATUS_EVENT, &status) {
            tracing::warn!(%error, "推送系统设置状态失败");
        }
        Ok(status)
    })
    .await
}

pub(crate) fn on_main_close(window: &tauri::Window) {
    let app = window.app_handle();
    SystemIntegration::cancel_recording(app);
    if crate::is_shutting_down(app) {
        return;
    }

    let config = app
        .state::<ConfigState>()
        .as_ref()
        .ok()
        .and_then(|store| store.get().ok());
    match config.map(|config| config.system) {
        Some(config) if config.close_behavior_remembered => {
            tray::on_main_close(
                config.minimize_to_tray_on_close,
                || window.hide(),
                || crate::shutdown_app(app),
            );
        }
        _ => {
            if let Err(error) = app.emit_to(MAIN, CLOSE_PROMPT_EVENT, ()) {
                tracing::warn!(%error, "发送主窗口关闭询问失败");
            }
        }
    }
}

#[tauri::command]
pub(crate) async fn confirm_main_close(
    window: WebviewWindow,
    minimize_to_tray: bool,
    remember: bool,
) -> Result<(), String> {
    require_system_access(window.label())?;
    let main = window.clone();
    on_ui(window.app_handle().clone(), move |app, runtime| {
        if remember {
            let store = app.state::<ConfigState>();
            let status = runtime.change(
                store.as_ref().map_err(ToString::to_string)?,
                SystemChange::MinimizeToTrayOnClose(minimize_to_tray),
            )?;
            if let Err(error) = app.emit_to(MAIN, STATUS_EVENT, &status) {
                tracing::warn!(%error, "推送系统设置状态失败");
            }
        }
        if minimize_to_tray {
            main.hide()
                .map_err(|_| "无法将主窗口最小化到托盘".to_owned())?;
        }
        Ok(())
    })
    .await?;
    // Start shutdown after the main-thread callback has released the system lock.
    if !minimize_to_tray {
        let app = window.app_handle().clone();
        window
            .run_on_main_thread(move || crate::shutdown_app(&app))
            .map_err(|_| "无法调度退出操作".to_owned())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn set_hotkey_recording(
    window: WebviewWindow,
    session: u32,
    active: bool,
) -> Result<(), String> {
    require_system_access(window.label())?;
    on_ui(window.app_handle().clone(), move |app, runtime| {
        if active {
            let main = app.get_webview_window(MAIN).ok_or("设置窗口不可用")?;
            if !main.is_focused().map_err(|_| "无法确认设置窗口焦点")? {
                return Err("请在设置窗口获得焦点后录制快捷键".into());
            }
            runtime.recording.start(session)?;
        } else {
            runtime.recording.stop(session);
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cancellation_before_start_rejects_that_session_and_older_ones() {
        let mut recording = Recording::default();
        recording.stop(2);
        assert!(recording.start(1).is_err());
        assert!(recording.start(2).is_err());
        recording.start(3).unwrap();
        recording.stop(2);
        assert_eq!(recording.active, Some(3));
        recording.stop(3);
        assert!(recording.start(3).is_err());
        assert_eq!(recording.active, None);
    }

    #[test]
    fn focus_loss_or_failed_delivery_consumes_the_session_and_restores_hotkey_dispatch() {
        let mut runtime = Runtime {
            mode: ControlMode::VoiceOnly,
            hotkeys: Err("测试环境".into()),
            recording: Recording::default(),
            autostart_error: None,
            hotkey_error: None,
        };
        runtime.recording.start(1).unwrap();
        assert_eq!(runtime.recording.active.take(), Some(1));
        assert!(runtime.recording.start(1).is_err());
        runtime.recording.start(2).unwrap();
        let config = crate::config::AppConfig::default().system;
        let status = serde_json::to_value(runtime.status(config.clone())).unwrap();
        assert_eq!(status.get("recordingSession"), Some(&json!(2)));
        assert!(runtime.recording.capture(|session| {
            assert_eq!(session, 2);
            false
        }));
        let status = serde_json::to_value(runtime.status(config)).unwrap();
        assert_eq!(status.get("recordingSession"), Some(&json!(null)));
        assert!(runtime.recording.start(2).is_err());
        assert!(!runtime
            .recording
            .capture(|_| panic!("快捷键应恢复正常派发")));
    }

    #[test]
    fn system_commands_reject_overlay_and_unknown_windows() {
        assert_eq!(require_system_access(MAIN), Ok(()));
        for label in [
            crate::window_auth::OVERLAY_VOICE,
            "overlay-lyrics",
            "",
            "Main",
        ] {
            assert_eq!(require_system_access(label), Err(WindowAccessDenied));
        }
    }

    #[test]
    fn only_known_system_settings_are_accepted() {
        assert!(matches!(
            serde_json::from_value::<SystemChange>(
                json!({"setting": "toggleVisibilityHotkey", "value": null})
            )
            .unwrap(),
            SystemChange::ToggleVisibilityHotkey(None)
        ));
        for change in [
            json!({"setting": "locked", "value": false}),
            json!({"setting": "hotkeyEnabled", "value": null}),
            json!({"setting": "autoStart", "value": true, "apiKey": "forbidden"}),
        ] {
            assert!(serde_json::from_value::<SystemChange>(change).is_err());
        }
    }
}
