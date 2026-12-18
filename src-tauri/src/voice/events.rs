use tauri::{AppHandle, Emitter, EventTarget};

use crate::window_auth::{MAIN, OVERLAY_VOICE};

use super::{perf, VoiceEvent};

pub const SNAPSHOT_EVENT: &str = "voice://snapshot";
pub const DELTA_EVENT: &str = "voice://delta";
pub const ACTIVITY_EVENT: &str = "voice://activity";
pub const SOURCE_STATUS_EVENT: &str = "source://status";

pub fn emit(app: &AppHandle, event: VoiceEvent<'_>) {
    let frame = perf::observe_store(event);
    let overlay = EventTarget::webview_window(OVERLAY_VOICE);
    let result = match event {
        VoiceEvent::Snapshot { snapshot, .. } => app.emit_to(overlay, SNAPSHOT_EVENT, snapshot),
        VoiceEvent::Delta { delta, .. } => match frame {
            Some(frame) => app.emit_to(overlay, DELTA_EVENT, perf::MeasuredDelta { delta, frame }),
            None => app.emit_to(overlay, DELTA_EVENT, delta),
        },
        VoiceEvent::Activity(activity) => app.emit_to(overlay, ACTIVITY_EVENT, activity),
        VoiceEvent::SourceStatus(status) => app.emit_to(
            EventTarget::webview_window(MAIN),
            SOURCE_STATUS_EVENT,
            status,
        ),
    };
    if result.is_err() {
        tracing::warn!("发送语音状态事件失败");
    }
}
