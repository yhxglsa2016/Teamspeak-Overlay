use tauri::{Emitter, State, WebviewWindow};

use crate::{
    overlay::{OverlayManager, OverlayStateSnapshot},
    window_auth::{WindowAccessDenied, WindowRole, MAIN},
};

#[derive(Clone, Copy)]
enum OverlayCommandAccess {
    MainOnly,
    OverlayVoiceOnly,
    MainOrOverlayVoice,
}

impl OverlayCommandAccess {
    fn require(self, label: &str) -> Result<(), WindowAccessDenied> {
        match self {
            Self::MainOnly => WindowRole::Main.require(label),
            Self::OverlayVoiceOnly => WindowRole::OverlayVoice.require(label),
            Self::MainOrOverlayVoice => WindowRole::Main
                .require(label)
                .or_else(|_| WindowRole::OverlayVoice.require(label)),
        }
    }
}

#[tauri::command]
pub fn overlay_ready(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::OverlayVoiceOnly.require(window.label())?;
    let snapshot = manager.mark_ready()?;
    window
        .emit_to(MAIN, "overlay-ready", ())
        .map_err(|_| "发送悬浮窗就绪通知失败")?;
    Ok(snapshot)
}

#[tauri::command]
pub fn overlay_status(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<bool, String> {
    OverlayCommandAccess::MainOnly.require(window.label())?;
    Ok(manager.snapshot()?.voice.ready)
}

#[tauri::command]
pub fn get_overlay_state(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOrOverlayVoice.require(window.label())?;
    manager.snapshot()
}

#[tauri::command]
pub fn set_voice_overlay_locked(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
    locked: bool,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOnly.require(window.label())?;
    manager.set_locked(locked)
}

#[tauri::command]
pub fn lock_voice_overlay(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOrOverlayVoice.require(window.label())?;
    manager.set_locked(true)
}

#[tauri::command]
pub fn set_voice_overlay_visible(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
    visible: bool,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOnly.require(window.label())?;
    manager.set_user_visible(visible)
}

#[tauri::command]
pub fn reset_voice_overlay_position(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOnly.require(window.label())?;
    manager.reset_position()
}

#[tauri::command]
pub fn recover_voice_overlay_topmost(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
) -> Result<OverlayStateSnapshot, String> {
    OverlayCommandAccess::MainOnly.require(window.label())?;
    manager.recover_topmost()
}

#[tauri::command]
pub fn set_voice_overlay_content_size(
    window: WebviewWindow,
    manager: State<'_, OverlayManager>,
    logical_width: f64,
    logical_height: f64,
    top_offset_logical: Option<f64>,
    layout_generation: Option<u32>,
) -> Result<(), String> {
    OverlayCommandAccess::OverlayVoiceOnly.require(window.label())?;
    manager.set_content_size(
        logical_width,
        logical_height,
        top_offset_logical,
        layout_generation,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::OVERLAY_VOICE;

    #[test]
    fn overlay_commands_enforce_strict_window_roles() {
        assert_eq!(OverlayCommandAccess::MainOnly.require(MAIN), Ok(()));
        assert_eq!(
            OverlayCommandAccess::MainOnly.require(OVERLAY_VOICE),
            Err(WindowAccessDenied)
        );
        assert_eq!(
            OverlayCommandAccess::OverlayVoiceOnly.require(OVERLAY_VOICE),
            Ok(())
        );
        assert_eq!(
            OverlayCommandAccess::OverlayVoiceOnly.require(MAIN),
            Err(WindowAccessDenied)
        );
        assert_eq!(
            OverlayCommandAccess::MainOrOverlayVoice.require(MAIN),
            Ok(())
        );
        assert_eq!(
            OverlayCommandAccess::MainOrOverlayVoice.require(OVERLAY_VOICE),
            Ok(())
        );
        for access in [
            OverlayCommandAccess::MainOnly,
            OverlayCommandAccess::OverlayVoiceOnly,
            OverlayCommandAccess::MainOrOverlayVoice,
        ] {
            for label in ["overlay-lyrics", "", "Main"] {
                assert_eq!(access.require(label), Err(WindowAccessDenied));
            }
        }
    }
}
