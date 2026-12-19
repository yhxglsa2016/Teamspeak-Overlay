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

#[tauri::command]
pub(crate) fn set_voice_connection_hidden(
    window: WebviewWindow,
    store: State<'_, Arc<VoiceStateStore>>,
    key: ConnectionKey,
    hidden: bool,
) -> Result<(), String> {
    set_connection_hidden_for_window(window.label(), &store, &key, hidden)
}

fn set_connection_hidden_for_window(
    label: &str,
    store: &VoiceStateStore,
    key: &ConnectionKey,
    hidden: bool,
) -> Result<(), String> {
    WindowRole::Main.require(label)?;
    if key.connection_id.0 != 0
        && store
            .set_connection_hidden(key, hidden)
            .map_err(|error| error.to_string())?
    {
        Ok(())
    } else {
        Err("语音连接已失效".into())
    }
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
    #[test]
    fn hiding_requires_main_and_rejects_noncanonical_stale_or_wrong_source_keys() {
        use crate::domain::{ConnectionSource, DecimalU64, SyncState};
        use crate::voice::ConnectionSnapshotInput;

        let store = VoiceStateStore::default();
        let group = store
            .open_connection(
                ConnectionSource::Ts6,
                ConnectionSnapshotInput {
                    sync_state: SyncState::Ready,
                    in_server: true,
                    channel_id: Some(DecimalU64(1)),
                    ..ConnectionSnapshotInput::default()
                },
            )
            .unwrap();
        assert_eq!(
            set_connection_hidden_for_window(OVERLAY_VOICE, &store, &group.key, true),
            Err(crate::window_auth::WindowAccessDenied.into())
        );
        assert!(!store.voice_connections().unwrap().connections[0].hidden);
        for _ in 0..2 {
            assert!(set_connection_hidden_for_window(MAIN, &store, &group.key, true).is_ok());
        }
        assert!(store.voice_connections().unwrap().connections[0].hidden);
        let wrong_source = ConnectionKey {
            source: ConnectionSource::Ts3,
            ..group.key.clone()
        };
        assert!(set_connection_hidden_for_window(MAIN, &store, &wrong_source, false).is_err());
        for id in ["01", "18446744073709551616", "+1", " 1", "1.0"] {
            assert!(serde_json::from_value::<ConnectionKey>(serde_json::json!({
                "source": "ts6", "connectionId": id
            }))
            .is_err());
        }
        let zero = ConnectionKey {
            connection_id: DecimalU64(0),
            ..group.key.clone()
        };
        assert!(set_connection_hidden_for_window(MAIN, &store, &zero, false).is_err());
        assert!(set_connection_hidden_for_window(MAIN, &store, &group.key, false).is_ok());
        assert!(!store.voice_connections().unwrap().connections[0].hidden);
        store.remove_connection(&group.key).unwrap();
        assert!(set_connection_hidden_for_window(MAIN, &store, &group.key, false).is_err());
        assert!(store.voice_connections().unwrap().connections.is_empty());
    }
}
