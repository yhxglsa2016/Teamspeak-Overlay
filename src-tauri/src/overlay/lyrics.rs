use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{
    ipc::Channel, AppHandle, Emitter, EventTarget, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::{
    config::{
        ConfigError, ConfigStore, ControlMode, LyricsDisplayMode, LyricsOverlayConfig,
        VoiceOverlayPosition,
    },
    platform::windows::{enumerate_monitors, overlay_hwnd as native, WindowCallbacks},
    sources::lyrics::{LyricsRuntime, Snapshot},
    window_auth::{MAIN, OVERLAY_LYRICS},
};

use super::{
    layout::{
        logical_to_physical, owner_monitor_for_rect, physical_to_logical, primary_monitor,
        LogicalSize, MonitorInfo, PhysicalRect,
    },
    registry::{OverlayId, OverlayRegistry},
};

type ConfigState = Result<ConfigStore, ConfigError>;

#[derive(Default)]
pub(crate) struct LyricsOverlay(Mutex<Runtime>);

struct Runtime {
    locked: bool,
    protectively_hidden: bool,
    voice_locked: bool,
    updates: Option<Channel<LyricsEvent>>,
    native_ready: bool,
    creating: bool,
    mode: ControlMode,
    location: Option<LyricsLocation>,
    status: Option<crate::commands::lyrics::LyricsStatus>,
    projection: Option<Projection>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            locked: true,
            protectively_hidden: false,
            voice_locked: true,
            updates: None,
            native_ready: false,
            creating: false,
            mode: ControlMode::VoiceOnly,
            location: None,
            status: None,
            projection: None,
        }
    }
}

impl Runtime {
    fn follow_voice(&mut self, locked: bool, mode: ControlMode) -> bool {
        self.voice_locked = locked;
        if mode == ControlMode::Linked {
            locked
        } else {
            self.locked
        }
    }
}

#[derive(Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Projection {
    visible: bool,
    locked: bool,
    primary: Option<String>,
    secondary: Option<String>,
    display_mode: LyricsDisplayMode,
    font_size: u8,
    primary_color: String,
    secondary_color: String,
    outline_strength: u8,
    opacity: f64,
    max_width: u16,
}

#[derive(Serialize)]
#[serde(tag = "event", content = "payload")]
pub(crate) enum LyricsEvent {
    #[serde(rename = "lyrics-update")]
    Update(Projection),
}

impl Projection {
    fn new(config: &LyricsOverlayConfig, snapshot: Snapshot, locked: bool) -> Self {
        let visible = config.enabled && config.visible && (!locked || snapshot.visible);
        let (primary, secondary) = match (visible, locked) {
            (true, false) => (
                Some("示例歌词 · 跟随音乐的节奏".into()),
                Some("拖动窗口调整歌词位置".into()),
            ),
            (true, true) => (snapshot.primary, snapshot.secondary),
            (false, _) => (None, None),
        };
        Self {
            visible,
            locked,
            primary,
            secondary,
            display_mode: config.display_mode,
            font_size: config.font_size,
            primary_color: config.primary_color.clone(),
            secondary_color: config.secondary_color.clone(),
            outline_strength: config.outline_strength,
            opacity: config.opacity,
            max_width: config.max_width,
        }
    }
}

fn store(app: &AppHandle) -> Result<tauri::State<'_, ConfigState>, String> {
    let state = app.state::<ConfigState>();
    state.as_ref().as_ref().map_err(|error| error.to_string())?;
    Ok(state)
}

fn config(app: &AppHandle) -> Result<LyricsOverlayConfig, String> {
    let state = store(app)?;
    state
        .as_ref()
        .as_ref()
        .map_err(ToString::to_string)?
        .get()
        .map(|config| config.overlays.lyrics)
        .map_err(|error| error.to_string())
}

fn save(app: &AppHandle, change: impl FnOnce(&mut LyricsOverlayConfig)) -> Result<(), String> {
    let state = store(app)?;
    state
        .as_ref()
        .as_ref()
        .map_err(ToString::to_string)?
        .save_lyrics_window(change)
        .map_err(|error| error.to_string())
}

fn placement(
    config: &LyricsOverlayConfig,
    monitor: &MonitorInfo,
    position: Option<(i32, i32)>,
) -> PhysicalRect {
    let work = monitor.work_area;
    let dpi = monitor.effective_dpi();
    // Reserve the same header and row slots in locked and edit modes.
    let width = logical_to_physical(f64::from(config.max_width), dpi).clamp(1, work.width().max(1));
    let height = logical_to_physical(38.0 + 2.0 * (f64::from(config.font_size) * 1.3 + 4.0), dpi)
        .clamp(1, work.height().max(1));
    let (x, y) = position.unwrap_or_else(|| {
        (
            work.left + (work.width() - width) / 2,
            work.bottom - height - logical_to_physical(48.0, dpi),
        )
    });
    PhysicalRect {
        x: x.clamp(work.left, (work.right - width).max(work.left)),
        y: y.clamp(work.top, (work.bottom - height).max(work.top)),
        width,
        height,
    }
}

fn reflow_bounds(
    config: &LyricsOverlayConfig,
    monitor: &MonitorInfo,
    has_saved_monitor: bool,
) -> PhysicalRect {
    let dpi = monitor.effective_dpi();
    let saved = (has_saved_monitor
        || (config.monitor_id.is_none() && (config.x, config.y) != (24, 320)))
        .then(|| {
            (
                monitor
                    .work_area
                    .left
                    .saturating_add(logical_to_physical(f64::from(config.x), dpi)),
                monitor
                    .work_area
                    .top
                    .saturating_add(logical_to_physical(f64::from(config.y), dpi)),
            )
        });
    placement(config, monitor, saved)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LyricsLocation {
    ready: bool,
    locked: bool,
    physical_x: i32,
    physical_y: i32,
    width: i32,
    height: i32,
    dpi: u32,
    drag_moves: u32,
    display_changes: u32,
}

pub(crate) fn settings_status(
    app: &AppHandle,
    snapshot: &Snapshot,
) -> crate::commands::lyrics::LyricsStatus {
    let location = app.state::<LyricsOverlay>().state().location;
    crate::commands::lyrics::LyricsStatus::from_snapshot(
        snapshot,
        config(app).is_ok_and(|c| c.visible),
        location,
    )
}

fn notify_settings(app: &AppHandle) {
    let status = settings_status(app, &app.state::<Arc<LyricsRuntime>>().snapshot());
    let changed = app
        .state::<LyricsOverlay>()
        .state()
        .status
        .replace(status.clone())
        .is_none_or(|previous| previous != status);
    if changed {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN),
            "lyrics-status-changed",
            status,
        );
    }
}

// 仅在窗口线程读取 HWND。机器人播放进度更新复用缓存，不触发窗口查询。
fn refresh_location(app: &AppHandle) {
    let manager = app.state::<LyricsOverlay>();
    if !manager.state().native_ready {
        return;
    }
    let location = native::for_lyrics(native::snapshot)
        .ok()
        .map(|window| LyricsLocation {
            ready: window.ready,
            locked: window.locked,
            physical_x: window.x,
            physical_y: window.y,
            width: window.width,
            height: window.height,
            dpi: window.dpi,
            drag_moves: window.drag_moves,
            display_changes: window.recoveries.display,
        });
    manager.state().location = location;
    notify_settings(app);
}

fn reflow(app: &AppHandle) -> Result<(), String> {
    let config = config(app)?;
    let monitors = enumerate_monitors();
    let target = config
        .monitor_id
        .as_ref()
        .and_then(|id| monitors.iter().find(|m| &m.id == id));
    let Some(monitor) = target.or_else(|| primary_monitor(&monitors)) else {
        return Ok(());
    };
    let bounds = reflow_bounds(&config, monitor, target.is_some());
    native::for_lyrics(|| {
        if native::has_pending_drag() {
            return Ok(());
        }
        let current = native::snapshot()?;
        if (current.x, current.y, current.width, current.height)
            == (bounds.x, bounds.y, bounds.width, bounds.height)
        {
            return Ok(());
        }
        native::set_bounds(bounds)
    })?;
    refresh_location(app);
    Ok(())
}

fn commit_drag(app: &AppHandle, rect: PhysicalRect) -> Result<(), String> {
    let config = config(app)?;
    let monitors = enumerate_monitors();
    let Some(monitor) =
        owner_monitor_for_rect(rect, &monitors).or_else(|| primary_monitor(&monitors))
    else {
        return Ok(());
    };
    let rect = placement(&config, monitor, Some((rect.x, rect.y)));
    let dpi = monitor.effective_dpi();
    let position = VoiceOverlayPosition {
        x: physical_to_logical(rect.x - monitor.work_area.left, dpi),
        y: physical_to_logical(rect.y - monitor.work_area.top, dpi),
        monitor_id: Some(monitor.id.clone()),
    };
    save_position(app, position)
}

pub(crate) fn save_position(app: &AppHandle, position: VoiceOverlayPosition) -> Result<(), String> {
    let manager = app.state::<LyricsOverlay>();
    let config = config(app)?;
    if manager.state().locked || !config.enabled || !config.visible {
        return Err("仅在歌词悬浮窗编辑时可保存位置".into());
    }
    let monitors = enumerate_monitors();
    let monitor = monitors
        .iter()
        .find(|m| Some(&m.id) == position.monitor_id.as_ref())
        .ok_or("歌词悬浮窗显示器无效")?;
    let dpi = monitor.effective_dpi();
    if position.x < 0
        || position.y < 0
        || position.x > physical_to_logical(monitor.work_area.width(), dpi)
        || position.y > physical_to_logical(monitor.work_area.height(), dpi)
    {
        return Err("歌词悬浮窗位置超出工作区".into());
    }
    save(app, |config| {
        config.x = position.x;
        config.y = position.y;
        config.monitor_id = position.monitor_id;
    })?;
    reflow(app)
}

fn log_result(result: Result<(), String>) {
    if let Err(error) = result {
        tracing::warn!(%error, "同步歌词悬浮窗失败");
    }
}

fn build_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    if !OverlayRegistry::default().can_create_window(OverlayId::Lyrics) {
        return Err("歌词悬浮窗未注册".into());
    }
    let language = store(app)?
        .as_ref()
        .as_ref()
        .map_err(ToString::to_string)?
        .get()
        .map_err(|error| error.to_string())?
        .system
        .language;
    WebviewWindowBuilder::new(app, OVERLAY_LYRICS, WebviewUrl::default())
        .title(crate::system::window_title(OVERLAY_LYRICS, language))
        .visible(false)
        .focused(false)
        .focusable(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .disable_drag_drop_handler()
        .build()
        .map_err(|error| error.to_string())
}

fn initialize_window(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
    let commit = app.clone();
    let lock = app.clone();
    let display = app.clone();
    let result = native::for_lyrics(|| {
        native::initialize(
            window.hwnd().map_err(|error| error.to_string())?.0,
            LogicalSize::default(),
            1.0,
            WindowCallbacks {
                on_position_committed: Box::new(move |rect| log_result(commit_drag(&commit, rect))),
                on_quick_lock: Box::new(move || log_result(set_settings_locked(&lock, true))),
                on_display_change: Box::new(move || log_result(reflow(&display))),
            },
        )?;
        reflow(app)
    });
    if result.is_err() {
        let _ = window.destroy();
    }
    result?;
    let manager = app.state::<LyricsOverlay>();
    let (locked, subscribed) = {
        let mut state = manager.state();
        state.native_ready = true;
        (state.locked, state.updates.is_some())
    };
    native::for_lyrics(|| -> Result<(), String> {
        native::set_locked(locked)?;
        if subscribed {
            native::mark_ready(false)?;
        }
        Ok(())
    })?;
    refresh_location(app);
    publish(app)?;
    Ok(())
}

impl LyricsOverlay {
    fn state(&self) -> std::sync::MutexGuard<'_, Runtime> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(crate) fn projection(app: &AppHandle) -> Result<Projection, String> {
    let mut config = config(app)?;
    let manager = app.state::<LyricsOverlay>();
    let state = manager.state();
    config.visible &= !state.protectively_hidden;
    let locked = state.locked;
    drop(state);
    Ok(Projection::new(
        &config,
        app.state::<Arc<LyricsRuntime>>().snapshot(),
        locked,
    ))
}

fn publish(app: &AppHandle) -> Result<(), String> {
    let manager = app.state::<LyricsOverlay>();
    let channel = {
        let state = manager.state();
        if !state.native_ready {
            return Ok(());
        }
        state.updates.clone()
    };
    let Some(channel) = channel else {
        return Ok(());
    };
    let payload = projection(app)?;
    if manager.state().projection.as_ref() == Some(&payload) {
        return Ok(());
    }
    native::for_lyrics(|| native::set_visible(payload.visible))?;
    channel
        .send(LyricsEvent::Update(payload.clone()))
        .map_err(|error| error.to_string())?;
    manager.state().projection = Some(payload);
    Ok(())
}

pub(crate) fn mark_ready(app: &AppHandle, updates: Channel<LyricsEvent>) -> Result<(), String> {
    let manager = app.state::<LyricsOverlay>();
    let (ready, previous) = {
        let mut state = manager.state();
        state.projection = None;
        (state.native_ready, state.updates.replace(updates))
    };
    drop(previous);
    if ready {
        native::for_lyrics(|| native::mark_ready(false))?;
        refresh_location(app);
        publish(app)?;
    }
    Ok(())
}

fn set_locked(app: &AppHandle, locked: bool) -> Result<(), String> {
    let manager = app.state::<LyricsOverlay>();
    let change = {
        let state = manager.state();
        state.locked != locked || state.protectively_hidden
    };
    if change {
        if manager.state().native_ready {
            native::for_lyrics(|| {
                if locked {
                    native::flush_pending_drag_save();
                }
                if let Err(error) = native::set_locked(locked) {
                    if locked {
                        {
                            let mut state = manager.state();
                            state.protectively_hidden = true;
                            state.projection = None;
                        }
                        native::protective_hide()?;
                    }
                    return Err(error);
                }
                Ok(())
            })?;
        }
        let mut state = manager.state();
        state.locked = locked;
        state.protectively_hidden = false;
    }
    if change {
        refresh_location(app);
    }
    sync_tray(app);
    publish(app)
}

pub(crate) fn set_settings_locked(app: &AppHandle, locked: bool) -> Result<(), String> {
    match ControlMode::from(&config(app)?) {
        ControlMode::VoiceOnly => Ok(()),
        ControlMode::Linked => {
            // 原生歌词快捷锁定回调可能嵌套在歌词 HWND 的消息处理中。
            native::for_voice(|| app.state::<super::OverlayManager>().set_locked(locked))
                .map(|_| ())
        }
        ControlMode::Independent => set_locked(app, locked),
    }
}

pub(crate) fn voice_lock_changed(app: &AppHandle, locked: bool) -> Result<(), String> {
    let Ok(config) = config(app) else {
        return Ok(());
    };
    let mode = ControlMode::from(&config);
    let next = app
        .state::<LyricsOverlay>()
        .state()
        .follow_voice(locked, mode);
    if mode == ControlMode::Linked {
        set_locked(app, next)?;
    }
    Ok(())
}

pub(crate) fn toggle_independent_lock(app: &AppHandle) -> Result<(), String> {
    let config = config(app)?;
    if ControlMode::from(&config) != ControlMode::Independent {
        return Ok(());
    }
    let locked = app.state::<LyricsOverlay>().state().locked;
    set_locked(app, !locked)
}

pub(crate) fn toggle_visibility(app: &AppHandle) -> Result<(), String> {
    let config = config(app)?;
    if config.enabled {
        set_visible(app, !config.visible)?;
    }
    Ok(())
}

fn sync_tray(app: &AppHandle) {
    if let Some(tray) = app.try_state::<crate::tray::TrayController>() {
        if let Ok(config) = config(app) {
            let locked = app.state::<LyricsOverlay>().state().locked;
            if let Err(error) = tray.sync_lyrics(ControlMode::from(&config), config.visible, locked)
            {
                tracing::warn!(%error,"更新歌词托盘菜单失败");
            }
        }
    }
}

fn flush_drag() -> bool {
    native::for_lyrics(native::flush_completed_drag_save)
}

fn before_hiding<T>(hiding: bool, flush: impl FnOnce() -> bool, save: impl FnOnce(bool) -> T) -> T {
    let flushed = hiding && flush();
    save(flushed)
}

pub(crate) async fn commit_before_hiding(
    app: &AppHandle,
    commit: impl FnOnce(&crate::config::ConfigStore, bool) -> Result<(crate::config::AppConfig, u64), String>
        + Send
        + 'static,
) -> Result<(crate::config::AppConfig, u64), String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let result = store(&handle).and_then(|state| {
            let state = state.as_ref();
            let config_store = state.as_ref().map_err(ToString::to_string)?;
            before_hiding(true, flush_drag, |flushed| commit(config_store, flushed))
        });
        let _ = send.send(result);
    })
    .map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())?
}

pub(crate) fn set_visible(app: &AppHandle, visible: bool) -> Result<(), String> {
    before_hiding(!visible, flush_drag, |_| {
        save(app, |config| config.visible = visible)
    })?;
    notify_settings(app);
    sync_tray(app);
    publish(app)
}

pub(crate) fn reset_position(app: &AppHandle) -> Result<(), String> {
    native::for_lyrics(native::cancel_pending_drag_save);
    save(app, |config| {
        config.x = 24;
        config.y = 320;
        config.monitor_id = None;
    })?;
    if app.state::<LyricsOverlay>().state().native_ready {
        reflow(app)?;
    }
    Ok(())
}

fn sync_config(app: &AppHandle) -> Result<(), String> {
    let config = config(app)?;
    let manager = app.state::<LyricsOverlay>();
    let (ready, follow, create) = {
        let mut state = manager.state();
        let mode = ControlMode::from(&config);
        let follow =
            (state.mode != mode && mode == ControlMode::Linked).then_some(state.voice_locked);
        state.mode = mode;
        let create = config.enabled && !state.native_ready && !state.creating;
        state.creating |= create;
        (state.native_ready, follow, create)
    };
    sync_tray(app);
    if let Some(locked) = follow {
        set_locked(app, locked)?;
    }
    if create {
        let app = app.clone();
        // WebView2 creation runs outside the UI callback. HWND initialization is dispatched back.
        tauri::async_runtime::spawn_blocking(move || {
            if crate::is_shutting_down(&app) {
                return;
            }
            let window = build_window(&app);
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                handle.state::<LyricsOverlay>().state().creating = false;
                if crate::is_shutting_down(&handle) {
                    return;
                }
                log_result(window.and_then(|window| initialize_window(&handle, &window)));
            });
        });
    }
    if ready && config.enabled {
        reflow(app)?;
    }
    publish(app)
}

pub(crate) fn schedule_config(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if crate::is_shutting_down(&handle) {
            return;
        }
        crate::system::SystemIntegration::sync_mode(&handle);
        log_result(sync_config(&handle));
    });
}

pub(crate) fn observe(app: &AppHandle) {
    let app = app.clone();
    let (mut generations, closing) = app.state::<Arc<LyricsRuntime>>().subscribe();
    tauri::async_runtime::spawn(async move {
        let mut projection = generations.borrow_and_update().clone();
        loop {
            tokio::select! {
                () = closing.cancelled() => break,
                result = generations.changed() => {
                    if result.is_err() { break }
                    projection = generations.borrow_and_update().clone();
                }
                Ok(()) = projection.changed() => {}
            }
            let handle = app.clone();
            if app
                .run_on_main_thread(move || {
                    notify_settings(&handle);
                    log_result(publish(&handle));
                })
                .is_err()
            {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::AppConfig, sources::lyrics::Phase, window_auth::WindowRole};

    #[test]
    fn settings_status_exposes_geometry_without_lyrics_text() {
        let snapshot = Snapshot {
            visible: true,
            primary: Some("主歌词".into()),
            secondary: Some("译文".into()),
            status: Phase::Playing,
            has_credential: true,
        };
        let location = LyricsLocation {
            ready: true,
            locked: false,
            physical_x: -1500,
            physical_y: 800,
            width: 720,
            height: 100,
            dpi: 144,
            drag_moves: 12,
            display_changes: 1,
        };
        let status =
            crate::commands::lyrics::LyricsStatus::from_snapshot(&snapshot, true, Some(location));
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({
                "status": "playing", "hasCredential": true,"userVisible":true,
                "location": {
                    "ready": true, "locked": false, "physicalX": -1500, "physicalY": 800,
                    "width": 720, "height": 100, "dpi": 144, "dragMoves": 12, "displayChanges": 1
                }
            })
        );
    }

    #[test]
    fn visibility_commit_consumes_completed_drag_first() {
        let mut config = AppConfig::default().overlays.lyrics;
        config.enabled = true;
        config.visible = true;
        let config = std::cell::RefCell::new(config);
        for disable in [false, true] {
            config.borrow_mut().visible = true;
            before_hiding(
                true,
                || {
                    let mut config = config.borrow_mut();
                    assert!(config.enabled && config.visible);
                    config.x = 180;
                    true
                },
                |flushed| {
                    assert!(flushed);
                    let mut config = config.borrow_mut();
                    if disable {
                        config.enabled = false;
                    } else {
                        config.visible = false;
                    }
                    assert_eq!(config.x, 180);
                },
            );
        }
    }

    #[test]
    fn lyrics_capability_grants_only_its_own_projection_ready_position_and_lock() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/overlay-lyrics.json")).unwrap();
        assert_eq!(capability["windows"], serde_json::json!(["overlay-lyrics"]));
        assert_eq!(
            capability["permissions"],
            serde_json::json!([
                "allow-get-lyrics-overlay-projection",
                "allow-lyrics-overlay-ready",
                "allow-save-lyrics-overlay-position",
                "allow-lock-lyrics-overlay",
            ])
        );
        for (role, forbidden) in [
            (WindowRole::Main, OVERLAY_LYRICS),
            (WindowRole::OverlayVoice, OVERLAY_LYRICS),
            (WindowRole::OverlayLyrics, MAIN),
            (WindowRole::OverlayLyrics, crate::window_auth::OVERLAY_VOICE),
        ] {
            assert!(role.require(forbidden).is_err());
        }
        assert!(WindowRole::OverlayLyrics.require(OVERLAY_LYRICS).is_ok());
    }

    #[test]
    fn linked_lock_follows_voice_transitions_and_independent_lock_retains_own_state() {
        let mut runtime = Runtime::default();
        assert!(runtime.locked);
        runtime.locked = runtime.follow_voice(false, ControlMode::Linked);
        assert!(!runtime.locked);
        // 联动模式即使语音状态未变也要纠正偏差。
        runtime.locked = true;
        assert!(!runtime.voice_locked);
        assert!(!runtime.follow_voice(false, ControlMode::Linked));
        assert!(runtime.follow_voice(true, ControlMode::Linked));
        assert!(!runtime.follow_voice(false, ControlMode::Linked));
        runtime.locked = false;
        assert!(!runtime.follow_voice(true, ControlMode::Independent));
        assert!(Runtime::default().locked);
    }

    #[test]
    fn disabled_hidden_and_invalid_playback_never_render_locked_lyrics() {
        let mut config = AppConfig::default().overlays.lyrics;
        let playing = Snapshot {
            visible: true,
            primary: Some("主歌词".into()),
            secondary: Some("译文".into()),
            status: Phase::Playing,
            has_credential: true,
        };
        assert!(!Projection::new(&config, playing.clone(), true).visible);
        config.enabled = true;
        assert!(!Projection::new(&config, playing.clone(), false).visible);
        config.visible = true;
        let projected = Projection::new(&config, playing, true);
        assert_eq!(projected.primary.as_deref(), Some("主歌词"));
        assert_eq!(projected.secondary.as_deref(), Some("译文"));
        for status in [Phase::Reconnecting, Phase::Paused, Phase::Playing] {
            let empty = Snapshot {
                status,
                visible: false,
                primary: None,
                secondary: None,
                has_credential: true,
            };
            let locked = Projection::new(&config, empty.clone(), true);
            assert!(!locked.visible);
            assert_eq!(locked.primary, None);
            let edit = Projection::new(&config, empty, false);
            assert!(edit.visible);
            assert!(edit.secondary.is_some());
        }
        let wire = serde_json::to_value(projected).unwrap();
        for field in ["serviceUrl", "botId", "hasCredential", "authMode"] {
            assert!(wire.get(field).is_none());
        }
    }

    #[test]
    fn lyrics_reflow_uses_new_dpi_and_saved_monitor_relative_coordinates() {
        use crate::overlay::layout::MonitorRect;

        let mut config = AppConfig::default().overlays.lyrics;
        config.x = 80;
        config.y = 60;
        config.monitor_id = Some("secondary".into());
        let mut monitor = MonitorInfo {
            id: "secondary".into(),
            dpi: 96,
            work_area: MonitorRect {
                left: -2200,
                top: -100,
                right: 0,
                bottom: 1200,
            },
            is_primary: false,
        };
        for (dpi, offset_x, offset_y) in [(96, 80, 60), (144, 120, 90), (192, 160, 120)] {
            monitor.dpi = dpi;
            let bounds = reflow_bounds(&config, &monitor, true);
            assert_eq!((bounds.x, bounds.y), (-2200 + offset_x, -100 + offset_y));
            assert_eq!(
                bounds.width,
                logical_to_physical(f64::from(config.max_width), dpi)
            );
        }
    }

    #[test]
    fn lyrics_placement_centers_and_clamps_to_negative_origin_high_dpi_work_area() {
        use crate::overlay::layout::MonitorRect;

        let mut config = AppConfig::default().overlays.lyrics;
        let work = MonitorRect {
            left: -1600,
            top: -40,
            right: 0,
            bottom: 860,
        };
        let monitor = MonitorInfo {
            id: "secondary".into(),
            dpi: 144,
            work_area: work,
            is_primary: false,
        };
        let centered = placement(&config, &monitor, None);
        assert!(work.contains_rect(centered));
        assert_eq!(centered.x, -1520);
        assert_eq!(centered.y + centered.height, 788);
        config.max_width = 1920;
        let clamped = placement(&config, &monitor, Some((-4000, 900)));
        assert!(work.contains_rect(clamped));
        assert_eq!(clamped.x, work.left);
        assert_eq!(clamped.width, work.width());
        assert_eq!(clamped.y + clamped.height, work.bottom);
    }
}
