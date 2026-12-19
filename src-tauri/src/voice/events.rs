use tauri::{AppHandle, Emitter, EventTarget};

use crate::window_auth::{MAIN, OVERLAY_VOICE};

use super::{perf, CollectionVoiceEvent, VoiceEvent};

pub const COLLECTION_EVENT: &str = "voice://collection";
pub const CONNECTIONS_CHANGED_EVENT: &str = "source://connections-changed";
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

pub fn emit_collection(app: &AppHandle, event: CollectionVoiceEvent<'_>) {
    let frame = perf::observe_collection(event);
    let overlay = EventTarget::webview_window(OVERLAY_VOICE);
    let result = match event {
        CollectionVoiceEvent::Collection { event, .. } => {
            app.emit_to(overlay, COLLECTION_EVENT, event)
        }
        CollectionVoiceEvent::Snapshot { event, .. } => app.emit_to(overlay, SNAPSHOT_EVENT, event),
        CollectionVoiceEvent::Delta { event, .. } => match frame {
            Some(frame) => app.emit_to(
                overlay,
                DELTA_EVENT,
                perf::MeasuredCollectionDelta {
                    delta: event,
                    frame,
                },
            ),
            None => app.emit_to(overlay, DELTA_EVENT, event),
        },
        CollectionVoiceEvent::Activity(event) => app.emit_to(overlay, ACTIVITY_EVENT, event),
        CollectionVoiceEvent::ConnectionsChanged => app.emit_to(
            EventTarget::webview_window(MAIN),
            CONNECTIONS_CHANGED_EVENT,
            (),
        ),
    };
    if result.is_err() {
        tracing::warn!("发送语音集合事件失败");
    }
}
