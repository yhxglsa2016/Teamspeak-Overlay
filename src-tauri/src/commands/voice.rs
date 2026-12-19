use std::sync::Arc;

use serde::Serialize;
use tauri::{ipc::JavaScriptChannelId, State, WebviewWindow};

use crate::{
    domain::{
        ConnectionKey, SourceStatus, VoiceCollectionSnapshot, VoiceConnectionsSnapshot,
        VoiceGroupRecoveryRequest, VoiceGroupRecoveryResponse, VoiceSnapshot,
    },
    voice::{VoiceGroupSnapshotReply, VoiceStateStore},
    window_auth::WindowRole,
};

#[tauri::command]
pub(crate) fn get_voice_snapshot(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
    sequence_channel: Option<JavaScriptChannelId>,
) -> Result<VoiceSnapshot, String> {
    // Construct the reply channel up front so Tauri also closes it on errors.
    let sequence_channel = sequence_channel.map(|id| id.channel_on(window.as_ref().clone()));
    require_voice_reader(window.label())?;
    let (snapshot, sequence) = store
        .snapshot_with_sequence()
        .map_err(|error| error.to_string())?;
    if let Some(channel) = sequence_channel {
        channel.send(sequence).map_err(|_| "发送语音快照序号失败")?;
    }
    Ok(snapshot)
}

#[tauri::command]
pub(crate) fn get_source_status(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
) -> Result<SourceStatus, String> {
    WindowRole::Main.require(window.label())?;
    store.source_status().map_err(|error| error.to_string())
}

fn require_voice_reader(label: &str) -> Result<(), String> {
    WindowRole::Main
        .require(label)
        .or_else(|_| WindowRole::OverlayVoice.require(label))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn get_voice_collection(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
) -> Result<VoiceCollectionSnapshot, String> {
    require_voice_reader(window.label())?;
    store
        .collection_snapshot()
        .map_err(|error| error.to_string())
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum VoiceGroupReply {
    Snapshot(VoiceGroupSnapshotReply),
    Recovery(VoiceGroupRecoveryResponse),
}

#[tauri::command]
pub(crate) fn get_voice_group(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
    key: ConnectionKey,
    recovery: Option<VoiceGroupRecoveryRequest>,
) -> Result<VoiceGroupReply, String> {
    require_voice_reader(window.label())?;
    match recovery {
        Some(request) if request.key == key => store
            .recover_voice_group(&request)
            .map(VoiceGroupReply::Recovery)
            .map_err(|error| error.to_string()),
        Some(_) => Err("局部恢复的连接键不匹配".into()),
        None => store
            .group_snapshot(&key)
            .map(VoiceGroupReply::Snapshot)
            .map_err(|error| error.to_string()),
    }
}

#[tauri::command]
pub(crate) fn get_voice_connections(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
) -> Result<VoiceConnectionsSnapshot, String> {
    voice_connections_for_window(window.label(), &store)
}

fn voice_connections_for_window(
    label: &str,
    store: &VoiceStateStore,
) -> Result<VoiceConnectionsSnapshot, String> {
    WindowRole::Main.require(label)?;
    store.voice_connections().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn overlay_can_read_voice_projection_but_connection_management_requires_main() {
        let store = VoiceStateStore::default();
        assert!(require_voice_reader(MAIN).is_ok());
        assert!(require_voice_reader(OVERLAY_VOICE).is_ok());
        assert!(require_voice_reader("overlay-lyrics").is_err());
        assert!(voice_connections_for_window(MAIN, &store).is_ok());
        assert_eq!(
            voice_connections_for_window(OVERLAY_VOICE, &store),
            Err(crate::window_auth::WindowAccessDenied.into()),
        );
    }
}
