pub mod layout;
pub mod registry;

#[cfg(test)]
mod tests;

use std::{sync::Mutex, time::Duration};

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
        edit_header_y_offset_logical, ensure_rect_within_monitors, primary_monitor,
        primary_safe_placement, resolve_anchored_placement, resolve_drag_committed_placement,
        resolve_placement, should_overlay_be_visible, transition_layout_for_lock,
        work_area_logical_height_for, LogicalSize, PhysicalRect, ResolvedPlacement, BASE_DPI,
        DEFAULT_WORK_AREA_LOGICAL_HEIGHT, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        EDIT_WINDOW_MIN_LOGICAL_WIDTH, SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y,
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
    pub work_area_logical_height: i32,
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

pub(crate) struct ManagerState {
    pub(crate) ready: bool,
    pub(crate) locked: bool,
    pub(crate) actually_visible: bool,
    pub(crate) has_valid_data: bool,
    pub(crate) voice_config: VoiceOverlayConfig,
    pub(crate) base_logical: LogicalSize,
    /// 顶部临时偏移（编辑态拖拽条高度 + 向上展开动态条高度；仅运行态，不写入 config.json）
    pub(crate) top_offset_logical: f64,
    pub(crate) work_area_logical_height: i32,
    pub(crate) fell_back_to_primary: bool,
}

impl ManagerState {
    pub(crate) fn new(initial_voice: VoiceOverlayConfig) -> Self {
        Self {
            ready: false,
            // Startup always forces click-through locked mode (W04 / PRD §4.2).
            locked: true,
            actually_visible: false,
            has_valid_data: false,
            voice_config: initial_voice,
            base_logical: LogicalSize::default(),
            top_offset_logical: 0.0,
            work_area_logical_height: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            fell_back_to_primary: false,
        }
    }

    fn apply_placement(&mut self, resolved: &ResolvedPlacement) -> bool {
        let changed = self.voice_config.x != resolved.logical_x
            || self.voice_config.y != resolved.logical_y
            || self.voice_config.monitor_id != resolved.monitor_id;
        self.voice_config.x = resolved.logical_x;
        self.voice_config.y = resolved.logical_y;
        self.voice_config.monitor_id = resolved.monitor_id.clone();
        self.work_area_logical_height = resolved.work_area_logical_height;
        self.fell_back_to_primary = resolved.fell_back_to_primary;
        changed
    }
}

pub(crate) trait LockTransitionOps {
    fn set_native_locked(&mut self, locked: bool) -> Result<(), String>;
    fn set_native_visible(&mut self, visible: bool) -> Result<(), String>;
    fn protective_hide(&mut self) -> Result<(), String>;
    fn prepare_unlocked_layout(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn prepare_locked_layout(&mut self) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) fn apply_lock_transition(
    state: &Mutex<ManagerState>,
    locked: bool,
    ops: &mut impl LockTransitionOps,
) -> Result<(), String> {
    if let Err(error) = ops.set_native_locked(locked) {
        if locked {
            // Locking click-through failed: never claim locked=true and hide protectively
            // so the non-click-through window cannot intercept mouse input.
            let hide_result = ops.protective_hide();
            if hide_result.is_ok() {
                if let Ok(mut guard) = state.lock() {
                    guard.actually_visible = false;
                }
            }
            return match hide_result {
                Ok(()) => Err(format!(
                    "切换锁定穿透失败，已保护性隐藏悬浮窗以防止拦截鼠标：{error}"
                )),
                Err(hide_error) => Err(format!(
                    "切换锁定穿透失败（{error}），且保护性隐藏失败（{hide_error}）"
                )),
            };
        }
        return Err(format!("切换解锁编辑失败，已保持原锁定状态：{error}"));
    }

    let (was_locked, ready, should_show, was_visible) = {
        let mut guard = state
            .lock()
            .map_err(|_| "悬浮窗管理器状态不可用".to_string())?;
        let was_locked = guard.locked;
        guard.locked = locked;
        let show =
            should_overlay_be_visible(guard.voice_config.visible, locked, guard.has_valid_data);
        (was_locked, guard.ready, show, guard.actually_visible)
    };

    if !locked {
        ops.prepare_unlocked_layout()?;
    } else if !was_locked {
        ops.prepare_locked_layout()?;
    }

    if ready && should_show != was_visible {
        ops.set_native_visible(should_show)?;
        let mut guard = state
            .lock()
            .map_err(|_| "悬浮窗管理器状态不可用".to_string())?;
        guard.actually_visible = should_show;
    }

    Ok(())
}

pub(crate) fn apply_visibility_if_changed(
    state: &Mutex<ManagerState>,
    should_show: bool,
    set_visible: impl FnOnce(bool) -> Result<(), String>,
) -> Result<bool, String> {
    let needs_change = {
        let guard = state
            .lock()
            .map_err(|_| "悬浮窗管理器状态不可用".to_string())?;
        guard.ready && guard.actually_visible != should_show
    };
    if !needs_change {
        return Ok(false);
    }
    set_visible(should_show)?;
    let mut guard = state
        .lock()
        .map_err(|_| "悬浮窗管理器状态不可用".to_string())?;
    guard.actually_visible = should_show;
    Ok(true)
}

struct NativeLockOps<'a> {
    manager: &'a OverlayManager,
    was_locked: bool,
}

impl LockTransitionOps for NativeLockOps<'_> {
    fn set_native_locked(&mut self, locked: bool) -> Result<(), String> {
        windows::set_locked(locked)
    }

    fn set_native_visible(&mut self, visible: bool) -> Result<(), String> {
        windows::set_visible(visible)
    }

    fn protective_hide(&mut self) -> Result<(), String> {
        windows::protective_hide()
    }

    fn prepare_unlocked_layout(&mut self) -> Result<(), String> {
        self.manager
            .sync_layout_for_lock_change(self.was_locked, false)
    }

    fn prepare_locked_layout(&mut self) -> Result<(), String> {
        self.manager
            .sync_layout_for_lock_change(self.was_locked, true)
    }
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
            state: Mutex::new(ManagerState::new(initial_voice)),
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
        windows::apply_layout_bounds(
            base_logical,
            voice_config.scale,
            0.0,
            resolved.physical_rect,
        )?;

        let position_adjusted = {
            let mut guard = self.lock()?;
            guard.apply_placement(&resolved)
        };

        if position_adjusted || resolved.fell_back_to_primary {
            if let Err(error) = self.persist_position(VoiceOverlayPosition {
                x: resolved.logical_x,
                y: resolved.logical_y,
                monitor_id: resolved.monitor_id,
            }) {
                tracing::warn!(%error, "初始化悬浮窗位置后保存失败");
            }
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
        {
            let mut guard = self.lock()?;
            guard.actually_visible = should_show;
        }
        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn set_locked(&self, locked: bool) -> Result<OverlayStateSnapshot, String> {
        let was_locked = self.lock()?.locked;
        let mut ops = NativeLockOps {
            manager: self,
            was_locked,
        };
        let result = apply_lock_transition(&self.state, locked, &mut ops);
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
            if result.is_ok() {
                return Ok(snapshot);
            }
        }
        result?;
        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn set_user_visible(&self, visible: bool) -> Result<OverlayStateSnapshot, String> {
        if let Ok(store) = self.app.state::<ConfigState>().as_ref() {
            let mut cfg = store.get().map_err(|error| error.to_string())?;
            cfg.overlays.voice.visible = visible;
            let _ = store.update(cfg).map_err(|error| error.to_string())?;
        }

        let should_show = {
            let mut guard = self.lock()?;
            guard.voice_config.visible = visible;
            should_overlay_be_visible(visible, guard.locked, guard.has_valid_data)
        };

        apply_visibility_if_changed(&self.state, should_show, windows::set_visible)?;

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn sync_from_config(
        &self,
        next_voice: VoiceOverlayConfig,
    ) -> Result<OverlayStateSnapshot, String> {
        let (should_show, base_logical, scale_changed, position_changed, locked, top_offset) = {
            let mut guard = self.lock()?;
            let scale_changed = (guard.voice_config.scale - next_voice.scale).abs() > f64::EPSILON;
            let position_changed = guard.voice_config.x != next_voice.x
                || guard.voice_config.y != next_voice.y
                || guard.voice_config.monitor_id != next_voice.monitor_id;
            guard.voice_config = next_voice.clone();
            let show =
                should_overlay_be_visible(next_voice.visible, guard.locked, guard.has_valid_data);
            (
                show,
                guard.base_logical,
                scale_changed,
                position_changed,
                guard.locked,
                guard.top_offset_logical,
            )
        };

        if position_changed || scale_changed {
            let monitors = windows::enumerate_monitors();
            let saved = VoiceOverlayPosition {
                x: next_voice.x,
                y: next_voice.y,
                monitor_id: next_voice.monitor_id.clone(),
            };
            let resolved = if position_changed {
                windows::cancel_pending_drag_save();
                if top_offset > 0.0 {
                    resolve_anchored_placement(
                        &saved,
                        base_logical,
                        next_voice.scale,
                        top_offset,
                        &monitors,
                    )
                } else {
                    resolve_placement(&saved, base_logical, next_voice.scale, &monitors)
                }
            } else if top_offset > 0.0 {
                resolve_anchored_placement(
                    &saved,
                    base_logical,
                    next_voice.scale,
                    top_offset,
                    &monitors,
                )
            } else {
                match self.current_physical_rect() {
                    Some(current_rect) => ensure_rect_within_monitors(
                        current_rect,
                        base_logical,
                        next_voice.scale,
                        &monitors,
                    ),
                    None => resolve_placement(&saved, base_logical, next_voice.scale, &monitors),
                }
            };
            windows::apply_layout_bounds(
                base_logical,
                next_voice.scale,
                edit_header_y_offset_logical(locked, top_offset),
                resolved.physical_rect,
            )?;
            let position_adjusted = {
                let mut guard = self.lock()?;
                guard.apply_placement(&resolved)
            };
            if position_adjusted || resolved.fell_back_to_primary {
                self.persist_position(VoiceOverlayPosition {
                    x: resolved.logical_x,
                    y: resolved.logical_y,
                    monitor_id: resolved.monitor_id,
                })?;
            }
        }

        apply_visibility_if_changed(&self.state, should_show, windows::set_visible)?;

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub fn reset_position(&self) -> Result<OverlayStateSnapshot, String> {
        let (base_logical, scale, locked, top_offset) = {
            let guard = self.lock()?;
            (
                guard.base_logical,
                guard.voice_config.scale,
                guard.locked,
                guard.top_offset_logical,
            )
        };

        windows::cancel_pending_drag_save();
        let monitors = windows::enumerate_monitors();
        let base_resolved = match primary_monitor(&monitors) {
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
        let resolved = if top_offset > 0.0 {
            resolve_anchored_placement(
                &VoiceOverlayPosition {
                    x: base_resolved.logical_x,
                    y: base_resolved.logical_y,
                    monitor_id: base_resolved.monitor_id.clone(),
                },
                base_logical,
                scale,
                top_offset,
                &monitors,
            )
        } else {
            base_resolved
        };

        windows::apply_layout_bounds(
            base_logical,
            scale,
            edit_header_y_offset_logical(locked, top_offset),
            resolved.physical_rect,
        )?;
        self.persist_position(VoiceOverlayPosition {
            x: resolved.logical_x,
            y: resolved.logical_y,
            monitor_id: resolved.monitor_id.clone(),
        })?;

        {
            let mut guard = self.lock()?;
            guard.apply_placement(&resolved);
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

    pub fn set_content_size(
        &self,
        logical_width: f64,
        logical_height: f64,
        top_offset_logical: Option<f64>,
    ) -> Result<(), String> {
        if !logical_width.is_finite() || !logical_height.is_finite() {
            return Err("悬浮窗尺寸参数无效".into());
        }
        let top_offset = top_offset_logical.unwrap_or(0.0);
        if !top_offset.is_finite() || top_offset < 0.0 {
            return Err("悬浮窗顶部偏移参数无效".into());
        }
        let locked = self.lock()?.locked;
        let min_width = if locked {
            120.0
        } else {
            EDIT_WINDOW_MIN_LOGICAL_WIDTH
        };
        let next_size = LogicalSize {
            width: logical_width.clamp(min_width, 600.0),
            height: logical_height.clamp(48.0, 900.0),
        };
        let effective_top_offset = if locked {
            top_offset.min(900.0)
        } else {
            top_offset.clamp(EDIT_HEADER_TOTAL_HEIGHT_LOGICAL, 900.0)
        };
        self.apply_protected_size(next_size, effective_top_offset)?;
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
            if let Err(error) = apply_visibility_if_changed(&self.state, show, windows::set_visible)
            {
                tracing::warn!(%error, "按数据状态同步悬浮窗可见性失败");
            }
            if let Ok(snapshot) = self.snapshot() {
                self.emit_state(&snapshot);
            }
        } else {
            let app = self.app.clone();
            let _ = self.app.run_on_main_thread(move || {
                let manager = app.state::<OverlayManager>();
                let latest_show = {
                    let Ok(guard) = manager.state.lock() else {
                        return;
                    };
                    if !guard.ready {
                        return;
                    }
                    should_overlay_be_visible(
                        guard.voice_config.visible,
                        guard.locked,
                        guard.has_valid_data,
                    )
                };
                if let Err(error) =
                    apply_visibility_if_changed(&manager.state, latest_show, windows::set_visible)
                {
                    tracing::warn!(%error, "跨线程同步悬浮窗可见性失败");
                }
                if let Ok(snapshot) = manager.snapshot() {
                    manager.emit_state(&snapshot);
                }
            });
        }
    }

    pub fn handle_drag_committed(&self, physical_rect: PhysicalRect) {
        let (base_logical, scale, top_offset) = {
            let Ok(guard) = self.state.lock() else {
                return;
            };
            (
                guard.base_logical,
                guard.voice_config.scale,
                guard.top_offset_logical,
            )
        };
        let monitors = windows::enumerate_monitors();
        let resolved = resolve_drag_committed_placement(
            physical_rect,
            base_logical,
            scale,
            top_offset,
            &monitors,
        );
        if resolved.physical_rect != physical_rect {
            if let Err(error) = windows::set_bounds(resolved.physical_rect) {
                tracing::warn!(%error, "拖拽越界后拉回工作区失败");
            }
        }
        if let Err(error) = self.persist_position(VoiceOverlayPosition {
            x: resolved.logical_x,
            y: resolved.logical_y,
            monitor_id: resolved.monitor_id.clone(),
        }) {
            tracing::warn!(%error, "拖拽提交后保存悬浮窗位置失败");
        }
        if let Ok(mut guard) = self.state.lock() {
            guard.apply_placement(&resolved);
        }
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
        }
    }

    pub fn handle_display_topology_change(&self) {
        let monitors = windows::enumerate_monitors();
        let Some(current_rect) = self.current_physical_rect() else {
            return;
        };

        let (base_logical, voice_config, locked, top_offset) = {
            let Ok(guard) = self.state.lock() else {
                return;
            };
            (
                guard.base_logical,
                guard.voice_config.clone(),
                guard.locked,
                guard.top_offset_logical,
            )
        };

        let saved_monitor_exists = voice_config
            .monitor_id
            .as_deref()
            .is_none_or(|id| monitors.iter().any(|monitor| monitor.id == id));

        let saved = VoiceOverlayPosition {
            x: voice_config.x,
            y: voice_config.y,
            monitor_id: voice_config.monitor_id.clone(),
        };
        let resolved = if top_offset > 0.0 {
            resolve_anchored_placement(
                &saved,
                base_logical,
                voice_config.scale,
                top_offset,
                &monitors,
            )
        } else if !saved_monitor_exists {
            resolve_placement(&saved, base_logical, voice_config.scale, &monitors)
        } else {
            ensure_rect_within_monitors(current_rect, base_logical, voice_config.scale, &monitors)
        };

        if resolved.physical_rect != current_rect {
            if let Err(error) = windows::apply_layout_bounds(
                base_logical,
                voice_config.scale,
                edit_header_y_offset_logical(locked, top_offset),
                resolved.physical_rect,
            ) {
                tracing::warn!(%error, "显示器拓扑变化后恢复悬浮窗位置失败");
                return;
            }
        }

        let position_adjusted = if let Ok(mut guard) = self.state.lock() {
            guard.apply_placement(&resolved)
        } else {
            false
        };

        if position_adjusted || resolved.fell_back_to_primary {
            if let Err(error) = self.persist_position(VoiceOverlayPosition {
                x: resolved.logical_x,
                y: resolved.logical_y,
                monitor_id: resolved.monitor_id,
            }) {
                tracing::warn!(%error, "显示器拓扑变化后保存悬浮窗位置失败");
            }
        }
        if let Ok(snapshot) = self.snapshot() {
            self.emit_state(&snapshot);
        }
    }

    pub fn flush_pending_drag_save(&self) {
        if windows::is_overlay_thread() {
            let _ = windows::flush_pending_drag_save();
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
        if self
            .app
            .run_on_main_thread(move || {
                let _ = windows::flush_pending_drag_save();
                let _ = tx.send(());
            })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }

    pub fn snapshot(&self) -> Result<OverlayStateSnapshot, String> {
        let guard = self.lock()?;
        let native = windows::snapshot().unwrap_or_else(|_| NativeSnapshot {
            ready: guard.ready,
            locked: guard.locked,
            visible: guard.actually_visible,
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

        let work_area_logical_height = if guard.work_area_logical_height > 0 {
            guard.work_area_logical_height
        } else {
            let monitors = windows::enumerate_monitors();
            let rect = PhysicalRect {
                x: native.x,
                y: native.y,
                width: native.width,
                height: native.height,
            };
            work_area_logical_height_for(guard.voice_config.monitor_id.as_deref(), rect, &monitors)
        };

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
                work_area_logical_height,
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

    fn sync_layout_for_lock_change(&self, was_locked: bool, locked: bool) -> Result<(), String> {
        let (base_logical, top_offset_logical) = {
            let guard = self.lock()?;
            (guard.base_logical, guard.top_offset_logical)
        };
        let Some((next_size, next_offset)) =
            transition_layout_for_lock(base_logical, top_offset_logical, was_locked, locked)
        else {
            return Ok(());
        };
        self.apply_protected_size(next_size, next_offset)
    }

    fn apply_protected_size(
        &self,
        next_size: LogicalSize,
        top_offset_logical: f64,
    ) -> Result<(), String> {
        let (scale, saved, locked, previous_top_offset) = {
            let mut guard = self.lock()?;
            guard.base_logical = next_size;
            let previous_top_offset = guard.top_offset_logical;
            guard.top_offset_logical = top_offset_logical;
            (
                guard.voice_config.scale,
                VoiceOverlayPosition {
                    x: guard.voice_config.x,
                    y: guard.voice_config.y,
                    monitor_id: guard.voice_config.monitor_id.clone(),
                },
                guard.locked,
                previous_top_offset,
            )
        };
        let monitors = windows::enumerate_monitors();
        let resolved = if previous_top_offset > 0.0 || top_offset_logical > 0.0 {
            resolve_anchored_placement(&saved, next_size, scale, top_offset_logical, &monitors)
        } else {
            match self.current_physical_rect() {
                Some(current_rect) => {
                    ensure_rect_within_monitors(current_rect, next_size, scale, &monitors)
                }
                None => resolve_placement(&saved, next_size, scale, &monitors),
            }
        };
        windows::apply_layout_bounds(
            next_size,
            scale,
            edit_header_y_offset_logical(locked, top_offset_logical),
            resolved.physical_rect,
        )?;
        let position_adjusted = {
            let mut guard = self.lock()?;
            guard.apply_placement(&resolved)
        };
        if position_adjusted || resolved.fell_back_to_primary {
            if let Err(error) = self.persist_position(VoiceOverlayPosition {
                x: resolved.logical_x,
                y: resolved.logical_y,
                monitor_id: resolved.monitor_id,
            }) {
                tracing::warn!(%error, "调整悬浮窗尺寸后保存位置失败");
            }
        }
        Ok(())
    }

    fn current_physical_rect(&self) -> Option<PhysicalRect> {
        let native = windows::snapshot().ok()?;
        Some(PhysicalRect {
            x: native.x,
            y: native.y,
            width: native.width,
            height: native.height,
        })
    }

    fn persist_position(&self, position: VoiceOverlayPosition) -> Result<(), String> {
        let state = self.app.state::<ConfigState>();
        match state.as_ref() {
            Ok(store) => store
                .save_voice_position(position)
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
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
