use std::sync::Arc;

use tauri::{State, WebviewWindow};

use crate::{
    config::{bridge::BridgeRuntime, ConfigError, ConfigStore},
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;
type BridgeRuntimeState = Option<Arc<BridgeRuntime>>;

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
    let store = store_state.as_ref().map_err(ToString::to_string)?;
    let runtime_state: &BridgeRuntimeState = &runtime;
    let runtime = runtime_state
        .as_ref()
        .ok_or_else(|| "TS3 Bridge 运行时尚未启动".to_string())?;
    runtime
        .switch_port(store, port)
        .await
        .map_err(|error| error.to_string())?;
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn set_ts3_bridge_port_is_main_window_only() {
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
