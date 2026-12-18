use std::sync::Arc;

use tauri::{ipc::JavaScriptChannelId, State, WebviewWindow};

use crate::{
    domain::{SourceStatus, VoiceSnapshot},
    voice::VoiceStateStore,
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
    WindowRole::Main
        .require(window.label())
        .or_else(|_| WindowRole::OverlayVoice.require(window.label()))?;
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
