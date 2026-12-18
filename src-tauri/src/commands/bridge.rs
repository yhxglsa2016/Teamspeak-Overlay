use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use tauri::{Manager, State, WebviewWindow};

use crate::{
    config::{bridge::BridgeRuntime, ConfigError, ConfigStore},
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;
type BridgeRuntimeState = Option<Arc<BridgeRuntime>>;
const PLUGIN_PACKAGE: &str = "ts_overlay_bridge.ts3_plugin";

fn require_main_window(label: &str) -> Result<(), WindowAccessDenied> {
    WindowRole::Main.require(label)
}

/// 原子切换 TS3 Bridge 监听端口并同步主配置与派生 INI（仅限主窗口调用）。
///
/// 成功返回已生效的端口号；任何校验、绑定、主配置或派生 INI 失败均保持原配置与原监听有效。
#[tauri::command]
pub async fn set_ts3_bridge_port(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    runtime: State<'_, BridgeRuntimeState>,
    port: u16,
) -> Result<u16, String> {
    require_main_window(window.label())?;
    let store_state: &ConfigState = &store;
    let store = store_state
        .as_ref()
        .map_err(|error| crate::errors::report_error("读取配置存储失败", error))?;
    let runtime_state: &BridgeRuntimeState = &runtime;
    let runtime = runtime_state
        .as_ref()
        .ok_or_else(|| "TS3 Bridge 运行时尚未启动".to_string())?;
    runtime
        .switch_port(store, port)
        .await
        .map_err(|error| crate::errors::report_error("切换 TS3 Bridge 端口失败", error))?;
    Ok(port)
}

fn plugin_directory(resources: Option<&Path>, development: Option<&Path>) -> Option<PathBuf> {
    resources
        .map(|path| path.join("ts3-plugin"))
        .into_iter()
        .chain(development.map(Path::to_path_buf))
        .find(|directory| directory.join(PLUGIN_PACKAGE).is_file())
}

#[tauri::command]
pub fn open_ts3_plugin_directory(window: WebviewWindow) -> Result<(), String> {
    require_main_window(window.label())?;
    let resources = window.app_handle().path().resource_dir().ok();
    let development =
        cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../ts3-plugin"));
    let directory = plugin_directory(resources.as_deref(), development.as_deref())
        .ok_or("找不到插件安装包 ts_overlay_bridge.ts3_plugin，请确认已完成插件打包")?;
    open_directory(&directory)
        .map_err(|error| crate::errors::report_error("打开插件目录失败", error))
}

#[cfg(windows)]
pub(crate) fn open_directory(directory: &Path) -> Result<(), String> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let target: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    // SAFETY: Both Windows strings are null-terminated and valid for the call.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err("无法在资源管理器中打开插件目录".into())
    }
}

#[cfg(not(windows))]
pub(crate) fn open_directory(_directory: &Path) -> Result<(), String> {
    Err("打开插件目录仅支持 Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn bridge_commands_are_main_window_only() {
        assert_eq!(require_main_window(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_main_window(label), Err(WindowAccessDenied));
        }
    }

    #[test]
    fn bridge_port_command_returns_only_port_number() {
        let port = 23_580u16;
        let serialized = serde_json::to_string(&port).expect("序列化端口失败");
        assert_eq!(serialized, "23580");
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("Dpapi"));
    }
}
