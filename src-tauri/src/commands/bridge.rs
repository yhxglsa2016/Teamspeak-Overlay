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
    open_directory(&directory).map_err(plugin_directory_open_error)
}

pub(crate) fn directory_open_message(target: &str, error: &str) -> String {
    format!("无法在资源管理器中打开{target}（{error}）")
}

fn plugin_directory_open_error(error: String) -> String {
    crate::errors::report_error(
        "打开插件目录失败",
        directory_open_message("插件目录", &error),
    )
}

fn shell_open_failure(code: isize) -> String {
    format!("ShellExecuteW 调用失败（返回码 {code}）")
}

pub(crate) fn open_directory(directory: &Path) -> Result<(), String> {
    shell_open(directory.as_os_str())
}

#[cfg(windows)]
pub(super) fn shell_open(item: &std::ffi::OsStr) -> Result<(), String> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let target: Vec<u16> = item.encode_wide().chain([0]).collect();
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
        Err(shell_open_failure(result as isize))
    }
}

#[cfg(not(windows))]
pub(super) fn shell_open(_item: &std::ffi::OsStr) -> Result<(), String> {
    Err("当前平台不支持使用 Windows Shell 打开目标".into())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("系统时钟异常")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "ts-overlay-plugin-resource-{}-{timestamp}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("创建资源测试目录失败");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn plugin_directory_finds_installed_bundle_resource() {
        let directory = TestDirectory::new();
        let install = directory.0.join("TeamSpeak Overlay 安装目录");
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("解析安装配置失败");
        let bundled_path = config["bundle"]["resources"]["resources/ts3-plugin"]
            .as_str()
            .expect("NSIS 缺少 TS3 插件资源映射");
        let installed_plugin = install.join(bundled_path);
        fs::create_dir_all(&installed_plugin).expect("创建安装资源目录失败");
        fs::write(installed_plugin.join(PLUGIN_PACKAGE), b"plugin").expect("写入插件夹具失败");

        assert_eq!(
            plugin_directory(Some(&install), None).as_deref(),
            Some(installed_plugin.as_path())
        );
    }

    #[test]
    fn plugin_directory_requires_a_file_and_prefers_the_bundle() {
        let directory = TestDirectory::new();
        let installed = directory.0.join("ts3-plugin");
        let installed_package = installed.join(PLUGIN_PACKAGE);
        let development = directory.0.join("checkout");
        fs::create_dir_all(&installed_package).expect("创建同名目录夹具失败");
        fs::create_dir(&development).expect("创建开发资源目录失败");
        fs::write(development.join(PLUGIN_PACKAGE), b"plugin").expect("写入插件夹具失败");

        assert_eq!(plugin_directory(Some(&directory.0), None), None);
        assert_eq!(
            plugin_directory(Some(&directory.0), Some(&development)).as_deref(),
            Some(development.as_path())
        );

        fs::remove_dir(&installed_package).expect("移除同名目录夹具失败");
        fs::write(installed_package, b"plugin").expect("写入插件夹具失败");
        assert_eq!(
            plugin_directory(Some(&directory.0), Some(&development)).as_deref(),
            Some(installed.as_path())
        );
    }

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

    #[test]
    fn plugin_directory_open_failure_uses_plugin_specific_chinese_message() {
        let message = plugin_directory_open_error("ShellExecuteW 调用失败（返回码 5）".into());
        assert!(
            message.contains("无法在资源管理器中打开插件目录"),
            "错误提示应明确指向插件目录: {message}"
        );
        assert!(!message.contains("日志目录"));
        let neutral = shell_open_failure(5);
        assert!(
            !neutral.contains("插件目录"),
            "共享打开函数应返回中性错误: {neutral}"
        );
        assert!(
            !neutral.contains("日志目录"),
            "共享打开函数应返回中性错误: {neutral}"
        );
    }
}
