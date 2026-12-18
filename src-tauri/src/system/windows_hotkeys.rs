use std::io;

use tauri::{AppHandle, Manager, WebviewWindow};
use windows_sys::Win32::{
    Foundation::{
        ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_HOTKEY_NOT_REGISTERED, HWND, LPARAM, LRESULT, WPARAM,
    },
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{WM_HOTKEY, WM_NCDESTROY},
    },
};

use super::hotkeys::{Hotkey, HotkeyBackend};

const SUBCLASS_ID: usize = 1;

pub(super) struct WindowsHotkeys {
    hwnd: isize,
}

impl WindowsHotkeys {
    pub(super) fn attach(window: &WebviewWindow) -> Result<Self, String> {
        let hwnd = window
            .hwnd()
            .map_err(|_| "无法取得设置窗口，无法注册快捷键")?
            .0;
        let context = Box::into_raw(Box::new(window.app_handle().clone()));
        // SAFETY: setup runs on this HWND's owning thread. WM_NCDESTROY releases the context.
        if unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, context as usize) } == 0
        {
            // SAFETY: A failed attachment leaves ownership with this function.
            drop(unsafe { Box::from_raw(context) });
            return Err("无法初始化全局快捷键".into());
        }
        Ok(Self {
            hwnd: hwnd as isize,
        })
    }
}

impl HotkeyBackend for WindowsHotkeys {
    fn register(&mut self, id: i32, hotkey: Hotkey) -> Result<(), String> {
        // SAFETY: Commands dispatch to the UI thread that owns the app's HWND.
        if unsafe {
            RegisterHotKey(
                self.hwnd as HWND,
                id,
                hotkey.modifiers | MOD_NOREPEAT,
                u32::from(hotkey.key),
            )
        } != 0
        {
            return Ok(());
        }
        let code = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32;
        if code == ERROR_HOTKEY_ALREADY_REGISTERED {
            Err(format!("快捷键 {hotkey} 已被其他程序或系统占用"))
        } else {
            Err(format!("无法注册快捷键 {hotkey}（Windows 错误 {code}）"))
        }
    }

    fn unregister(&mut self, id: i32) -> Result<(), String> {
        // SAFETY: This unregisters only an ID allocated on our own HWND and UI thread.
        if unsafe { UnregisterHotKey(self.hwnd as HWND, id) } != 0 {
            return Ok(());
        }
        let code = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32;
        if code == ERROR_HOTKEY_NOT_REGISTERED {
            Ok(())
        } else {
            Err(format!("无法注销快捷键（Windows 错误 {code}）"))
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    context: usize,
) -> LRESULT {
    if message == WM_HOTKEY {
        // SAFETY: The context remains owned by the subclass until WM_NCDESTROY.
        let app = unsafe { &*(context as *const AppHandle) };
        let consumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::handle_hotkey(app, wparam as i32)
        }));
        if consumed.unwrap_or(false) {
            return 0;
        }
    } else if message == WM_NCDESTROY {
        // SAFETY: This is the final message for this attached window. Remove before dropping.
        unsafe { RemoveWindowSubclass(hwnd, Some(window_proc), id) };
        drop(unsafe { Box::from_raw(context as *mut AppHandle) });
    }
    // SAFETY: Forward the original message to the next handler for this HWND.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
