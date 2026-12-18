use std::sync::Arc;

use tauri::{State, WebviewWindow};

use crate::{
    sources::ts6::runtime::Ts6Runtime,
    window_auth::{WindowAccessDenied, WindowRole},
};

type Ts6RuntimeState = Option<Arc<Ts6Runtime>>;

fn require_main_window(label: &str) -> Result<(), WindowAccessDenied> {
    WindowRole::Main.require(label)
}

/// 主动清除本地 DPAPI 密钥并重新发起 TS6 Remote Apps 配对（仅限主窗口调用）。
///
/// 异步等待后端完成旧连接关闭与 DPAPI 清钥，返回真实结果；
/// 若当前正在等待 TS6 客户端授权或已有配对正在进行，直接返回明确中文提示。
#[tauri::command]
pub async fn repair_ts6_pairing(
    window: WebviewWindow,
    runtime: State<'_, Ts6RuntimeState>,
) -> Result<(), String> {
    require_main_window(window.label())?;
    let runtime = runtime
        .as_ref()
        .cloned()
        .ok_or_else(|| "TS6 适配器尚未启动".to_string())?;
    runtime
        .repair()
        .await
        .map_err(|error| crate::errors::report_error("TS6 重新配对失败", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn repair_ts6_pairing_is_main_window_only() {
        assert_eq!(require_main_window(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_main_window(label), Err(WindowAccessDenied));
        }
    }
}
