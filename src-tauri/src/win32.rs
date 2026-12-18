use std::{cell::Cell, io, ptr};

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
            GetWindowThreadProcessId, IsWindowVisible, LoadCursorW, PostMessageW, SetCursor,
            SetWindowLongPtrW, SetWindowPos, DEVICE_NOTIFY_WINDOW_HANDLE, EVENT_SYSTEM_FOREGROUND,
            GWL_EXSTYLE, HTBORDER, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, IDC_SIZEALL,
            MA_NOACTIVATE, OBJID_WINDOW, PBT_APMRESUMEAUTOMATIC, SPI_SETWORKAREA, SWP_FRAMECHANGED,
            SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
            WINEVENT_OUTOFCONTEXT, WM_ACTIVATE, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED,
            WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
            WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
            WM_NCMOUSEMOVE, WM_POWERBROADCAST, WM_SETCURSOR, WM_SETTINGCHANGE, WS_EX_APPWINDOW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
};

const PASS_THROUGH: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT;
const PINNED_STYLE: u32 = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
const STATIONARY: u32 = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
const RESTORE_MESSAGE: u32 = WM_APP + 1;
const SUBCLASS_ID: usize = 1;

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

#[derive(Clone, Copy, Default, Serialize)]
struct Recoveries {
    show: u32,
    foreground: u32,
    display: u32,
    dpi: u32,
    resume: u32,
    manual: u32,
}

#[derive(Clone, Copy)]
struct Probe {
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
    drag_moves: u32,
}

// Setup, synchronous Tauri commands and Win32 callbacks all run on the window's UI thread.
thread_local! {
    static PROBE: Cell<Option<Probe>> = const { Cell::new(None) };
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    ready: bool,
    locked: bool,
    visible: bool,
    previous_foreground_preserved: Option<bool>,
    activations: u32,
    recoveries: Recoveries,
    last_recovery_error: Option<u32>,
    drag_moves: u32,
    ex_style: String,
    transparent: bool,
    layered: bool,
    tool_window: bool,
    app_window: bool,
    no_activate: bool,
    topmost: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
}

fn probe() -> Result<Probe> {
    PROBE.get().ok_or_else(|| "悬浮窗不存在".into())
}

fn update(change: impl FnOnce(&mut Probe)) {
    if let Some(mut state) = PROBE.get() {
        change(&mut state);
        PROBE.set(Some(state));
    }
}

fn ready_probe() -> Result<Probe> {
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

pub fn initialize(hwnd: HWND) -> Result<()> {
    // Only the app's own top-level HWND is subclassed or modified.
    if visible(hwnd) {
        return Err("悬浮窗须以隐藏状态创建".into());
    }
    apply_style(hwnd, true).map_err(|error| context("初始化锁定样式", error))?;
    disable_webview_input(hwnd)?;

    // SAFETY: The HWND belongs to this GUI thread and all callbacks share its lifetime.
    unsafe {
        if SetWindowSubclass(hwnd, Some(overlay_proc), SUBCLASS_ID, 0) == 0 {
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

        PROBE.set(Some(Probe {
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
            drag_moves: 0,
        }));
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

pub fn show_controls(hwnd: HWND) -> Result<()> {
    position(
        hwnd,
        ptr::null_mut(),
        0,
        0,
        STATIONARY | SWP_NOZORDER | SWP_SHOWWINDOW,
    )
    .map_err(|error| context("显示诊断窗口", error))
}

pub fn ready() -> Result<()> {
    let state = probe()?;
    if state.ready {
        return Ok(());
    }
    let previous = foreground();
    recover(state, Recovery::Show).map_err(|error| context("首次显示悬浮窗", error))?;
    let preserved = foreground() == previous;
    update(|state| {
        state.previous_foreground_preserved = Some(preserved);
        state.ready = true;
    });
    Ok(())
}

pub fn snapshot() -> Result<Snapshot> {
    let state = probe()?;
    let hwnd = state.hwnd;
    let style = ex_style(hwnd).map_err(|error| context("读取扩展样式", error))?;
    let rect = rect(hwnd).map_err(|error| context("读取窗口位置", error))?;
    // SAFETY: The live HWND belongs to the GUI thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    Ok(Snapshot {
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
    let state = ready_probe()?;
    if let Err(error) = apply_style(state.hwnd, locked) {
        let _ = apply_style(state.hwnd, state.locked);
        return Err(context("切换锁定样式", error));
    }
    end_drag(state.hwnd);
    update(|state| state.locked = locked);
    Ok(())
}

pub fn set_visible(show: bool) -> Result<()> {
    let state = ready_probe()?;
    if show {
        recover(state, Recovery::Show).map_err(|error| context("重新显示悬浮窗", error))
    } else {
        position(
            state.hwnd,
            ptr::null_mut(),
            0,
            0,
            STATIONARY | SWP_NOZORDER | SWP_HIDEWINDOW,
        )
        .map_err(|error| context("隐藏悬浮窗", error))?;
        end_drag(state.hwnd);
        Ok(())
    }
}

pub fn recover_manually() -> Result<()> {
    let state = ready_probe()?;
    recover(state, Recovery::Manual).map_err(|error| context("恢复置顶", error))
}

pub fn simulate_style_loss() -> Result<()> {
    let hwnd = ready_probe()?.hwnd;
    position(hwnd, HWND_NOTOPMOST, 0, 0, STATIONARY)
        .and_then(|()| write_ex_style(hwnd, ex_style(hwnd)? & !WS_EX_TOOLWINDOW))
        .map_err(|error| context("模拟置顶及工具窗口样式丢失", error))
}

fn screen_point(lparam: LPARAM) -> POINT {
    POINT {
        x: lparam as i16 as i32,
        y: (lparam >> 16) as i16 as i32,
    }
}

fn drag_hit(hwnd: HWND, point: POINT) -> io::Result<u32> {
    let rect = rect(hwnd)?;
    // SAFETY: The live HWND belongs to this GUI thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    let px = |dip| (dip * dpi + 48) / 96;
    // Match the fixed CSS drag strip: 8 DIP inset on each side, 21 DIP tall.
    let horizontal = (rect.left + px(8))..(rect.right - px(8));
    let vertical = (rect.top + px(8))..(rect.top + px(29));
    if horizontal.contains(&point.x) && vertical.contains(&point.y) {
        Ok(HTCAPTION)
    } else {
        Ok(HTBORDER)
    }
}

fn begin_drag(hwnd: HWND, point: POINT) -> io::Result<()> {
    let rect = rect(hwnd)?;
    update(|state| {
        state.drag_offset = Some(POINT {
            x: point.x - rect.left,
            y: point.y - rect.top,
        });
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
    update(|state| state.drag_moves = state.drag_moves.saturating_add(1));
    Ok(())
}

fn end_drag(hwnd: HWND) {
    update(|state| state.drag_offset = None);
    // SAFETY: Release capture only if this thread's own overlay still holds it.
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
}

fn recover(state: Probe, reason: Recovery) -> io::Result<()> {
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
    if let Some(state) = PROBE.get() {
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
    _: usize,
) -> LRESULT {
    if let Some(state) = PROBE.get().filter(|state| state.ready && !state.locked) {
        match message {
            // Non-client hit targets bypass WebView2's click-to-focus path.
            WM_NCHITTEST => {
                if let Ok(hit) = drag_hit(hwnd, screen_point(lparam)) {
                    return hit as LRESULT;
                }
            }
            WM_SETCURSOR if lparam as u16 as u32 == HTCAPTION => {
                // SAFETY: IDC_SIZEALL identifies a shared system cursor.
                unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEALL)) };
                return 1;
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
            WM_LBUTTONUP | WM_NCLBUTTONUP | WM_CANCELMODE => end_drag(hwnd),
            WM_CAPTURECHANGED => update(|state| state.drag_offset = None),
            _ => (),
        }
    }
    match message {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ACTIVATE if (wparam & 0xffff) != 0 => {
            update(|state| state.activations = state.activations.saturating_add(1));
        }
        WM_NCDESTROY => {
            if let Some(state) = PROBE.take() {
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
        WM_DISPLAYCHANGE => Some(Recovery::Display),
        WM_SETTINGCHANGE if wparam == SPI_SETWORKAREA as usize => Some(Recovery::Display),
        WM_DPICHANGED => Some(Recovery::Dpi),
        WM_POWERBROADCAST if wparam == PBT_APMRESUMEAUTOMATIC as usize => Some(Recovery::Resume),
        _ => None,
    };
    if let (Some(reason), Some(state)) = (reason, PROBE.get()) {
        if state.ready && state.hwnd == hwnd {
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

fn apply_style(hwnd: HWND, locked: bool) -> io::Result<()> {
    let current = ex_style(hwnd)?;
    let desired = locked_style(current, locked);
    if desired != current {
        write_ex_style(hwnd, desired)?;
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
}
