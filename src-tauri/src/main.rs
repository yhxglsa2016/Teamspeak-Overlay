#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod win32;

use tauri::{Emitter, Manager, WebviewWindow, WindowEvent};
use win32::Snapshot;

const CONTROL: &str = "main";
const OVERLAY: &str = "overlay-voice";

fn require_window(window: &WebviewWindow, label: &str) -> Result<(), String> {
    if window.label() == label {
        Ok(())
    } else {
        Err("此窗口没有执行该操作的权限".into())
    }
}

#[tauri::command]
fn snapshot(window: WebviewWindow) -> Result<Snapshot, String> {
    if window.label() == OVERLAY {
        return win32::snapshot();
    }
    require_window(&window, CONTROL)?;
    win32::snapshot()
}

#[tauri::command]
fn overlay_ready(window: WebviewWindow) -> Result<(), String> {
    require_window(&window, OVERLAY)?;
    win32::ready()?;
    window
        .emit_to(CONTROL, "overlay-ready", ())
        .map_err(|error| format!("发送初始化诊断失败：{error}"))
}

#[tauri::command]
fn set_locked(window: WebviewWindow, locked: bool) -> Result<Snapshot, String> {
    require_window(&window, CONTROL)?;
    win32::set_locked(locked)?;
    window
        .emit_to(OVERLAY, "overlay-mode", locked)
        .map_err(|error| format!("更新悬浮窗编辑提示失败：{error}"))?;
    win32::snapshot()
}

#[tauri::command]
fn set_visible(window: WebviewWindow, visible: bool) -> Result<Snapshot, String> {
    require_window(&window, CONTROL)?;
    win32::set_visible(visible)?;
    win32::snapshot()
}

#[tauri::command]
fn recover_topmost(window: WebviewWindow) -> Result<Snapshot, String> {
    require_window(&window, CONTROL)?;
    win32::recover_manually()?;
    win32::snapshot()
}

#[tauri::command]
fn simulate_style_loss(window: WebviewWindow) -> Result<Snapshot, String> {
    require_window(&window, CONTROL)?;
    win32::simulate_style_loss()?;
    win32::snapshot()
}

fn run() -> tauri::Result<()> {
    tauri::Builder::default()
        .setup(|app| {
            let control = app.get_webview_window(CONTROL).ok_or("缺少诊断窗口配置")?;
            let overlay = app.get_webview_window(OVERLAY).ok_or("缺少悬浮窗配置")?;
            win32::initialize(overlay.hwnd()?.0)?;
            win32::show_controls(control.hwnd()?.0)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == CONTROL && matches!(event, WindowEvent::CloseRequested { .. }) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            overlay_ready,
            set_locked,
            set_visible,
            recover_topmost,
            simulate_style_loss,
        ])
        .run(tauri::generate_context!())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("M0 窗口验证工程启动失败：{error}");
        std::process::exit(1);
    }
}
