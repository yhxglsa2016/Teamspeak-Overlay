use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{State, WebviewWindow};

use crate::{
    config::LyricsAuthMode,
    security::lyrics::Secret,
    sources::lyrics::{CredentialInput, LyricsRuntime, Phase, Snapshot},
    window_auth::WindowRole,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LyricsStatus {
    status: Phase,
    has_credential: bool,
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
    let snapshot = runtime.snapshot();
    Ok(LyricsStatus {
        status: snapshot.status,
        has_credential: snapshot.has_credential,
    })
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
    runtime.inner().set_credential(mode, input).await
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
            has_credential: true,
        };
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            json!({
                "status": "authenticationRequired", "hasCredential": true
            })
        );
    }
}
