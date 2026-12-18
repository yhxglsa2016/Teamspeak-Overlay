use serde_json::{json, Value};

use super::*;

#[test]
fn identity_ids_round_trip_above_javascript_safe_integer_limit() {
    let snapshot = VoiceSnapshot {
        session_id: DecimalId(u64::MAX),
        connection_id: Some(DecimalId(9_007_199_254_740_993)),
        self_client_id: Some(DecimalId(9_007_199_254_740_995)),
        channel_id: Some(DecimalId(9_007_199_254_740_997)),
        ..VoiceSnapshot::default()
    };
    let wire = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        wire,
        json!({
            "sessionId": "18446744073709551615", "connectionId": "9007199254740993",
            "selfClientId": "9007199254740995", "channelId": "9007199254740997",
            "revision": 0, "source": "none", "syncState": "invalidated", "members": [],
            "serverName": null, "channelName": null, "updatedAtMs": 0
        })
    );
    assert_eq!(
        serde_json::from_value::<VoiceSnapshot>(wire).unwrap(),
        snapshot
    );
    for invalid in [
        json!(9007199254740993_u64),
        json!("+1"),
        json!("18446744073709551616"),
    ] {
        assert!(serde_json::from_value::<DecimalId>(invalid).is_err());
    }
}

#[test]
fn patch_distinguishes_absence_false_null_and_values() {
    let wire = json!({
        "inputMuted": false, "talkStartedAtMs": null, "lastTalkEndedAtMs": 9,
        "avatarHash": null, "avatarUrl": "avatar"
    });
    let patch: VoiceMemberPatch = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(patch.input_muted, Some(false));
    assert_eq!(patch.output_muted, None);
    assert_eq!(patch.talk_started_at_ms, PatchField::Null);
    assert_eq!(patch.last_talk_ended_at_ms, PatchField::Value(9));
    assert_eq!(patch.avatar_hash, PatchField::Null);
    assert_eq!(serde_json::to_value(patch).unwrap(), wire);
    assert_eq!(
        serde_json::to_value(VoiceMemberPatch::default()).unwrap(),
        json!({})
    );
}

#[test]
fn source_status_wire_shape_and_auth_states_match_frontend() {
    assert_eq!(
        serde_json::to_value(SourceStatus::default()).unwrap(),
        json!({
            "mode": "auto", "activeSource": "none", "mockEnabled": false,
            "ts6": {"authState": "disconnected", "inServer": false, "ready": false, "lastError": null},
            "ts3": {"port": null, "serverListening": false, "pluginConnected": false, "pluginAuthenticated": false,
                "inServer": false, "syncing": false, "ready": false, "pluginVersion": null, "lastError": null}
        })
    );
    for value in [
        "disconnected",
        "connecting",
        "authenticating",
        "awaiting_approval",
        "authenticated",
        "synchronizing",
        "ready",
        "rejected",
        "incompatible",
    ] {
        let auth = serde_json::from_value::<Ts6AuthState>(json!(value)).unwrap();
        assert_eq!(serde_json::to_value(auth).unwrap(), Value::from(value));
    }
}
