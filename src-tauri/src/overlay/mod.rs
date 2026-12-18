pub mod layout;
pub mod registry;

#[cfg(test)]
mod tests;

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::Foundation::HWND;

use crate::{
    config::{ConfigError, ConfigStore, OverlayAlign, VoiceOverlayConfig, VoiceOverlayPosition},
    platform::windows::{self, NativeSnapshot, Recoveries, WindowCallbacks},
    window_auth::{MAIN, OVERLAY_VOICE},
};

use self::{
    layout::{
        capture_position, is_rect_fully_visible, primary_monitor, primary_safe_placement,
        resolve_placement, should_overlay_be_visible, LogicalSize, PhysicalRect, BASE_DPI,
        SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y,
    },
    registry::{OverlayDescriptor, OverlayRegistry},
};

pub const OVERLAY_STATE_EVENT: &str = "overlay://state";

type ConfigState = Result<ConfigStore, ConfigError>;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceOverlayRuntimeState {
    pub ready: bool,
    pub locked: bool,
    pub user_visible: bool,
    pub actually_visible: bool,
    pub has_valid_data: bool,
    pub monitor_id: Option<String>,
    pub logical_x: i32,
    pub logical_y: i32,
    pub physical_x: i32,
    pub physical_y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub fell_back_to_primary: bool,
    pub bg_opacity: f64,
    pub scale: f64,
    pub accent_color: String,
    pub align: OverlayAlign,
    pub max_visible_users: u8,
    pub activity_feed_enabled: bool,
    pub activity_feed_duration_sec: u8,
    pub activations: u32,
    pub drag_moves: u32,
    pub previous_foreground_preserved: Option<bool>,
    pub recoveries: Recoveries,
    pub last_recovery_error: Option<u32>,
    pub ex_style: String,
    pub transparent: bool,
    pub layered: bool,
    pub tool_window: bool,
    pub app_window: bool,
    pub no_activate: bool,
    pub topmost: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayStateSnapshot {
    pub voice: VoiceOverlayRuntimeState,
    pub registry: Vec<OverlayDescriptor>,
}

struct ManagerState {
    ready: bool,
    locked: bool,
    has_valid_data: bool,
    voice_config: VoiceOverlayConfig,
    base_logical: LogicalSize,
    fell_back_to_primary: bool,
}

pub struct OverlayManager {
    app: AppHandle,
    registry: OverlayRegistry,
    state: Mutex<ManagerState>,
}

impl OverlayManager {
    pub fn new(app: AppHandle, initial_voice: VoiceOverlayConfig) -> Self {
        Self {
            app,
            registry: OverlayRegistry::default(),
            state: Mutex::new(ManagerState {
                ready: false,
                // Startup always forces click-through locked mode (W04 / PRD §4.2).
                locked: true,
                has_valid_data: false,
                voice_config: initial_voice,
                base_logical: LogicalSize::default(),
                fell_back_to_primary: false,
            }),
        }
    }

    pub fn registry(&self) -> &OverlayRegistry {
        &self.registry
    }

    pub fn initialize_voice_window(&self, hwnd: HWND) -> Result<(), String> {
        let (base_logical, voice_config) = {
            let guard = self.lock()?;
            (guard.base_logical, guard.voice_config.clone())
        };

        let app_for_commit = self.app.clone();
        let app_for_lock = self.app.clone();
        let app_for_display = self.app.clone();
        let callbacks = WindowCallbacks {
            on_position_committed: Box::new(move |rect| {
                app_for_commit
                    .state::<OverlayManager>()
                    .handle_drag_committed(rect);
            }),
            on_quick_lock: Box::new(move || {
                if let Err(error) = app_for_lock.state::<OverlayManager>().set_locked(true) {
                    tracing::warn!(%error, "编辑态快捷锁定失败");
                }
            }),
            on_display_change: Box::new(move || {
                app_for_display
                    .state::<OverlayManager>()
                    .handle_display_topology_change();
            }),
        };

        windows::overlay_hwnd::initialize(hwnd, base_logical, voice_config.scale, callbacks)?;

        let monitors = windows::enumerate_monitors();
        let saved = VoiceOverlayPosition {
            x: voice_config.x,
            y: voice_config.y,
            monitor_id: voice_config.monitor_id.clone(),
        };
        let resolved = resolve_placement(&saved, base_logical, voice_config.scale, &monitors);
        windows::set_bounds(resolved.physical_rect)?;

        {
            let mut guard = self.lock()?;
            guard.voice_config.x = resolved.logical_x;
            guard.voice_config.y = resolved.logical_y;
            guard.voice_config.monitor_id = resolved.monitor_id.clone();
            guard.fell_back_to_primary = resolved.fell_back_to_primary;
        }

        if resolved.fell_back_to_primary {
            self.persist_position(VoiceOverlayPosition {
                x: resolved.logical_x,
                y: resolved.logical_y,
                monitor_id: resolved.monitor_id,
            });
        }
        Ok(())
    }

    pub fn mark_ready(&self) -> Result<OverlayStateSnapshot, String> {
        let should_show = {
            let mut guard = self.lock()?;
            guard.ready = true;
            should_overlay_be_visible(
                guard.voice_config.visible,
                guard.locked,
                guard.has_valid_data,
            )
        };
        windows::mark_ready(should_show)?;
        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn set_locked(&self, locked: bool) -> Result<OverlayStateSnapshot, String> {
        let (ready, should_show) = {
            let mut guard = self.lock()?;
            guard.locked = locked;
            let visible =
                should_overlay_be_visible(guard.voice_config.visible, locked, guard.has_valid_data);
            (guard.ready, visible)
        };

        windows::set_locked(locked)?;
        if ready {
            windows::set_visible(should_show)?;
        }

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn set_user_visible(&self, visible: bool) -> Result<OverlayStateSnapshot, String> {
        if let Ok(store) = self.app.state::<ConfigState>().as_ref() {
            let mut cfg = store.get().map_err(|error| error.to_string())?;
            cfg.overlays.voice.visible = visible;
            store.update(cfg).map_err(|error| error.to_string())?;
        }

        let (ready, should_show) = {
            let mut guard = self.lock()?;
            guard.voice_config.visible = visible;
            let show = should_overlay_be_visible(visible, guard.locked, guard.has_valid_data);
            (guard.ready, show)
        };

        if ready {
            windows::set_visible(should_show)?;
        }

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn sync_from_config(
        &self,
        next_voice: VoiceOverlayConfig,
    ) -> Result<OverlayStateSnapshot, String> {
        let (ready, should_show, base_logical, scale_changed, position_changed) = {
            let mut guard = self.lock()?;
            let scale_changed = (guard.voice_config.scale - next_voice.scale).abs() > f64::EPSILON;
            let position_changed = guard.voice_config.x != next_voice.x
                || guard.voice_config.y != next_voice.y
                || guard.voice_config.monitor_id != next_voice.monitor_id;
            guard.voice_config = next_voice.clone();
            let show =
                should_overlay_be_visible(next_voice.visible, guard.locked, guard.has_valid_data);
            (
                guard.ready,
                show,
                guard.base_logical,
                scale_changed,
                position_changed,
            )
        };

        if position_changed {
            let monitors = windows::enumerate_monitors();
            let saved = VoiceOverlayPosition {
                x: next_voice.x,
                y: next_voice.y,
                monitor_id: next_voice.monitor_id.clone(),
            };
            let resolved = resolve_placement(&saved, base_logical, next_voice.scale, &monitors);
            windows::set_bounds(resolved.physical_rect)?;
            let mut guard = self.lock()?;
            guard.voice_config.x = resolved.logical_x;
            guard.voice_config.y = resolved.logical_y;
            guard.voice_config.monitor_id = resolved.monitor_id;
            guard.fell_back_to_primary = resolved.fell_back_to_primary;
        }
        if scale_changed {
            windows::set_layout_metrics(base_logical, next_voice.scale)?;
        }
        if ready {
            windows::set_visible(should_show)?;
        }

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn reset_position(&self) -> Result<OverlayStateSnapshot, String> {
        let (base_logical, scale) = {
            let guard = self.lock()?;
            (guard.base_logical, guard.voice_config.scale)
        };

        let monitors = windows::enumerate_monitors();
        let resolved = match primary_monitor(&monitors) {
            Some(primary) => primary_safe_placement(primary, base_logical, scale, false),
            None => resolve_placement(
                &VoiceOverlayPosition {
                    x: SAFE_FALLBACK_LOGICAL_X,
                    y: SAFE_FALLBACK_LOGICAL_Y,
                    monitor_id: None,
                },
                base_logical,
                scale,
                &monitors,
            ),
        };

        windows::set_bounds(resolved.physical_rect)?;
        self.persist_position(VoiceOverlayPosition {
            x: resolved.logical_x,
            y: resolved.logical_y,
            monitor_id: resolved.monitor_id.clone(),
        });

        {
            let mut guard = self.lock()?;
            guard.voice_config.x = resolved.logical_x;
            guard.voice_config.y = resolved.logical_y;
            guard.voice_config.monitor_id = resolved.monitor_id;
            guard.fell_back_to_primary = false;
        }

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn recover_topmost(&self) -> Result<OverlayStateSnapshot, String> {
        windows::recover_manually()?;
        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn set_content_size(&self, logical_width: f64, logical_height: f64) -> Result<(), String> {
        if !logical_width.is_finite() || !logical_height.is_finite() {
            return Err("悬浮窗尺寸参数无效".into());
        }
        let next_size = LogicalSize {
            width: logical_width.clamp(120.0, 600.0),
            height: logical_height.clamp(48.0, 900.0),
        };
        let scale = {
            let mut guard = self.lock()?;
            guard.base_logical = next_size;
            guard.voice_config.scale
        };
        windows::set_layout_metrics(next_size, scale)?;
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
        }
        Ok(())
    }

    pub fn set_has_valid_data(&self, has_valid_data: bool) {
        let should_sync = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            if guard.has_valid_data == has_valid_data {
                return;
            }
            guard.has_valid_data = has_valid_data;
            if !guard.ready {
                None
            } else {
                Some(should_overlay_be_visible(
                    guard.voice_config.visible,
                    guard.locked,
                    has_valid_data,
                ))
            }
        };

        let Some(show) = should_sync else {
            return;
        };

        if windows::is_overlay_thread() {
            if let Err(error) = windows::set_visible(show) {
                tracing::warn!(%error, "按数据状态同步悬浮窗可见性失败");
            }
            if let Ok(snapshot) = self.snapshot() {
                self.emit_state(&snapshot);
            }
        } else {
            let app = self.app.clone();
            let _ = self.app.run_on_main_thread(move || {
                let manager = app.state::<OverlayManager>();
                if let Err(error) = windows::set_visible(show) {
                    tracing::warn!(%error, "跨线程同步悬浮窗可见性失败");
                }
                if let Ok(snapshot) = manager.snapshot() {
                    manager.emit_state(&snapshot);
                }
            });
        }
    }

    pub fn handle_drag_committed(&self, physical_rect: PhysicalRect) {
        let monitors = windows::enumerate_monitors();
        let captured = capture_position(physical_rect, &monitors);
        self.persist_position(VoiceOverlayPosition {
            x: captured.x,
            y: captured.y,
            monitor_id: captured.monitor_id.clone(),
        });
        if let Ok(mut guard) = self.state.lock() {
            guard.voice_config.x = captured.x;
            guard.voice_config.y = captured.y;
            guard.voice_config.monitor_id = captured.monitor_id;
            guard.fell_back_to_primary = false;
        }
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
        }
    }

    pub fn handle_display_topology_change(&self) {
        let monitors = windows::enumerate_monitors();
        let Ok(native) = windows::snapshot() else {
            return;
        };
        let current_rect = PhysicalRect {
            x: native.x,
            y: native.y,
            width: native.width,
            height: native.height,
        };

        let (base_logical, voice_config) = {
            let Ok(guard) = self.state.lock() else {
                return;
            };
            (guard.base_logical, guard.voice_config.clone())
        };

        let saved_monitor_exists = voice_config
            .monitor_id
            .as_deref()
            .is_none_or(|id| monitors.iter().any(|monitor| monitor.id == id));
        if saved_monitor_exists && is_rect_fully_visible(current_rect, &monitors) {
            if let Ok(snapshot) = self.snapshot() {
                self.emit_state(&snapshot);
            }
            return;
        }

        let saved = VoiceOverlayPosition {
            x: voice_config.x,
            y: voice_config.y,
            monitor_id: voice_config.monitor_id,
        };
        let resolved = resolve_placement(&saved, base_logical, voice_config.scale, &monitors);
        if let Err(error) = windows::set_bounds(resolved.physical_rect) {
            tracing::warn!(%error, "显示器拓扑变化后恢复悬浮窗位置失败");
            return;
        }
        self.persist_position(VoiceOverlayPosition {
            x: resolved.logical_x,
            y: resolved.logical_y,
            monitor_id: resolved.monitor_id.clone(),
        });
        if let Ok(mut guard) = self.state.lock() {
            guard.voice_config.x = resolved.logical_x;
            guard.voice_config.y = resolved.logical_y;
            guard.voice_config.monitor_id = resolved.monitor_id;
            guard.fell_back_to_primary = resolved.fell_back_to_primary;
        }
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
        }
    }

    pub fn snapshot(&self) -> Result<OverlayStateSnapshot, String> {
        let guard = self.lock()?;
        let native = windows::snapshot().unwrap_or_else(|_| NativeSnapshot {
            ready: guard.ready,
            locked: guard.locked,
            visible: false,
            previous_foreground_preserved: None,
            activations: 0,
            recoveries: Recoveries::default(),
            last_recovery_error: None,
            drag_moves: 0,
            ex_style: "0x00000000".into(),
            transparent: guard.locked,
            layered: guard.locked,
            tool_window: true,
            app_window: false,
            no_activate: true,
            topmost: true,
            x: guard.voice_config.x,
            y: guard.voice_config.y,
            width: guard.base_logical.width.round() as i32,
            height: guard.base_logical.height.round() as i32,
            dpi: BASE_DPI,
        });

        Ok(OverlayStateSnapshot {
            voice: VoiceOverlayRuntimeState {
                ready: native.ready,
                locked: guard.locked,
                user_visible: guard.voice_config.visible,
                actually_visible: native.visible,
                has_valid_data: guard.has_valid_data,
                monitor_id: guard.voice_config.monitor_id.clone(),
                logical_x: guard.voice_config.x,
                logical_y: guard.voice_config.y,
                physical_x: native.x,
                physical_y: native.y,
                width: native.width,
                height: native.height,
                dpi: native.dpi,
                fell_back_to_primary: guard.fell_back_to_primary,
                bg_opacity: guard.voice_config.bg_opacity,
                scale: guard.voice_config.scale,
                accent_color: guard.voice_config.accent_color.clone(),
                align: guard.voice_config.align,
                max_visible_users: guard.voice_config.max_visible_users,
                activity_feed_enabled: guard.voice_config.activity_feed_enabled,
                activity_feed_duration_sec: guard.voice_config.activity_feed_duration_sec,
                activations: native.activations,
                drag_moves: native.drag_moves,
                previous_foreground_preserved: native.previous_foreground_preserved,
                recoveries: native.recoveries,
                last_recovery_error: native.last_recovery_error,
                ex_style: native.ex_style,
                transparent: native.transparent,
                layered: native.layered,
                tool_window: native.tool_window,
                app_window: native.app_window,
                no_activate: native.no_activate,
                topmost: native.topmost,
            },
            registry: self.registry.list().to_vec(),
        })
    }

    fn persist_position(&self, position: VoiceOverlayPosition) {
        if let Ok(store) = self.app.state::<ConfigState>().as_ref() {
            if let Err(error) = store.save_voice_position(position) {
                tracing::warn!(%error, "防抖保存语音悬浮窗位置失败");
            }
        }
    }

    fn emit_state(&self, snapshot: &OverlayStateSnapshot) {
        if let Some(tray) = self.app.try_state::<crate::tray::TrayController>() {
            tray.sync_overlay(snapshot.voice.locked, snapshot.voice.user_visible);
        }
        for target in [MAIN, OVERLAY_VOICE] {
            if let Err(error) = self.app.emit_to(target, OVERLAY_STATE_EVENT, snapshot) {
                tracing::warn!(target, %error, "推送悬浮窗状态事件失败");
            }
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, ManagerState>, String> {
        self.state
            .lock()
            .map_err(|_| "悬浮窗管理器状态不可用".into())
    }
}
