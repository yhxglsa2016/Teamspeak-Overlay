use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{ipc::Channel, Manager, State, WebviewWindow};

use crate::{
    config::{parse_service_origin, LyricsAuthMode, VoiceOverlayPosition},
    overlay::lyrics as overlay,
    security::lyrics::Secret,
    sources::lyrics::{CredentialInput, LyricsRuntime, Phase, Snapshot},
    window_auth::WindowRole,
};

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LyricsStatus {
    status: Phase,
    has_credential: bool,
    user_visible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<overlay::LyricsLocation>,
}

impl LyricsStatus {
    pub(crate) fn from_snapshot(
        snapshot: &Snapshot,
        user_visible: bool,
        location: Option<overlay::LyricsLocation>,
    ) -> Self {
        Self {
            user_visible,
            location,
            status: snapshot.status,
            has_credential: snapshot.has_credential,
        }
    }
}

#[tauri::command]
pub(crate) fn get_lyrics_overlay_projection(
    window: WebviewWindow,
) -> Result<overlay::Projection, String> {
    WindowRole::OverlayLyrics.require(window.label())?;
    overlay::projection(window.app_handle())
}

#[tauri::command]
pub(crate) fn lyrics_overlay_ready(
    window: WebviewWindow,
    updates: Channel<overlay::LyricsEvent>,
) -> Result<(), String> {
    WindowRole::OverlayLyrics.require(window.label())?;
    overlay::mark_ready(window.app_handle(), updates)
}

#[tauri::command]
pub(crate) fn save_lyrics_overlay_position(
    window: WebviewWindow,
    position: VoiceOverlayPosition,
) -> Result<(), String> {
    WindowRole::OverlayLyrics.require(window.label())?;
    overlay::save_position(window.app_handle(), position)
}

#[tauri::command]
pub(crate) fn lock_lyrics_overlay(window: WebviewWindow) -> Result<(), String> {
    WindowRole::OverlayLyrics.require(window.label())?;
    overlay::set_settings_locked(window.app_handle(), true)
}

#[tauri::command]
pub(crate) fn set_lyrics_overlay_locked(window: WebviewWindow, locked: bool) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    overlay::set_settings_locked(window.app_handle(), locked)
}

#[tauri::command]
pub(crate) fn set_lyrics_overlay_visible(
    window: WebviewWindow,
    visible: bool,
) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    overlay::set_visible(window.app_handle(), visible)
}

#[tauri::command]
pub(crate) fn reset_lyrics_overlay_position(window: WebviewWindow) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    overlay::reset_position(window.app_handle())
}

#[tauri::command]
pub(crate) fn get_lyrics_snapshot(
    window: WebviewWindow,
    runtime: State<'_, Arc<LyricsRuntime>>,
) -> Result<Snapshot, String> {
    WindowRole::Main.require(window.label())?;
    Ok(runtime.snapshot())
}

#[tauri::command]
pub(crate) fn get_lyrics_status(
    window: WebviewWindow,
    runtime: State<'_, Arc<LyricsRuntime>>,
) -> Result<LyricsStatus, String> {
    WindowRole::Main.require(window.label())?;
    Ok(overlay::settings_status(
        window.app_handle(),
        &runtime.snapshot(),
    ))
}

#[derive(Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum CredentialRequest {
    ApiKey { api_key: Secret },
    Session { username: Secret, password: Secret },
}

#[tauri::command]
pub(crate) async fn set_lyrics_credential(
    window: WebviewWindow,
    runtime: State<'_, Arc<LyricsRuntime>>,
    credential: Value,
    expected_service_url: Option<String>,
) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    let (mode, input) = match serde_json::from_value(credential).map_err(|_| "歌词凭据格式无效")?
    {
        CredentialRequest::ApiKey { api_key } => {
            (LyricsAuthMode::ApiKey, CredentialInput::ApiKey(api_key))
        }
        CredentialRequest::Session { username, password } => (
            LyricsAuthMode::Session,
            CredentialInput::Session { username, password },
        ),
    };
    let origin = expected_service_url
        .as_deref()
        .map(parse_service_origin)
        .transpose()
        .map_err(|_| "歌词服务地址无效")?;
    runtime.inner().set_credential(mode, input, origin).await
}

#[tauri::command]
pub(crate) async fn clear_lyrics_credential(
    window: WebviewWindow,
    runtime: State<'_, Arc<LyricsRuntime>>,
) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    runtime.inner().clear_credential().await
}

#[tauri::command]
pub(crate) fn reconnect_lyrics(
    window: WebviewWindow,
    runtime: State<'_, Arc<LyricsRuntime>>,
) -> Result<(), String> {
    WindowRole::Main.require(window.label())?;
    runtime.reconnect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lyrics_ipc_accepts_only_known_credential_fields_and_returns_presence_only() {
        let input =
            json!({"mode": "session", "username": "fixture-user", "password": "fixture-password"});
        assert!(matches!(
            serde_json::from_value::<CredentialRequest>(input.clone()),
            Ok(CredentialRequest::Session { .. })
        ));
        let mut extra = input;
        extra["origin"] = json!("http://127.0.0.1:3000");
        assert!(serde_json::from_value::<CredentialRequest>(extra).is_err());
        let status = LyricsStatus {
            status: Phase::AuthenticationRequired,
            user_visible: false,
            location: None,
            has_credential: true,
        };
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            json!({
                "status": "authenticationRequired", "hasCredential": true, "userVisible": false
            })
        );
    }
}
