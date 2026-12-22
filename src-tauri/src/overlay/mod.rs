pub mod layout;
pub(crate) mod lyrics;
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
        ensure_rect_within_monitors, primary_monitor, primary_safe_placement,
        resolve_anchored_placement, resolve_drag_committed_placement, resolve_multi_drag_position,
        resolve_multi_layout_target, resolve_placement, should_overlay_be_visible,
        work_area_logical_height_for, LogicalSize, MultiLayoutTarget, PhysicalRect,
        ResolvedPlacement, ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL, BASE_DPI,
        DEFAULT_WORK_AREA_LOGICAL_HEIGHT, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        EDIT_WINDOW_MIN_LOGICAL_WIDTH, MAX_MULTI_OVERLAY_HEIGHT, SAFE_FALLBACK_LOGICAL_X,
        SAFE_FALLBACK_LOGICAL_Y,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multi_layout_geometry: Option<MultiLayoutGeometry>,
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
pub struct MultiLayoutGeometry {
    generation: u32,
    dpi: u32,
    work_area_logical_width: f64,
    work_area_logical_height: f64,
    anchor_top_logical: f64,
    anchor_bottom_logical: f64,
}

impl MultiLayoutGeometry {
    fn new(generation: u32, target: &MultiLayoutTarget) -> Self {
        let dpi = target.monitor.effective_dpi();
        let factor = f64::from(BASE_DPI) / f64::from(dpi);
        let work = target.monitor.work_area;
        let anchor_top = target.anchor_top_physical();
        Self {
            generation,
            dpi,
            work_area_logical_width: f64::from(work.width()) * factor,
            work_area_logical_height: f64::from(work.height()) * factor,
            anchor_top_logical: f64::from(anchor_top) * factor,
            anchor_bottom_logical: f64::from(work.height().saturating_sub(anchor_top)) * factor,
        }
    }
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
    /// 成员锚点相对窗口顶部的偏移（固定控制栏 + 可选的上方动态槽位）。
    pub(crate) top_offset_logical: f64,
    pub(crate) work_area_logical_height: i32,
    pub(crate) fell_back_to_primary: bool,
    multi_target: Option<MultiLayoutTarget>,
    multi_generation: u32,
    multi_layout_fits: bool,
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
            top_offset_logical: EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
            work_area_logical_height: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            fell_back_to_primary: false,
            multi_target: None,
            multi_generation: 0,
            multi_layout_fits: false,
        }
    }

    fn should_show(&self) -> bool {
        (!self.voice_config.multi_server.enabled || self.multi_layout_fits)
            && should_overlay_be_visible(
                self.voice_config.visible,
                self.locked,
                self.has_valid_data,
            )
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

    let (ready, should_show, was_visible) = {
        let mut guard = state
            .lock()
            .map_err(|_| "悬浮窗管理器状态不可用".to_string())?;
        guard.locked = locked;
        let show = guard.should_show();
        (guard.ready, show, guard.actually_visible)
    };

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

struct NativeLockOps;

impl LockTransitionOps for NativeLockOps {
    fn set_native_locked(&mut self, locked: bool) -> Result<(), String> {
        windows::set_locked(locked)
    }

    fn set_native_visible(&mut self, visible: bool) -> Result<(), String> {
        windows::set_visible(visible)
    }

    fn protective_hide(&mut self) -> Result<(), String> {
        windows::protective_hide()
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
        windows::overlay_hwnd::set_multi_layout_enabled(voice_config.multi_server.enabled);
        if voice_config.multi_server.enabled {
            return self.refresh_multi_layout(None);
        }

        let monitors = windows::enumerate_monitors();
        let saved = VoiceOverlayPosition {
            x: voice_config.x,
            y: voice_config.y,
            monitor_id: voice_config.monitor_id.clone(),
        };
        let resolved = layout::initial_voice_placement(
            &saved,
            base_logical,
            voice_config.scale,
            EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
            &monitors,
        );
        windows::apply_layout_bounds(
            base_logical,
            voice_config.scale,
            EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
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
            guard.should_show()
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
        let mut ops = NativeLockOps;
        let result = apply_lock_transition(&self.state, locked, &mut ops);
        if let Ok(snapshot) = self.snapshot() {
            let linked = lyrics::voice_lock_changed(&self.app, snapshot.voice.locked);
            self.emit_state(&snapshot);
            if result.is_ok() {
                linked?;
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
            store
                .save_voice_visibility(visible)
                .map_err(|error| error.to_string())?;
        }

        let should_show = {
            let mut guard = self.lock()?;
            guard.voice_config.visible = visible;
            guard.should_show()
        };

        apply_visibility_if_changed(&self.state, should_show, windows::set_visible)?;

        let snapshot = self.snapshot()?;
        self.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub async fn sync_config_geometry(&self, next_voice: VoiceOverlayConfig) -> Result<(), String> {
        let multi_layout =
            next_voice.multi_server.enabled || self.lock()?.voice_config.multi_server.enabled;
        if !multi_layout || windows::is_overlay_thread() {
            return self.sync_from_config(next_voice).map(|_| ());
        }
        // Tauri's async configuration commands run outside the HWND thread.
        let app = self.app.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        self.app
            .run_on_main_thread(move || {
                let result = app.state::<OverlayManager>().sync_from_config(next_voice);
                let _ = send.send(result.map(|_| ()));
            })
            .map_err(|error| error.to_string())?;
        receive.await.map_err(|error| error.to_string())?
    }

    fn sync_from_config(
        &self,
        next_voice: VoiceOverlayConfig,
    ) -> Result<OverlayStateSnapshot, String> {
        let (should_show, base_logical, scale_changed, position_changed, top_offset, mode_changed) = {
            let mut guard = self.lock()?;
            let scale_changed = (guard.voice_config.scale - next_voice.scale).abs() > f64::EPSILON;
            let position_changed = guard.voice_config.x != next_voice.x
                || guard.voice_config.y != next_voice.y
                || guard.voice_config.monitor_id != next_voice.monitor_id;
            let mode_changed =
                guard.voice_config.multi_server.enabled != next_voice.multi_server.enabled;
            if mode_changed
                || guard.voice_config.activity_feed_enabled != next_voice.activity_feed_enabled
            {
                guard.multi_generation = guard.multi_generation.wrapping_add(1);
            }
            if mode_changed {
                guard.multi_target = None;
                guard.multi_layout_fits = false;
                if !next_voice.multi_server.enabled {
                    guard.base_logical = LogicalSize::default();
                    guard.top_offset_logical = EDIT_HEADER_TOTAL_HEIGHT_LOGICAL;
                }
            }
            guard.voice_config = next_voice.clone();
            let show = guard.should_show();
            (
                show,
                guard.base_logical,
                scale_changed,
                position_changed,
                guard.top_offset_logical,
                mode_changed,
            )
        };

        if mode_changed {
            windows::overlay_hwnd::set_multi_layout_enabled(next_voice.multi_server.enabled);
        }
        if next_voice.multi_server.enabled {
            if position_changed || mode_changed {
                windows::cancel_pending_drag_save();
            }
            self.refresh_multi_layout(None)?;
            let snapshot = self.snapshot()?;
            self.emit_state(&snapshot);
            return Ok(snapshot);
        }

        if position_changed || scale_changed || mode_changed {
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
                top_offset,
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
        if self.lock()?.voice_config.multi_server.enabled {
            windows::cancel_pending_drag_save();
            let monitors = windows::enumerate_monitors();
            self.save_multi_position(VoiceOverlayPosition {
                x: SAFE_FALLBACK_LOGICAL_X,
                y: SAFE_FALLBACK_LOGICAL_Y,
                monitor_id: primary_monitor(&monitors).map(|monitor| monitor.id.clone()),
            })?;
            self.refresh_multi_layout(None)?;
            let snapshot = self.snapshot()?;
            self.emit_state(&snapshot);
            return Ok(snapshot);
        }

        let (base_logical, scale, top_offset) = {
            let guard = self.lock()?;
            (
                guard.base_logical,
                guard.voice_config.scale,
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

        windows::apply_layout_bounds(base_logical, scale, top_offset, resolved.physical_rect)?;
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
        layout_generation: Option<u32>,
    ) -> Result<(), String> {
        if !logical_width.is_finite() || !logical_height.is_finite() {
            return Err("悬浮窗尺寸参数无效".into());
        }
        let top_offset = top_offset_logical.unwrap_or(EDIT_HEADER_TOTAL_HEIGHT_LOGICAL);
        if !top_offset.is_finite() || top_offset < 0.0 {
            return Err("悬浮窗顶部偏移参数无效".into());
        }
        let next_size = LogicalSize {
            width: logical_width.clamp(EDIT_WINDOW_MIN_LOGICAL_WIDTH, 600.0),
            height: logical_height.clamp(48.0, 900.0),
        };
        if self.lock()?.voice_config.multi_server.enabled {
            let request = layout_generation
                .filter(|_| logical_height <= MAX_MULTI_OVERLAY_HEIGHT && logical_width <= 600.0)
                .filter(|_| {
                    matches!(
                        top_offset,
                        EDIT_HEADER_TOTAL_HEIGHT_LOGICAL | ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL
                    )
                })
                .map(|generation| (generation, next_size, top_offset));
            self.refresh_multi_layout(request)?;
            if let Ok(snapshot) = self.snapshot() {
                self.emit_state(&snapshot);
            }
            return Ok(());
        }
        if layout_generation.is_some() {
            // A multiserver measurement can still be in flight during a mode change.
            return Ok(());
        }
        let effective_top_offset = top_offset.clamp(EDIT_HEADER_TOTAL_HEIGHT_LOGICAL, 900.0);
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
                Some(guard.should_show())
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
                    guard.should_show()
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
        let (base_logical, scale, top_offset, multi_enabled) = {
            let Ok(guard) = self.state.lock() else {
                return;
            };
            (
                guard.base_logical,
                guard.voice_config.scale,
                guard.top_offset_logical,
                guard.voice_config.multi_server.enabled,
            )
        };
        let monitors = windows::enumerate_monitors();
        if multi_enabled {
            if let Some(position) = resolve_multi_drag_position(
                physical_rect,
                base_logical,
                scale,
                top_offset,
                &monitors,
            ) {
                if let Err(error) = self.save_multi_position(position) {
                    tracing::warn!(%error, "拖拽提交后保存多服悬浮窗位置失败");
                }
            } else if let Ok(mut guard) = self.state.lock() {
                guard.multi_generation = guard.multi_generation.wrapping_add(1);
            }
            self.handle_display_topology_change();
            return;
        }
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
        if self
            .state
            .lock()
            .is_ok_and(|state| state.voice_config.multi_server.enabled)
        {
            if let Err(error) = self.refresh_multi_layout(None) {
                tracing::warn!(%error, "显示器变化后更新多服悬浮窗几何失败");
            }
            if let Ok(snapshot) = self.snapshot() {
                self.emit_state(&snapshot);
            }
            return;
        }
        let monitors = windows::enumerate_monitors();
        let Some(current_rect) = self.current_physical_rect() else {
            return;
        };

        let (base_logical, voice_config, top_offset) = {
            let Ok(guard) = self.state.lock() else {
                return;
            };
            (
                guard.base_logical,
                guard.voice_config.clone(),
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
                top_offset,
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
        let target = guard.multi_target.as_ref();

        Ok(OverlayStateSnapshot {
            voice: VoiceOverlayRuntimeState {
                ready: native.ready,
                locked: guard.locked,
                user_visible: guard.voice_config.visible,
                actually_visible: native.visible,
                has_valid_data: guard.has_valid_data,
                monitor_id: target
                    .map(|target| target.monitor.id.clone())
                    .or_else(|| guard.voice_config.monitor_id.clone()),
                logical_x: target.map_or(guard.voice_config.x, |target| target.logical_x),
                logical_y: target.map_or(guard.voice_config.y, |target| target.logical_y),
                physical_x: native.x,
                physical_y: native.y,
                width: native.width,
                height: native.height,
                dpi: native.dpi,
                work_area_logical_height: target.map_or(work_area_logical_height, |target| {
                    target.monitor.work_area_logical_height()
                }),
                multi_layout_geometry: target
                    .map(|target| MultiLayoutGeometry::new(guard.multi_generation, target)),
                fell_back_to_primary: target.map_or(guard.fell_back_to_primary, |target| {
                    target.fell_back_to_primary
                }),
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
            registry: self
                .registry
                .list()
                .iter()
                .cloned()
                .map(|mut entry| {
                    if entry.id == registry::OverlayId::Lyrics {
                        entry.window_created =
                            self.app.get_webview_window(entry.window_label).is_some();
                    }
                    entry
                })
                .collect(),
        })
    }

    fn refresh_multi_layout(&self, request: Option<(u32, LogicalSize, f64)>) -> Result<(), String> {
        if windows::overlay_hwnd::has_pending_drag() {
            return Ok(());
        }
        let monitors = windows::enumerate_monitors();
        let (target, generation, old_size, old_offset, can_keep_old_layout, target_changed) = {
            let mut guard = self.lock()?;
            let voice = &guard.voice_config;
            let target = resolve_multi_layout_target(
                &VoiceOverlayPosition {
                    x: voice.x,
                    y: voice.y,
                    monitor_id: voice.monitor_id.clone(),
                },
                voice.scale,
                &monitors,
            );
            let same_screen = matches!(
                (&guard.multi_target, &target),
                (Some(old), Some(new)) if old.monitor.id == new.monitor.id
            );
            let target_changed = guard.multi_target != target;
            if target_changed {
                guard.multi_generation = guard.multi_generation.wrapping_add(1);
                guard.multi_target.clone_from(&target);
            }
            (
                target,
                guard.multi_generation,
                guard.base_logical,
                guard.top_offset_logical,
                same_screen && guard.multi_layout_fits,
                target_changed,
            )
        };
        let placement = target.as_ref().and_then(|target| {
            request
                .filter(|(requested, _, _)| *requested == generation)
                .and_then(|(_, size, offset)| {
                    target
                        .place(size, offset)
                        .map(|rect| (size, offset, rect, target.scale))
                })
                .or_else(|| {
                    can_keep_old_layout
                        .then(|| target.place(old_size, old_offset))
                        .flatten()
                        .map(|rect| (old_size, old_offset, rect, target.scale))
                })
        });
        if let Some((size, offset, rect, scale)) = placement {
            if !can_keep_old_layout
                || target_changed
                || size != old_size
                || offset != old_offset
                || self.current_physical_rect() != Some(rect)
            {
                windows::apply_layout_bounds(size, scale, offset, rect)?;
            }
            let mut guard = self.lock()?;
            guard.base_logical = size;
            guard.top_offset_logical = offset;
            guard.multi_layout_fits = true;
        } else {
            self.lock()?.multi_layout_fits = false;
        }
        let show = self.lock()?.should_show();
        apply_visibility_if_changed(&self.state, show, windows::set_visible)?;
        Ok(())
    }

    fn save_multi_position(&self, position: VoiceOverlayPosition) -> Result<(), String> {
        {
            let mut guard = self.lock()?;
            guard.voice_config.x = position.x;
            guard.voice_config.y = position.y;
            guard
                .voice_config
                .monitor_id
                .clone_from(&position.monitor_id);
            guard.multi_generation = guard.multi_generation.wrapping_add(1);
        }
        self.persist_position(position)
    }

    fn apply_protected_size(
        &self,
        next_size: LogicalSize,
        top_offset_logical: f64,
    ) -> Result<(), String> {
        let (scale, saved, previous_top_offset) = {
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
        windows::apply_layout_bounds(next_size, scale, top_offset_logical, resolved.physical_rect)?;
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
