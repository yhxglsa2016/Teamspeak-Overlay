use tauri::WebviewWindow;

use crate::{
    commands::bridge::open_directory,
    errors::report_error,
    logging::{self, DiagnosticsInfo},
    window_auth::{WindowAccessDenied, WindowRole},
};

fn require_main_window(label: &str) -> Result<(), WindowAccessDenied> {
    WindowRole::Main.require(label)
}

/// 打开 `%APPDATA%\TeamSpeakOverlay\logs` 诊断日志目录（仅限主窗口调用）。
#[tauri::command]
pub fn open_logs_directory(window: WebviewWindow) -> Result<(), String> {
    require_main_window(window.label())?;
    let directory = logging::ensure_logs_directory()
        .map_err(|error| report_error("准备日志目录失败", error))?;
    open_directory(&directory).map_err(|error| report_error("打开日志目录失败", error))
}

/// 查询当前日志目录、级别、轮转与脱敏策略（仅限主窗口调用）。
#[tauri::command]
pub fn get_diagnostics_info(window: WebviewWindow) -> Result<DiagnosticsInfo, String> {
    require_main_window(window.label())?;
    logging::diagnostics_info().map_err(|error| report_error("读取诊断信息失败", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn diagnostics_commands_are_main_window_only() {
        assert_eq!(require_main_window(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_main_window(label), Err(WindowAccessDenied));
        }
    }
}
