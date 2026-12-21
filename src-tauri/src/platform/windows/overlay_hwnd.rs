use std::{
    cell::{Cell, RefCell},
    io, ptr,
};

use serde::Serialize;
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    System::Power::{
        RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification, HPOWERNOTIFY,
    },
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            EnableWindow, GetCapture, IsWindowEnabled, ReleaseCapture, SetCapture,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            FindWindowExW, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
            GetWindowThreadProcessId, IsWindowVisible, KillTimer, LoadCursorW, PostMessageW,
            SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, DEVICE_NOTIFY_WINDOW_HANDLE,
            EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, HTBORDER, HTCAPTION, HTCLIENT, HTTRANSPARENT,
            HWND_TOPMOST, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, OBJID_WINDOW,
            PBT_APMRESUMEAUTOMATIC, SPI_SETWORKAREA, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
            WINEVENT_OUTOFCONTEXT, WM_ACTIVATE, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED,
            WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
            WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
            WM_NCLBUTTONUP, WM_NCMOUSEMOVE, WM_POWERBROADCAST, WM_SETCURSOR, WM_SETTINGCHANGE,
            WM_TIMER, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
};

use crate::overlay::layout::{
    edit_surface_top_logical, normalize_dpi, recompute_for_dpi_change, top_offset_physical_px,
    LogicalSize, PhysicalRect, BASE_DPI, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
    EDIT_QUICK_LOCK_BUTTON_LOGICAL_RECT,
};

const PASS_THROUGH: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT;
const PINNED_STYLE: u32 = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
const STATIONARY: u32 = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
const RESTORE_MESSAGE: u32 = WM_APP + 1;
const REFRESH_MULTI_GEOMETRY_MESSAGE: u32 = WM_APP + 2;
const SUBCLASS_ID: usize = 1;
const DRAG_SAVE_TIMER_ID: usize = 101;
const DRAG_SAVE_DEBOUNCE_MS: u32 = 300;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy)]
enum Recovery {
    Show,
    Foreground,
    Display,
    Dpi,
    Resume,
    Manual,
}

fn needs_reflow(reason: Recovery, lyrics: bool, multi_layout: bool, dragging: bool) -> bool {
    if lyrics && dragging {
        return false;
    }
    matches!(reason, Recovery::Display)
        || ((lyrics || multi_layout) && matches!(reason, Recovery::Dpi | Recovery::Resume))
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recoveries {
    pub show: u32,
    pub foreground: u32,
    pub display: u32,
    pub dpi: u32,
    pub resume: u32,
    pub manual: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct QuickLockInteraction {
    pressed: bool,
}

impl QuickLockInteraction {
    fn on_lbutton_down(
        &mut self,
        rect: RECT,
        point: POINT,
        dpi: u32,
        user_scale: f64,
        top_offset: f64,
    ) -> bool {
        let hit = classify_edit_hit(rect, point, dpi, user_scale, top_offset)
            == EditHitZone::QuickLockButton;
        self.pressed = hit;
        hit
    }

    fn on_lbutton_up(
        &mut self,
        rect: RECT,
        point: POINT,
        dpi: u32,
        user_scale: f64,
        top_offset: f64,
    ) -> bool {
        if !self.pressed {
            return false;
        }
        self.pressed = false;
        classify_edit_hit(rect, point, dpi, user_scale, top_offset) == EditHitZone::QuickLockButton
    }

    fn cancel(&mut self) {
        self.pressed = false;
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct DragSaveTracker {
    drag_moved: bool,
    has_pending_save: bool,
}

impl DragSaveTracker {
    fn begin_drag(&mut self) {
        self.drag_moved = false;
    }

    fn on_drag_move(&mut self) {
        self.drag_moved = true;
        self.has_pending_save = true;
    }

    fn end_drag(&mut self, commit_if_moved: bool) -> bool {
        if commit_if_moved && self.drag_moved {
            self.has_pending_save = true;
        }
        self.drag_moved = false;
        self.has_pending_save
    }

    fn take_pending_save(&mut self) -> bool {
        let pending = self.has_pending_save;
        self.has_pending_save = false;
        pending
    }

    fn clear_pending_save(&mut self) {
        self.has_pending_save = false;
    }
}

#[derive(Clone, Copy)]
struct OverlayState {
    hwnd: HWND,
    foreground_hook: HWINEVENTHOOK,
    power_notification: HPOWERNOTIFY,
    ready: bool,
    locked: bool,
    previous_foreground_preserved: Option<bool>,
    activations: u32,
    recoveries: Recoveries,
    last_recovery_error: Option<u32>,
    drag_offset: Option<POINT>,
    drag_save: DragSaveTracker,
    drag_moves: u32,
    quick_lock: QuickLockInteraction,
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
    multi_layout_enabled: bool,
}

pub struct WindowCallbacks {
    pub on_position_committed: Box<dyn Fn(PhysicalRect)>,
    pub on_quick_lock: Box<dyn Fn()>,
    pub on_display_change: Box<dyn Fn()>,
}

// Setup, synchronous UI-thread calls and Win32 callbacks all run on the overlay window's UI thread.
thread_local! {
    static VOICE_STATE: Cell<Option<OverlayState>> = const { Cell::new(None) };
    static VOICE_CALLBACKS: RefCell<Option<WindowCallbacks>> = const { RefCell::new(None) };
    static LYRICS_STATE: Cell<Option<OverlayState>> = const { Cell::new(None) };
    static LYRICS_CALLBACKS: RefCell<Option<WindowCallbacks>> = const { RefCell::new(None) };
    static LYRICS_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

// Synchronous Win32 callbacks can nest when a window moves or changes style.
fn with_slot<T>(lyrics: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            LYRICS_ACTIVE.set(self.0);
        }
    }
    let _restore = Restore(LYRICS_ACTIVE.replace(lyrics));
    f()
}

pub(crate) fn for_voice<T>(f: impl FnOnce() -> T) -> T {
    with_slot(false, f)
}

#[cfg(test)]
#[test]
fn nested_lyrics_lock_targets_voice_and_restores_the_lyrics_slot() {
    for_lyrics(|| {
        assert!(LYRICS_ACTIVE.get());
        for_voice(|| assert!(!LYRICS_ACTIVE.get()));
        assert!(LYRICS_ACTIVE.get());
    });
    assert!(!LYRICS_ACTIVE.get());
}

pub(crate) fn for_lyrics<T>(f: impl FnOnce() -> T) -> T {
    with_slot(true, f)
}

fn native_state() -> &'static std::thread::LocalKey<Cell<Option<OverlayState>>> {
    if LYRICS_ACTIVE.get() {
        &LYRICS_STATE
    } else {
        &VOICE_STATE
    }
}

fn native_callbacks() -> &'static std::thread::LocalKey<RefCell<Option<WindowCallbacks>>> {
    if LYRICS_ACTIVE.get() {
        &LYRICS_CALLBACKS
    } else {
        &VOICE_CALLBACKS
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSnapshot {
    pub ready: bool,
    pub locked: bool,
    pub visible: bool,
    pub previous_foreground_preserved: Option<bool>,
    pub activations: u32,
    pub recoveries: Recoveries,
    pub last_recovery_error: Option<u32>,
    pub drag_moves: u32,
    pub ex_style: String,
    pub transparent: bool,
    pub layered: bool,
    pub tool_window: bool,
    pub app_window: bool,
    pub no_activate: bool,
    pub topmost: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

pub fn is_overlay_thread() -> bool {
    VOICE_STATE.get().is_some()
}

fn probe() -> Result<OverlayState> {
    native_state().get().ok_or_else(|| "悬浮窗不存在".into())
}

fn update(change: impl FnOnce(&mut OverlayState)) {
    if let Some(mut state) = native_state().get() {
        change(&mut state);
        native_state().set(Some(state));
    }
}

fn ready_probe() -> Result<OverlayState> {
    let state = probe()?;
    if state.ready {
        Ok(state)
    } else {
        Err("悬浮窗页面尚未就绪".into())
    }
}

fn context(operation: &str, error: io::Error) -> String {
    format!("{operation}失败：{error}")
}

pub(crate) fn initialize(
    hwnd: HWND,
    base_logical: LogicalSize,
    user_scale: f64,
    callbacks: WindowCallbacks,
) -> Result<()> {
    // Only the app's own top-level HWND is subclassed or modified.
    if visible(hwnd) {
        return Err("悬浮窗须以隐藏状态创建".into());
    }
    apply_style(hwnd, true).map_err(|error| context("初始化锁定样式", error))?;
    disable_webview_input(hwnd)?;

    // SAFETY: The HWND belongs to this GUI thread and all callbacks share its lifetime.
    unsafe {
        if SetWindowSubclass(
            hwnd,
            Some(overlay_proc),
            SUBCLASS_ID,
            usize::from(LYRICS_ACTIVE.get()),
        ) == 0
        {
            return Err(context("注册悬浮窗消息", io::Error::last_os_error()));
        }

        let foreground_hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            ptr::null_mut(),
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if foreground_hook.is_null() {
            let error = io::Error::last_os_error();
            RemoveWindowSubclass(hwnd, Some(overlay_proc), SUBCLASS_ID);
            return Err(context("订阅前台窗口变化", error));
        }

        let power_notification =
            RegisterSuspendResumeNotification(hwnd, DEVICE_NOTIFY_WINDOW_HANDLE);
        if power_notification == 0 {
            let error = io::Error::last_os_error();
            UnhookWinEvent(foreground_hook);
            RemoveWindowSubclass(hwnd, Some(overlay_proc), SUBCLASS_ID);
            return Err(context("订阅系统休眠恢复", error));
        }

        native_state().set(Some(OverlayState {
            hwnd,
            foreground_hook,
            power_notification,
            ready: false,
            locked: true,
            previous_foreground_preserved: None,
            activations: 0,
            recoveries: Recoveries::default(),
            last_recovery_error: None,
            drag_offset: None,
            drag_save: DragSaveTracker::default(),
            drag_moves: 0,
            quick_lock: QuickLockInteraction::default(),
            base_logical,
            user_scale,
            top_offset_logical: EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
            multi_layout_enabled: false,
        }));
        native_callbacks().with(|slot| *slot.borrow_mut() = Some(callbacks));
    }
    Ok(())
}

fn disable_webview_input(hwnd: HWND) -> Result<()> {
    let class: Vec<u16> = "WRY_WEBVIEW\0".encode_utf16().collect();
    let mut owner = 0;
    // SAFETY: Find only the immediate Wry child of this overlay and check ownership before changing it.
    unsafe {
        let child = FindWindowExW(hwnd, ptr::null_mut(), class.as_ptr(), ptr::null());
        if child.is_null() {
            return Err("缺少悬浮窗的 WebView 渲染子窗口".into());
        }
        GetWindowThreadProcessId(child, &mut owner);
        if owner != std::process::id() {
            return Err("悬浮窗的 WebView 渲染子窗口不属于本进程".into());
        }
        // Leave rendering and IPC active; route mouse input to the non-activating top-level HWND.
        EnableWindow(child, 0);
        if IsWindowEnabled(child) != 0 {
            return Err("禁用悬浮窗 WebView 子窗口的输入失败".into());
        }
    }
    Ok(())
}

pub fn is_ready() -> bool {
    native_state().get().is_some_and(|state| state.ready)
}

pub fn set_multi_layout_enabled(enabled: bool) {
    update(|state| state.multi_layout_enabled = enabled);
}

pub fn has_pending_drag() -> bool {
    native_state()
        .get()
        .is_some_and(|state| state.drag_save.has_pending_save)
}

pub fn mark_ready(show_now: bool) -> Result<()> {
    let state = probe()?;
    if !state.ready {
        update(|s| s.ready = true);
    }
    if show_now {
        set_visible(true)
    } else {
        Ok(())
    }
}

pub fn apply_layout_bounds(
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
    bounds: PhysicalRect,
) -> Result<()> {
    let _ = probe()?;
    update(|s| {
        s.base_logical = base_logical;
        s.user_scale = user_scale;
        s.top_offset_logical = top_offset_logical;
    });
    set_bounds(bounds)
}

pub fn set_layout_metrics(base_logical: LogicalSize, user_scale: f64) -> Result<()> {
    let state = probe()?;
    update(|s| {
        s.base_logical = base_logical;
        s.user_scale = user_scale;
    });
    let current = rect(state.hwnd).map_err(|error| context("读取窗口位置", error))?;
    let dpi = window_dpi(state.hwnd);
    let next = recompute_for_dpi_change(current.left, current.top, base_logical, user_scale, dpi);
    set_bounds(next)
}

pub fn cancel_pending_drag_save() {
    if let Some(state) = native_state().get() {
        // SAFETY: KillTimer on our own HWND is safe even if the timer is inactive.
        unsafe { KillTimer(state.hwnd, DRAG_SAVE_TIMER_ID) };
        update(|s| s.drag_save.clear_pending_save());
    }
}

pub(crate) fn flush_completed_drag_save() -> bool {
    native_state()
        .get()
        .is_some_and(|state| state.drag_offset.is_none())
        && flush_pending_drag_save()
}

pub fn flush_pending_drag_save() -> bool {
    let Some(state) = native_state().get() else {
        return false;
    };
    commit_pending_drag_save(state.hwnd)
}

pub fn set_bounds(bounds: PhysicalRect) -> Result<()> {
    let state = probe()?;
    // SAFETY: Move and resize only the app's own overlay HWND without activation.
    check(unsafe {
        SetWindowPos(
            state.hwnd,
            ptr::null_mut(),
            bounds.x,
            bounds.y,
            bounds.width.max(1),
            bounds.height.max(1),
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    })
    .map_err(|error| context("更新悬浮窗位置与尺寸", error))
}

pub fn snapshot() -> Result<NativeSnapshot> {
    let state = probe()?;
    let hwnd = state.hwnd;
    let style = ex_style(hwnd).map_err(|error| context("读取扩展样式", error))?;
    let rect = rect(hwnd).map_err(|error| context("读取窗口位置", error))?;
    let dpi = window_dpi(hwnd);
    Ok(NativeSnapshot {
        ready: state.ready,
        locked: state.locked,
        visible: visible(hwnd),
        previous_foreground_preserved: state.previous_foreground_preserved,
        activations: state.activations,
        recoveries: state.recoveries,
        last_recovery_error: state.last_recovery_error,
        drag_moves: state.drag_moves,
        ex_style: format!("0x{style:08X}"),
        transparent: style & WS_EX_TRANSPARENT != 0,
        layered: style & WS_EX_LAYERED != 0,
        tool_window: style & WS_EX_TOOLWINDOW != 0,
        app_window: style & WS_EX_APPWINDOW != 0,
        no_activate: style & WS_EX_NOACTIVATE != 0,
        topmost: style & WS_EX_TOPMOST != 0,
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
        dpi,
    })
}

pub fn set_locked(locked: bool) -> Result<()> {
    let state = probe()?;
    // Leave pending position commits with the drag timer. A mode change only updates input style.
    if let Err(error) = apply_style(state.hwnd, locked) {
        let _ = apply_style(state.hwnd, state.locked);
        return Err(context("切换锁定样式", error));
    }
    end_drag(state.hwnd, false);
    update(|state| {
        state.locked = locked;
        state.quick_lock.cancel();
    });
    Ok(())
}

pub fn protective_hide() -> Result<()> {
    let state = probe()?;
    if visible(state.hwnd) {
        position(
            state.hwnd,
            ptr::null_mut(),
            0,
            0,
            STATIONARY | SWP_NOZORDER | SWP_HIDEWINDOW,
        )
        .map_err(|error| context("保护性隐藏悬浮窗", error))?;
    }
    end_drag(state.hwnd, false);
    update(|s| s.quick_lock.cancel());
    Ok(())
}

pub fn set_visible(show: bool) -> Result<()> {
    let state = ready_probe()?;
    let currently_visible = visible(state.hwnd);
    if show == currently_visible {
        if !show && state.drag_offset.is_some() {
            end_drag(state.hwnd, false);
        }
        return Ok(());
    }
    if show {
        let previous = foreground();
        let was_first_show = state.previous_foreground_preserved.is_none();
        recover(state, Recovery::Show).map_err(|error| context("显示悬浮窗", error))?;
        if was_first_show {
            let preserved = foreground() == previous;
            update(|s| s.previous_foreground_preserved = Some(preserved));
        }
        Ok(())
    } else {
        position(
            state.hwnd,
            ptr::null_mut(),
            0,
            0,
            STATIONARY | SWP_NOZORDER | SWP_HIDEWINDOW,
        )
        .map_err(|error| context("隐藏悬浮窗", error))?;
        end_drag(state.hwnd, false);
        Ok(())
    }
}

pub fn recover_manually() -> Result<()> {
    let state = ready_probe()?;
    recover(state, Recovery::Manual).map_err(|error| context("恢复置顶", error))
}

fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: The live HWND belongs to this GUI thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        BASE_DPI
    } else {
        dpi
    }
}

fn screen_point(lparam: LPARAM) -> POINT {
    POINT {
        x: lparam as i16 as i32,
        y: (lparam >> 16) as i16 as i32,
    }
}

fn client_to_screen(bounds: RECT, lparam: LPARAM) -> POINT {
    let rel = screen_point(lparam);
    POINT {
        x: bounds.left.saturating_add(rel.x),
        y: bounds.top.saturating_add(rel.y),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditHitZone {
    QuickLockButton,
    DragArea,
    Transparent,
    Border,
}

fn quick_lock_button_rect(rect: RECT, dpi: u32, user_scale: f64, surface_top: f64) -> RECT {
    let scale = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    let effective_dpi = normalize_dpi(dpi);
    let to_px = |dip: f64| -> i32 {
        (dip * scale * f64::from(effective_dpi) / f64::from(BASE_DPI)).round() as i32
    };
    let button = EDIT_QUICK_LOCK_BUTTON_LOGICAL_RECT;
    let left = rect
        .left
        .saturating_add(to_px(button.x))
        .clamp(rect.left, rect.right);
    let right = rect
        .left
        .saturating_add(to_px(button.x + button.width))
        .clamp(left, rect.right);
    let top = rect
        .top
        .saturating_add(to_px(surface_top + button.y))
        .clamp(rect.top, rect.bottom);
    let bottom = rect
        .top
        .saturating_add(to_px(surface_top + button.y + button.height))
        .clamp(top, rect.bottom);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn classify_edit_hit(
    rect: RECT,
    point: POINT,
    dpi: u32,
    user_scale: f64,
    top_offset: f64,
) -> EditHitZone {
    if point.x < rect.left || point.x >= rect.right || point.y < rect.top || point.y >= rect.bottom
    {
        return EditHitZone::Border;
    }
    let surface_top = edit_surface_top_logical(top_offset);
    if point.y
        < rect
            .top
            .saturating_add(top_offset_physical_px(surface_top, user_scale, dpi))
    {
        return EditHitZone::Transparent;
    }
    let button = quick_lock_button_rect(rect, dpi, user_scale, surface_top);
    if point.x >= button.left
        && point.x < button.right
        && point.y >= button.top
        && point.y < button.bottom
    {
        EditHitZone::QuickLockButton
    } else {
        EditHitZone::DragArea
    }
}

fn begin_drag(hwnd: HWND, point: POINT) -> io::Result<()> {
    let rect = rect(hwnd)?;
    // Pause any pending debounced save while dragging without losing `has_pending_save`.
    // SAFETY: KillTimer on our own HWND is safe even if timer is inactive.
    unsafe { KillTimer(hwnd, DRAG_SAVE_TIMER_ID) };
    update(|state| {
        state.drag_offset = Some(POINT {
            x: point.x - rect.left,
            y: point.y - rect.top,
        });
        state.drag_save.begin_drag();
    });
    // SAFETY: Capture is requested on the GUI thread for the app's own drag gesture.
    unsafe { SetCapture(hwnd) };
    Ok(())
}

fn move_drag(hwnd: HWND, offset: POINT) -> io::Result<()> {
    let cursor = cursor()?;
    position(
        hwnd,
        ptr::null_mut(),
        cursor.x - offset.x,
        cursor.y - offset.y,
        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
    )?;
    update(|state| {
        state.drag_save.on_drag_move();
        state.drag_moves = state.drag_moves.saturating_add(1);
    });
    Ok(())
}

fn end_drag(hwnd: HWND, commit_if_moved: bool) {
    let mut should_schedule = false;
    update(|state| {
        state.drag_offset = None;
        should_schedule = state.drag_save.end_drag(commit_if_moved);
    });
    // SAFETY: Release capture only if this thread's own overlay still holds it.
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
    if should_schedule {
        // SAFETY: One-shot 300ms debounce timer on our own HWND; killed immediately on fire.
        unsafe { SetTimer(hwnd, DRAG_SAVE_TIMER_ID, DRAG_SAVE_DEBOUNCE_MS, None) };
    }
}

fn commit_pending_drag_save(hwnd: HWND) -> bool {
    // SAFETY: Kill one-shot timer on fire/flush; never leave periodic timers running.
    unsafe { KillTimer(hwnd, DRAG_SAVE_TIMER_ID) };
    let mut had_pending = false;
    update(|state| {
        had_pending = state.drag_save.take_pending_save();
    });
    if !had_pending {
        return false;
    }
    if let Ok(bounds) = rect(hwnd) {
        let physical = PhysicalRect {
            x: bounds.left,
            y: bounds.top,
            width: (bounds.right - bounds.left).max(1),
            height: (bounds.bottom - bounds.top).max(1),
        };
        native_callbacks().with(|slot| {
            if let Some(callbacks) = slot.borrow().as_ref() {
                (callbacks.on_position_committed)(physical);
            }
        });
    }
    true
}

fn recover(state: OverlayState, reason: Recovery) -> io::Result<()> {
    let show = matches!(reason, Recovery::Show);
    if !show && !visible(state.hwnd) {
        return Ok(());
    }

    let result = apply_style(state.hwnd, state.locked).and_then(|()| {
        let flags = if show {
            STATIONARY | SWP_SHOWWINDOW
        } else {
            STATIONARY
        };
        position(state.hwnd, HWND_TOPMOST, 0, 0, flags)
    });
    update(|state| match &result {
        Ok(()) => {
            state.last_recovery_error = None;
            let count = match reason {
                Recovery::Show => &mut state.recoveries.show,
                Recovery::Foreground => &mut state.recoveries.foreground,
                Recovery::Display => &mut state.recoveries.display,
                Recovery::Dpi => &mut state.recoveries.dpi,
                Recovery::Resume => &mut state.recoveries.resume,
                Recovery::Manual => &mut state.recoveries.manual,
            };
            *count = count.saturating_add(1);
        }
        Err(error) => state.last_recovery_error = error.raw_os_error().map(|code| code as u32),
    });
    result
}

unsafe extern "system" fn on_foreground(
    hook: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    for state in [VOICE_STATE.get(), LYRICS_STATE.get()]
        .into_iter()
        .flatten()
    {
        if hook == state.foreground_hook && object == OBJID_WINDOW && child == 0 {
            // SAFETY: Queue work for the owning window; no work runs inside the event callback.
            unsafe { PostMessageW(state.hwnd, RESTORE_MESSAGE, 0, 0) };
        }
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    lyrics_slot: usize,
) -> LRESULT {
    with_slot(lyrics_slot != 0, || {
        overlay_message(hwnd, message, wparam, lparam, subclass)
    })
}

fn overlay_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
) -> LRESULT {
    if let Some(state) = native_state()
        .get()
        .filter(|state| state.ready && !state.locked)
    {
        match message {
            // Non-client hit targets bypass WebView2's click-to-focus path.
            WM_NCHITTEST => {
                if let Ok(bounds) = rect(hwnd) {
                    let hit = match classify_edit_hit(
                        bounds,
                        screen_point(lparam),
                        window_dpi(hwnd),
                        state.user_scale,
                        state.top_offset_logical,
                    ) {
                        EditHitZone::QuickLockButton => HTCLIENT as LRESULT,
                        EditHitZone::DragArea => HTCAPTION as LRESULT,
                        EditHitZone::Transparent => HTTRANSPARENT as LRESULT,
                        EditHitZone::Border => HTBORDER as LRESULT,
                    };
                    return hit;
                }
            }
            WM_SETCURSOR => {
                let hit = lparam as u16 as u32;
                if hit == HTCAPTION {
                    // SAFETY: IDC_SIZEALL identifies a shared system cursor.
                    unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEALL)) };
                    return 1;
                }
                if hit == HTCLIENT {
                    // SAFETY: IDC_HAND identifies a shared system cursor.
                    unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_HAND)) };
                    return 1;
                }
            }
            WM_LBUTTONDOWN => {
                if let Ok(bounds) = rect(hwnd) {
                    let point = client_to_screen(bounds, lparam);
                    let mut interaction = state.quick_lock;
                    let pressed = interaction.on_lbutton_down(
                        bounds,
                        point,
                        window_dpi(hwnd),
                        state.user_scale,
                        state.top_offset_logical,
                    );
                    update(|s| s.quick_lock = interaction);
                    if pressed {
                        // SAFETY: Capture tracks pointer release even if the user moves off the button.
                        unsafe { SetCapture(hwnd) };
                    }
                }
                return 0;
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                if wparam == HTCAPTION as usize {
                    let _ = begin_drag(hwnd, screen_point(lparam));
                }
                return 0;
            }
            WM_MOUSEMOVE | WM_NCMOUSEMOVE => {
                if let Some(offset) = state.drag_offset {
                    let _ = move_drag(hwnd, offset);
                    return 0;
                }
            }
            WM_LBUTTONUP => {
                if state.drag_offset.is_some() {
                    end_drag(hwnd, true);
                    return 0;
                }
                if state.quick_lock.pressed {
                    // SAFETY: Release capture only if this thread's own overlay holds it.
                    unsafe {
                        if GetCapture() == hwnd {
                            ReleaseCapture();
                        }
                    }
                    let mut interaction = state.quick_lock;
                    let should_lock = rect(hwnd).is_ok_and(|bounds| {
                        let point = client_to_screen(bounds, lparam);
                        interaction.on_lbutton_up(
                            bounds,
                            point,
                            window_dpi(hwnd),
                            state.user_scale,
                            state.top_offset_logical,
                        )
                    });
                    if !should_lock {
                        interaction.cancel();
                    }
                    update(|s| s.quick_lock = interaction);
                    if should_lock {
                        native_callbacks().with(|slot| {
                            if let Some(callbacks) = slot.borrow().as_ref() {
                                (callbacks.on_quick_lock)();
                            }
                        });
                    }
                    return 0;
                }
            }
            WM_NCLBUTTONUP => end_drag(hwnd, true),
            WM_CANCELMODE => {
                update(|s| s.quick_lock.cancel());
                end_drag(hwnd, false);
            }
            WM_CAPTURECHANGED => {
                update(|s| s.quick_lock.cancel());
                let should_commit = state.drag_save.drag_moved;
                end_drag(hwnd, should_commit);
            }
            _ => (),
        }
    }

    match message {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ACTIVATE if (wparam & 0xffff) != 0 => {
            update(|state| state.activations = state.activations.saturating_add(1));
        }
        WM_TIMER if wparam == DRAG_SAVE_TIMER_ID => {
            let _ = commit_pending_drag_save(hwnd);
            return 0;
        }
        WM_DPICHANGED => {
            if let Some(state) = native_state().get() {
                let new_dpi = (wparam & 0xffff) as u32;
                if new_dpi > 0 {
                    if LYRICS_ACTIVE.get() {
                        if state.drag_offset.is_none() && !state.drag_save.has_pending_save {
                            // SAFETY: Defer reflow to the owning HWND outside this DPI callback.
                            unsafe { PostMessageW(hwnd, REFRESH_MULTI_GEOMETRY_MESSAGE, 0, 0) };
                        }
                        return 0;
                    }
                    if state.multi_layout_enabled && !state.drag_save.has_pending_save {
                        // A layout move already carries target-DPI bounds. Recheck
                        // geometry after SetWindowPos returns, outside its callbacks.
                        // SAFETY: Post only to the overlay's own window.
                        unsafe { PostMessageW(hwnd, REFRESH_MULTI_GEOMETRY_MESSAGE, 0, 0) };
                        return 0;
                    }
                    let (target_x, target_y) = if state.multi_layout_enabled {
                        rect(hwnd).map_or((0, 0), |rect| (rect.left, rect.top))
                    } else if lparam != 0 {
                        // SAFETY: Win32 passes a valid suggested RECT pointer in lparam for WM_DPICHANGED.
                        let suggested = unsafe { *(lparam as *const RECT) };
                        (suggested.left, suggested.top)
                    } else if let Ok(current) = rect(hwnd) {
                        (current.left, current.top)
                    } else {
                        (0, 0)
                    };
                    let resized = recompute_for_dpi_change(
                        target_x,
                        target_y,
                        state.base_logical,
                        state.user_scale,
                        new_dpi,
                    );
                    let _ = set_bounds(resized);
                    let _ = recover(state, Recovery::Dpi);
                    return 0;
                }
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Clean up any pending debounce timer on window teardown.
            unsafe { KillTimer(hwnd, DRAG_SAVE_TIMER_ID) };
            native_callbacks().with(|slot| *slot.borrow_mut() = None);
            if let Some(state) = native_state().take() {
                // SAFETY: Subscriptions were installed on this thread for this HWND.
                unsafe {
                    UnhookWinEvent(state.foreground_hook);
                    UnregisterSuspendResumeNotification(state.power_notification);
                }
            }
            // SAFETY: Remove this exact subclass from the HWND receiving WM_NCDESTROY.
            unsafe { RemoveWindowSubclass(hwnd, Some(overlay_proc), subclass) };
        }
        _ => (),
    }

    // SAFETY: Continue the subclass chain with the original Win32 message.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    let reason = match message {
        RESTORE_MESSAGE => Some(Recovery::Foreground),
        REFRESH_MULTI_GEOMETRY_MESSAGE => Some(Recovery::Dpi),
        WM_DISPLAYCHANGE => Some(Recovery::Display),
        WM_SETTINGCHANGE if wparam == SPI_SETWORKAREA as usize => Some(Recovery::Display),
        WM_POWERBROADCAST if wparam == PBT_APMRESUMEAUTOMATIC as usize => Some(Recovery::Resume),
        _ => None,
    };
    if let (Some(reason), Some(state)) = (reason, native_state().get()) {
        if state.ready && state.hwnd == hwnd {
            if needs_reflow(
                reason,
                LYRICS_ACTIVE.get(),
                state.multi_layout_enabled,
                state.drag_offset.is_some() || state.drag_save.has_pending_save,
            ) {
                native_callbacks().with(|slot| {
                    if let Some(callbacks) = slot.borrow().as_ref() {
                        (callbacks.on_display_change)();
                    }
                });
            }
            let _ = recover(state, reason);
        }
    }
    result
}

fn locked_style(current: u32, locked: bool) -> u32 {
    let base = (current & !(PASS_THROUGH | WS_EX_APPWINDOW)) | PINNED_STYLE;
    if locked {
        base | PASS_THROUGH
    } else {
        base
    }
}

fn verify_style(actual: u32, locked: bool) -> bool {
    let has_pinned = (actual & PINNED_STYLE) == PINNED_STYLE;
    let has_no_appwindow = (actual & WS_EX_APPWINDOW) == 0;
    let pass_through_matches = if locked {
        (actual & PASS_THROUGH) == PASS_THROUGH
    } else {
        (actual & PASS_THROUGH) == 0
    };
    has_pinned && has_no_appwindow && pass_through_matches
}

fn apply_style(hwnd: HWND, locked: bool) -> io::Result<()> {
    let current = ex_style(hwnd)?;
    let desired = locked_style(current, locked);
    if desired != current {
        write_ex_style(hwnd, desired)?;
    }
    let verified = ex_style(hwnd)?;
    if !verify_style(verified, locked) {
        return Err(io::Error::other("窗口扩展样式复核未生效"));
    }
    Ok(())
}

fn ex_style(hwnd: HWND) -> io::Result<u32> {
    // SAFETY: Read the extended style from the owned HWND. Zero is a valid value.
    unsafe {
        SetLastError(0);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style == 0 && GetLastError() != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(style as u32)
    }
}

fn write_ex_style(hwnd: HWND, style: u32) -> io::Result<()> {
    // SAFETY: Change only the extended style of the owned HWND.
    unsafe {
        SetLastError(0);
        if SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize) == 0 && GetLastError() != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    position(
        hwnd,
        ptr::null_mut(),
        0,
        0,
        STATIONARY | SWP_NOZORDER | SWP_FRAMECHANGED,
    )
}

fn position(hwnd: HWND, after: HWND, x: i32, y: i32, flags: u32) -> io::Result<()> {
    // SAFETY: Change position or visibility of the owned HWND without requesting activation.
    check(unsafe { SetWindowPos(hwnd, after, x, y, 0, 0, flags) })
}

fn visible(hwnd: HWND) -> bool {
    // SAFETY: This is a read-only query of the owned HWND.
    unsafe { IsWindowVisible(hwnd) != 0 }
}

fn foreground() -> HWND {
    // SAFETY: Query the foreground handle for comparison only.
    unsafe { GetForegroundWindow() }
}

fn rect(hwnd: HWND) -> io::Result<RECT> {
    let mut rect = Default::default();
    // SAFETY: Win32 writes a RECT into the provided storage.
    check(unsafe { GetWindowRect(hwnd, &mut rect) })?;
    Ok(rect)
}

fn cursor() -> io::Result<POINT> {
    let mut point = POINT::default();
    // SAFETY: During a local drag, Win32 writes the screen position into a POINT.
    check(unsafe { GetCursorPos(&mut point) })?;
    Ok(point)
}

fn check(result: i32) -> io::Result<()> {
    if result != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_modes_preserve_no_activate_and_skip_shell_switching() {
        for locked in [true, false] {
            let style = locked_style(WS_EX_APPWINDOW | WS_EX_TOPMOST, locked);
            assert_eq!(style & PINNED_STYLE, PINNED_STYLE);
            assert_eq!(style & WS_EX_APPWINDOW, 0);
            assert_eq!(style & WS_EX_TOPMOST, WS_EX_TOPMOST);
        }
    }

    #[test]
    fn repeated_transitions_clear_both_click_through_bits_when_unlocked() {
        let mut style = locked_style(0, true);
        for _ in 0..100 {
            style = locked_style(style, false);
            assert_eq!(style & PASS_THROUGH, 0);
            style = locked_style(style, true);
            assert_eq!(style & PASS_THROUGH, PASS_THROUGH);
        }
    }

    #[test]
    fn hit_test_retains_negative_monitor_coordinates() {
        let packed = ((-300i16 as u16 as u32) << 16) | (-180i16 as u16 as u32);
        let point = screen_point(packed as LPARAM);
        assert_eq!((point.x, point.y), (-180, -300));
    }

    #[test]
    fn edit_hit_distinguishes_quick_lock_button_and_drag_body_on_negative_monitor() {
        // Edit window logical size 216x188 at 100% DPI / 1.0 scale on negative monitor.
        let rect = RECT {
            left: -500,
            top: -200,
            right: -284,
            bottom: -12,
        };
        // Button rect is [left+140, left+208) x [top+10, top+30) = [-360, -292) x [-190, -170).
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -360, y: -190 }, 96, 1.0, 30.0),
            EditHitZone::QuickLockButton
        );
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -293, y: -171 }, 96, 1.0, 30.0),
            EditHitZone::QuickLockButton
        );
        // Half-open upper bounds are excluded (belong to DragArea).
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -292, y: -190 }, 96, 1.0, 30.0),
            EditHitZone::DragArea
        );
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -360, y: -170 }, 96, 1.0, 30.0),
            EditHitZone::DragArea
        );
        // One pixel before left/top of button is DragArea.
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -361, y: -190 }, 96, 1.0, 30.0),
            EditHitZone::DragArea
        );
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -360, y: -191 }, 96, 1.0, 30.0),
            EditHitZone::DragArea
        );
        // Outside window rect is Border.
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -284, y: -180 }, 96, 1.0, 30.0),
            EditHitZone::Border
        );
        assert_eq!(
            classify_edit_hit(rect, POINT { x: -400, y: -100 }, 96, 1.0, 30.0),
            EditHitZone::DragArea
        );

        // The shared slot adds only 46px above the framed edit surface.
        let rect_with_slot = RECT {
            bottom: rect.bottom + 46,
            ..rect
        };
        for (y, expected) in [
            (-190, EditHitZone::Transparent),
            (-155, EditHitZone::Transparent),
            (-154, EditHitZone::DragArea),
            (-145, EditHitZone::DragArea),
            (-144, EditHitZone::QuickLockButton),
            (-125, EditHitZone::QuickLockButton),
            (-124, EditHitZone::DragArea),
            (-116, EditHitZone::DragArea),
        ] {
            assert_eq!(
                classify_edit_hit(rect_with_slot, POINT { x: -360, y }, 96, 1.0, 76.0),
                expected,
                "y={y}"
            );
        }
        let button = POINT { x: -340, y: -134 };
        let mut interaction = QuickLockInteraction::default();
        assert!(interaction.on_lbutton_down(rect_with_slot, button, 96, 1.0, 76.0));
        assert!(interaction.on_lbutton_up(rect_with_slot, button, 96, 1.0, 76.0));
    }

    #[test]
    fn edit_hit_scales_accurately_across_dpi_and_user_scale_with_half_open_bounds() {
        for dpi in [96u32, 120, 144, 192] {
            for user_scale in [0.75f64, 1.0, 1.25, 1.5] {
                for (top_offset, surface_top) in [(30.0, 0.0), (76.0, 46.0)] {
                    let factor = user_scale * f64::from(dpi) / f64::from(BASE_DPI);
                    let origin_x = -800;
                    let origin_y = -300;
                    let width = (216.0 * factor).round() as i32;
                    let height = ((188.0 + surface_top) * factor).round() as i32;
                    let rect = RECT {
                        left: origin_x,
                        top: origin_y,
                        right: origin_x + width,
                        bottom: origin_y + height,
                    };
                    let expected_left = origin_x + (140.0 * factor).round() as i32;
                    let expected_right = origin_x + (208.0 * factor).round() as i32;
                    let expected_top = origin_y + ((10.0 + surface_top) * factor).round() as i32;
                    let expected_bottom = origin_y + ((30.0 + surface_top) * factor).round() as i32;
                    let expected_frame_top = origin_y + (surface_top * factor).round() as i32;
                    assert_eq!(
                        classify_edit_hit(
                            rect,
                            POINT {
                                x: origin_x,
                                y: expected_frame_top
                            },
                            dpi,
                            user_scale,
                            top_offset
                        ),
                        EditHitZone::DragArea
                    );
                    if surface_top > 0.0 {
                        assert_eq!(
                            classify_edit_hit(
                                rect,
                                POINT {
                                    x: origin_x,
                                    y: expected_frame_top - 1
                                },
                                dpi,
                                user_scale,
                                top_offset
                            ),
                            EditHitZone::Transparent
                        );
                    }

                    // Inclusive lower corner and inner max pixel hit the quick-lock button.
                    assert_eq!(
                        classify_edit_hit(
                            rect,
                            POINT {
                                x: expected_left,
                                y: expected_top
                            },
                            dpi,
                            user_scale,
                            top_offset
                        ),
                        EditHitZone::QuickLockButton,
                        "dpi={dpi}, scale={user_scale}"
                    );
                    assert_eq!(
                        classify_edit_hit(
                            rect,
                            POINT {
                                x: expected_right - 1,
                                y: expected_bottom - 1
                            },
                            dpi,
                            user_scale,
                            top_offset
                        ),
                        EditHitZone::QuickLockButton,
                        "dpi={dpi}, scale={user_scale}"
                    );

                    // Exclusive upper bounds and just-before lower bounds fall into DragArea.
                    for miss in [
                        POINT {
                            x: expected_left - 1,
                            y: expected_top,
                        },
                        POINT {
                            x: expected_left,
                            y: expected_top - 1,
                        },
                        POINT {
                            x: expected_right,
                            y: expected_top,
                        },
                        POINT {
                            x: expected_left,
                            y: expected_bottom,
                        },
                    ] {
                        assert_eq!(
                            classify_edit_hit(rect, miss, dpi, user_scale, top_offset),
                            EditHitZone::DragArea,
                            "dpi={dpi}, scale={user_scale}, point=({}, {})",
                            miss.x,
                            miss.y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn quick_lock_interaction_cancels_when_pointer_leaves_button_before_release() {
        let rect = RECT {
            left: 100,
            top: 50,
            right: 316,
            bottom: 238,
        };
        let inside_btn = POINT { x: 260, y: 68 };
        let on_drag_area = POINT { x: 150, y: 68 };
        let outside_window = POINT { x: 400, y: 68 };

        // Press inside + release inside -> triggers quick lock.
        let mut interaction = QuickLockInteraction::default();
        assert!(interaction.on_lbutton_down(rect, inside_btn, 96, 1.0, 30.0));
        assert!(interaction.on_lbutton_up(rect, inside_btn, 96, 1.0, 30.0));
        assert!(!interaction.pressed);

        // Press inside + move to drag area + release -> does NOT trigger quick lock.
        assert!(interaction.on_lbutton_down(rect, inside_btn, 96, 1.0, 30.0));
        assert!(!interaction.on_lbutton_up(rect, on_drag_area, 96, 1.0, 30.0));
        assert!(!interaction.pressed);

        // Press inside + move outside window + release -> does NOT trigger quick lock.
        assert!(interaction.on_lbutton_down(rect, inside_btn, 96, 1.0, 30.0));
        assert!(!interaction.on_lbutton_up(rect, outside_window, 96, 1.0, 30.0));
        assert!(!interaction.pressed);

        // Press outside button + release inside button -> does NOT trigger quick lock.
        assert!(!interaction.on_lbutton_down(rect, on_drag_area, 96, 1.0, 30.0));
        assert!(!interaction.on_lbutton_up(rect, inside_btn, 96, 1.0, 30.0));

        // Cancel clears pending pressed state.
        assert!(interaction.on_lbutton_down(rect, inside_btn, 96, 1.0, 30.0));
        interaction.cancel();
        assert!(!interaction.on_lbutton_up(rect, inside_btn, 96, 1.0, 30.0));
    }

    #[test]
    fn lyrics_dpi_and_resume_reflow_without_voice_layout_or_display_change() {
        for reason in [Recovery::Dpi, Recovery::Resume] {
            assert!(needs_reflow(reason, true, false, false));
            assert!(!needs_reflow(reason, true, false, true));
            assert!(!needs_reflow(reason, false, false, false));
        }
    }

    #[test]
    fn drag_save_tracker_preserves_pending_save_across_no_move_click_and_supports_flush() {
        let mut tracker = DragSaveTracker::default();

        // Drag with movement schedules debounced save.
        tracker.begin_drag();
        tracker.on_drag_move();
        assert!(tracker.end_drag(true));
        assert!(tracker.has_pending_save);

        // Subsequent click without movement before timer fires must NOT drop pending save.
        tracker.begin_drag();
        assert!(tracker.has_pending_save);
        assert!(tracker.end_drag(true));
        assert!(tracker.has_pending_save);

        // Flushing commits pending save once and clears it.
        assert!(tracker.take_pending_save());
        assert!(!tracker.has_pending_save);
        assert!(!tracker.take_pending_save());

        // Plain no-move click with no prior pending save does not schedule anything.
        tracker.begin_drag();
        assert!(!tracker.end_drag(true));
        assert!(!tracker.has_pending_save);
    }

    #[test]
    fn verify_style_checks_pinned_and_pass_through_bits() {
        let locked = locked_style(0, true);
        let unlocked = locked_style(0, false);
        assert!(verify_style(locked, true));
        assert!(!verify_style(locked, false));
        assert!(verify_style(unlocked, false));
        assert!(!verify_style(unlocked, true));
        assert!(!verify_style(locked | WS_EX_APPWINDOW, true));
    }
}
