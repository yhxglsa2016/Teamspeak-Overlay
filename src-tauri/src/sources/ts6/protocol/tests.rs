use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::domain::{
    ChannelActivityEvent, ChannelMember, DataSourceKind, DecimalId, MicEvidence, SyncState,
    TalkStatus, VoiceDeltaEvent, VoiceSnapshot,
};
use crate::sources::ts6::session::{SessionOutput, Ts6Session};
use crate::voice::{MemberChange, SessionReset, StoreError, VoiceEvent, VoiceStateStore};

use super::*;

fn fixture(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../docs/fixtures/ts6")
        .join(relative);
    std::fs::read_to_string(path).expect("读取 TS6 样本失败")
}

fn fixture_records(relative: &str) -> Vec<Value> {
    let text = fixture(relative);
    if relative.ends_with(".ndjson") {
        text.lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("解析样本记录失败"))
            .collect()
    } else {
        let root: Value = serde_json::from_str(&text).expect("解析样本 JSON 失败");
        root.get("records")
            .and_then(Value::as_array)
            .cloned()
            .expect("样本缺少 records")
    }
}

fn parsed_event(frame: Value) -> ProtocolEvent {
    match parse_frame(&frame).expect("帧应当可解析") {
        ParsedFrame::Event(event) => event,
        other => panic!("期望协议事件，实际 {other:?}"),
    }
}

#[test]
fn parses_frozen_talk_self_property_and_move_mappings() {
    let talk = parsed_event(json!({
        "type": "talkStatusChanged",
        "payload": {"clientId": 10, "connectionId": 3, "isWhisper": false, "status": 1}
    }));
    assert_eq!(
        talk,
        ProtocolEvent::TalkStatusChanged(TalkStatusChanged {
            connection_id: 3,
            client_id: 10,
            status: 1,
            is_whisper: false,
        })
    );

    let whisper = parsed_event(json!({
        "type": "clientTalkStatusChanged",
        "payload": {"connection_id": "3", "client_id": "10", "isWhispering": true, "status": 1}
    }));
    assert_eq!(
        whisper,
        ProtocolEvent::TalkStatusChanged(TalkStatusChanged {
            connection_id: 3,
            client_id: 10,
            status: 1,
            is_whisper: true,
        })
    );

    let self_update = parsed_event(json!({
        "type": "clientSelfPropertyUpdated",
        "payload": {"connectionId": 3, "flag": "inputMuted", "newValue": true, "oldValue": false}
    }));
    assert_eq!(
        self_update,
        ProtocolEvent::ClientSelfPropertyUpdated(ClientSelfPropertyUpdated {
            connection_id: 3,
            flag: SelfPropertyFlag::InputMuted,
            new_value: Some(true),
        })
    );

    let moved = parsed_event(json!({
        "type": "clientMoved",
        "payload": {
            "connectionId": 3,
            "clientId": 10,
            "newChannelId": "42",
            "oldChannelId": "7",
            "properties": {
                "nickname": "Member",
                "away": false,
                "inputHardware": true,
                "inputMuted": true
            }
        }
    }));
    match moved {
        ProtocolEvent::ClientMoved(moved) => {
            assert_eq!(moved.connection_id, 3);
            assert_eq!(moved.client_id, 10);
            assert_eq!(moved.new_channel_id, Some(42));
            assert_eq!(moved.old_channel_id, Some(7));
            let properties = moved.properties.expect("应解析成员属性");
            assert_eq!(properties.nickname.as_deref(), Some("Member"));
            assert_eq!(properties.away, Some(false));
            assert_eq!(properties.input_hardware, Some(true));
            assert_eq!(properties.input_muted, Some(true));
        }
        other => panic!("期望 clientMoved，实际 {other:?}"),
    }

    let numeric_channel = parsed_event(json!({
        "type": "clientMoved",
        "payload": {"connectionId": 1, "clientId": 2, "channelId": 3}
    }));
    match numeric_channel {
        ProtocolEvent::ClientMoved(moved) => {
            assert_eq!(moved.new_channel_id, Some(3));
            assert_eq!(moved.old_channel_id, None);
            assert_eq!(moved.properties, None);
        }
        other => panic!("期望 clientMoved，实际 {other:?}"),
    }

    let leaving_channel = parsed_event(json!({
        "type": "clientMoved",
        "payload": {"connectionId": 1, "clientId": 2, "newChannelId": "0", "oldChannelId": "3"}
    }));
    match leaving_channel {
        ProtocolEvent::ClientMoved(moved) => {
            assert_eq!(moved.new_channel_id, None);
            assert_eq!(moved.old_channel_id, Some(3));
        }
        other => panic!("期望 clientMoved，实际 {other:?}"),
    }

    let properties = parsed_event(json!({
        "type": "clientPropertiesUpdated",
        "payload": {
            "connectionId": 3,
            "clientId": 10,
            "properties": {
                "away": true,
                "flagTalking": false,
                "inputDeactivated": false,
                "inputHardware": false,
                "inputMuted": true,
                "isPrioritySpeaker": true,
                "isRecording": true,
                "outputHardware": true,
                "outputMuted": false
            }
        }
    }));
    match properties {
        ProtocolEvent::ClientPropertiesUpdated(event) => {
            assert_eq!(event.properties.away, Some(true));
            assert_eq!(event.properties.flag_talking, Some(false));
            assert_eq!(event.properties.input_deactivated, Some(false));
            assert_eq!(event.properties.input_hardware, Some(false));
            assert_eq!(event.properties.input_hardware_disabled, None);
            assert_eq!(event.properties.input_muted, Some(true));
            assert_eq!(event.properties.priority_speaker, Some(true));
            assert_eq!(event.properties.is_recording, Some(true));
            assert_eq!(event.properties.output_hardware, Some(true));
            assert_eq!(event.properties.output_muted, Some(false));
        }
        other => panic!("期望 clientPropertiesUpdated，实际 {other:?}"),
    }
}

#[test]
fn parses_connect_status_codes_and_aliases() {
    for (code, expected) in [
        (0, ConnectionStatus::Disconnected),
        (1, ConnectionStatus::Connecting),
        (2, ConnectionStatus::Connected),
        (3, ConnectionStatus::Establishing),
        (4, ConnectionStatus::Ready),
    ] {
        let event = parsed_event(json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 5, "status": code}
        }));
        assert_eq!(
            event,
            ProtocolEvent::ConnectStatusChanged(ConnectStatusChanged {
                connection_id: 5,
                status: expected,
                self_client_id: None,
                server_name: None,
            })
        );
    }

    let with_info = parsed_event(json!({
        "type": "connectStatusChanged",
        "payload": {
            "connectionId": 5,
            "status": 2,
            "info": {"clientId": 9, "serverName": "Server"}
        }
    }));
    assert_eq!(
        with_info,
        ProtocolEvent::ConnectStatusChanged(ConnectStatusChanged {
            connection_id: 5,
            status: ConnectionStatus::Connected,
            self_client_id: Some(9),
            server_name: Some("Server".to_string()),
        })
    );

    let alias = parsed_event(json!({
        "type": "connectStatusChanged",
        "payload": {"connectionId": 1, "connectStatus": "connected"}
    }));
    assert_eq!(
        alias,
        ProtocolEvent::ConnectStatusChanged(ConnectStatusChanged {
            connection_id: 1,
            status: ConnectionStatus::Connected,
            self_client_id: None,
            server_name: None,
        })
    );
}

#[test]
fn parses_property_field_aliases_and_self_property_flags() {
    let properties = parsed_event(json!({
        "type": "clientPropertiesUpdated",
        "payload": {
            "connectionId": 1,
            "clientId": 2,
            "properties": {
                "input_muted": true,
                "output_muted": false,
                "prioritySpeaker": true,
                "inputHardwareDisabled": false,
                "isTalking": true,
                "away": 0,
                "isRecording": 1
            }
        }
    }));
    match properties {
        ProtocolEvent::ClientPropertiesUpdated(event) => {
            assert_eq!(event.properties.input_muted, Some(true));
            assert_eq!(event.properties.output_muted, Some(false));
            assert_eq!(event.properties.priority_speaker, Some(true));
            assert_eq!(event.properties.input_hardware_disabled, Some(false));
            assert_eq!(event.properties.flag_talking, Some(true));
            assert_eq!(event.properties.away, Some(false));
            assert_eq!(event.properties.is_recording, Some(true));
        }
        other => panic!("期望 clientPropertiesUpdated，实际 {other:?}"),
    }

    for (flag, expected) in [
        ("flagTalking", SelfPropertyFlag::FlagTalking),
        ("inputMuted", SelfPropertyFlag::InputMuted),
        ("outputMuted", SelfPropertyFlag::OutputMuted),
        ("away", SelfPropertyFlag::Away),
        ("inputDeactivated", SelfPropertyFlag::InputDeactivated),
        ("inputHardware", SelfPropertyFlag::InputHardware),
        (
            "inputHardwareDisabled",
            SelfPropertyFlag::InputHardwareDisabled,
        ),
        ("outputHardware", SelfPropertyFlag::OutputHardware),
        ("isRecording", SelfPropertyFlag::IsRecording),
        ("isPrioritySpeaker", SelfPropertyFlag::PrioritySpeaker),
    ] {
        let event = parsed_event(json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": flag, "newValue": true}
        }));
        assert_eq!(
            event,
            ProtocolEvent::ClientSelfPropertyUpdated(ClientSelfPropertyUpdated {
                connection_id: 1,
                flag: expected,
                new_value: Some(true),
            })
        );
    }

    let moved = parsed_event(json!({
        "type": "clientMoved",
        "payload": {
            "connection_id": 1,
            "client_id": 2,
            "toChannelId": "10",
            "fromChannelId": "9"
        }
    }));
    match moved {
        ProtocolEvent::ClientMoved(moved) => {
            assert_eq!(moved.new_channel_id, Some(10));
            assert_eq!(moved.old_channel_id, Some(9));
        }
        other => panic!("期望 clientMoved，实际 {other:?}"),
    }
}

#[test]
fn parses_auth_snapshot_and_never_exposes_api_key() {
    let records = fixture_records("smoke/already-joined.json");
    let frame = records
        .iter()
        .find_map(|record| {
            (record.get("kind").and_then(Value::as_str) == Some("receive"))
                .then(|| record.get("frame"))
                .flatten()
        })
        .expect("缺少 auth 帧")
        .clone();
    let event = parsed_event(frame.clone());
    match event {
        ProtocolEvent::Auth(auth) => {
            assert_eq!(auth.status_code, 0);
            assert_eq!(auth.current_connection_id, 1);
            let connection = &auth.connections[0];
            assert_eq!(connection.id, 1);
            assert_eq!(connection.client_id, Some(2));
            assert_eq!(connection.status, AuthConnectionStatusField::Missing);
            assert!(!connection.is_active_snapshot(false));
            assert!(!connection.is_active_snapshot(true));
            assert_eq!(connection.channels.len(), 1);
            assert_eq!(connection.channels[0].id, 3);
            assert_eq!(connection.clients.len(), 1);
            assert_eq!(connection.clients[0].id, 2);
            assert_eq!(connection.clients[0].channel_id, Some(3));
        }
        other => panic!("期望 auth，实际 {other:?}"),
    }

    let mut secret_frame = frame;
    secret_frame["payload"]["apiKey"] = json!("SUPER_SECRET_KEY_VALUE");
    let parsed = parse_frame(&secret_frame).expect("带密钥的 auth 帧仍可解析");
    assert!(!format!("{parsed:?}").contains("SUPER_SECRET_KEY_VALUE"));
}

#[test]
fn parses_capture_auth_with_redacted_status() {
    let records = fixture_records("capture/t602-already-joined-and-deny.ndjson");
    let frame = records
        .iter()
        .find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("receive")
                && record["frame"]["type"] == "auth"
        })
        .expect("缺少 auth 帧")["frame"]
        .clone();
    match parsed_event(frame) {
        ProtocolEvent::Auth(auth) => {
            assert_eq!(auth.current_connection_id, 0);
            assert_eq!(auth.connections.len(), 1);
            let connection = &auth.connections[0];
            assert_eq!(connection.id, 4);
            assert_eq!(connection.client_id, Some(6));
            assert_eq!(connection.status, AuthConnectionStatusField::Redacted);
            assert!(connection.is_active_snapshot(true));
            assert!(!connection.is_active_snapshot(false));
            assert_eq!(connection.clients.len(), 3);
            assert_eq!(connection.clients[0].id, 6);
            assert_eq!(connection.clients[0].channel_id, Some(1));
            assert_eq!(connection.clients[1].id, 1);
            assert_eq!(connection.clients[1].properties.input_hardware, Some(false));
            assert_eq!(connection.clients[2].id, 2);
        }
        other => panic!("期望 auth，实际 {other:?}"),
    }
}

#[test]
fn rejects_invalid_enum_and_malformed_frames() {
    assert_eq!(parse_json("not json"), Err(ProtocolError::MalformedJson));
    assert_eq!(parse_frame(&json!([])), Err(ProtocolError::NotObject));
    assert_eq!(
        parse_frame(&json!({"payload": {}})),
        Err(ProtocolError::MissingField("type"))
    );
    assert_eq!(
        parse_frame(&json!({"type": "auth", "payload": "bad"})),
        Err(ProtocolError::InvalidField("payload"))
    );
    assert_eq!(
        parse_frame(&json!({"type": "auth", "payload": {"connections": "bad"}})),
        Err(ProtocolError::IncompatiblePayload)
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {"connections": [{"id": "bad"}]}
        })),
        Err(ProtocolError::IncompatiblePayload)
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {"connections": [{"id": 1, "clientInfos": "bad"}]}
        })),
        Err(ProtocolError::IncompatiblePayload)
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "auth",
            "status": {"code": 1},
            "payload": {"connections": "bad"}
        })),
        Err(ProtocolError::InvalidField("connections"))
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 2, "status": 9}
        })),
        Err(ProtocolError::InvalidEnum("status"))
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": "bogus", "newValue": true}
        })),
        Err(ProtocolError::InvalidEnum("flag"))
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": "[REDACTED]", "newValue": "[REDACTED]"}
        })),
        Err(ProtocolError::InvalidEnum("flag"))
    );
    assert_eq!(
        parsed_event(json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": "inputMuted", "newValue": "[REDACTED]"}
        })),
        ProtocolEvent::ClientSelfPropertyUpdated(ClientSelfPropertyUpdated {
            connection_id: 1,
            flag: SelfPropertyFlag::InputMuted,
            new_value: None,
        })
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 2, "newChannelId": "abc"}
        })),
        Err(ProtocolError::InvalidField("newChannelId"))
    );
    assert_eq!(
        parse_frame(&json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": []}
        })),
        Err(ProtocolError::InvalidField("properties"))
    );
    assert_eq!(
        parse_frame(&json!({"type": "futureEvent", "payload": {}})),
        Ok(ParsedFrame::Ignored(IgnoreReason::UnknownEventType))
    );
    assert_eq!(
        parse_frame(&json!({"type": "[REDACTED]", "payload": {}})),
        Ok(ParsedFrame::Ignored(IgnoreReason::RedactedEventType))
    );

    let lenient = parsed_event(json!({
        "type": "clientPropertiesUpdated",
        "payload": {
            "connectionId": 1,
            "clientId": 2,
            "properties": {"inputMuted": "[REDACTED]", "away": true}
        }
    }));
    match lenient {
        ProtocolEvent::ClientPropertiesUpdated(event) => {
            assert_eq!(event.properties.input_muted, None);
            assert_eq!(event.properties.away, Some(true));
        }
        other => panic!("期望 clientPropertiesUpdated，实际 {other:?}"),
    }
}

#[test]
fn parses_all_m0_fixture_frames_tolerantly() {
    for file in [
        "smoke/already-joined.json",
        "smoke/join-later.ndjson",
        "capture/t602-already-joined-and-deny.ndjson",
        "capture/t602-full-states-and-recording.ndjson",
        "capture/t601-t604-join-later-and-dual-server.ndjson",
    ] {
        let records = fixture_records(file);
        let receive_count = records
            .iter()
            .filter(|record| record.get("kind").and_then(Value::as_str) == Some("receive"))
            .count();
        let mut processed = 0usize;
        let mut events = 0usize;
        for record in &records {
            if record.get("kind").and_then(Value::as_str) != Some("receive") {
                continue;
            }
            processed += 1;
            let frame = record.get("frame").expect("receive 记录缺少 frame");
            let frame_type = frame
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match parse_frame(frame) {
                Ok(ParsedFrame::Event(_)) => {
                    events += 1;
                    assert_ne!(frame_type, "[REDACTED]", "{file}");
                }
                Ok(ParsedFrame::Ignored(reason)) => {
                    assert_eq!(reason, IgnoreReason::RedactedEventType, "{file}");
                    assert_eq!(frame_type, "[REDACTED]", "{file}");
                }
                Err(error) => {
                    assert_eq!(frame_type, "clientSelfPropertyUpdated", "{file}: {error:?}");
                }
            }
        }
        assert_eq!(processed, receive_count, "{file}");
        assert!(events > 0, "{file}");
    }
}

#[derive(Clone, Debug)]
enum Recorded {
    Delta(VoiceDeltaEvent),
    Activity(ChannelActivityEvent),
}

fn new_store() -> (VoiceStateStore, Arc<Mutex<Vec<Recorded>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let store = VoiceStateStore::new(move |event| {
        let item = match event {
            VoiceEvent::Delta { delta, .. } => Recorded::Delta(delta.clone()),
            VoiceEvent::Activity(activity) => Recorded::Activity(activity.clone()),
            VoiceEvent::Snapshot { .. } | VoiceEvent::SourceStatus(_) => return,
        };
        if let Ok(mut guard) = sink.lock() {
            guard.push(item);
        }
    });
    (store, recorded)
}

fn apply_outputs(
    store: &VoiceStateStore,
    outputs: Vec<SessionOutput>,
    now_ms: u64,
) -> Result<(), StoreError> {
    for output in outputs {
        match output {
            SessionOutput::Reset(view) => {
                let syncing =
                    store.reset_session(SessionReset::Syncing(DataSourceKind::Ts6), now_ms)?;
                let snapshot = view.into_snapshot(syncing.session_id, syncing.revision);
                store.replace_snapshot(snapshot)?;
            }
            SessionOutput::Snapshot(view) => {
                let current = store.snapshot()?;
                let snapshot = view.into_snapshot(current.session_id, current.revision);
                store.replace_snapshot(snapshot)?;
            }
            SessionOutput::MemberJoined { member, reason }
            | SessionOutput::MemberUpdated { member, reason } => {
                let current = store.snapshot()?;
                store.apply_delta(
                    current.session_id,
                    MemberChange::Upsert { member, reason },
                    now_ms,
                )?;
            }
            SessionOutput::MemberLeft { member_id, reason } => {
                let current = store.snapshot()?;
                store.apply_delta(
                    current.session_id,
                    MemberChange::Remove { member_id, reason },
                    now_ms,
                )?;
            }
        }
    }
    Ok(())
}

fn replay_fixture_with(
    relative: &str,
    mut on_receive: impl FnMut(u64, &Ts6Session, &VoiceStateStore, &Arc<Mutex<Vec<Recorded>>>),
) -> (Ts6Session, VoiceStateStore, Arc<Mutex<Vec<Recorded>>>) {
    let (store, recorded) = new_store();
    let mut session = if relative.starts_with("smoke/") {
        Ts6Session::new_for_synthetic_fixture_replay()
    } else {
        Ts6Session::new_for_redacted_fixture_replay()
    };
    for record in fixture_records(relative) {
        if record.get("kind").and_then(Value::as_str) != Some("receive") {
            continue;
        }
        let elapsed_ms = record.get("elapsedMs").and_then(Value::as_u64).unwrap_or(0);
        let seq = record.get("seq").and_then(Value::as_u64).unwrap_or(0);
        let Some(frame) = record.get("frame") else {
            continue;
        };
        if let Ok(outputs) = session.handle_frame(elapsed_ms, frame) {
            apply_outputs(&store, outputs, elapsed_ms).expect("回放会话输出失败");
        }
        on_receive(seq, &session, &store, &recorded);
    }
    (session, store, recorded)
}

fn replay_fixture(relative: &str) -> (Ts6Session, VoiceStateStore, Arc<Mutex<Vec<Recorded>>>) {
    replay_fixture_with(relative, |_, _, _, _| {})
}

fn apply_frame(
    session: &mut Ts6Session,
    store: &VoiceStateStore,
    frame: Value,
    now_ms: u64,
) -> Vec<SessionOutput> {
    let outputs = session
        .handle_frame(now_ms, &frame)
        .expect("合成帧应当可解析");
    apply_outputs(store, outputs.clone(), now_ms).expect("应用会话输出失败");
    outputs
}

fn snapshot(store: &VoiceStateStore) -> VoiceSnapshot {
    store.snapshot().expect("读取语音快照失败")
}

fn member_by_id<'a>(snapshot: &'a VoiceSnapshot, id: &str) -> &'a ChannelMember {
    snapshot
        .members
        .iter()
        .find(|member| member.id == id)
        .expect("缺少预期成员")
}

fn member_ids(snapshot: &VoiceSnapshot) -> Vec<&str> {
    snapshot
        .members
        .iter()
        .map(|member| member.id.as_str())
        .collect()
}

fn recorded_activities(recorded: &Arc<Mutex<Vec<Recorded>>>) -> Vec<ChannelActivityEvent> {
    recorded
        .lock()
        .expect("读取记录失败")
        .iter()
        .filter_map(|item| match item {
            Recorded::Activity(activity) => Some(activity.clone()),
            Recorded::Delta(_) => None,
        })
        .collect()
}

fn recorded_deltas(recorded: &Arc<Mutex<Vec<Recorded>>>) -> Vec<VoiceDeltaEvent> {
    recorded
        .lock()
        .expect("读取记录失败")
        .iter()
        .filter_map(|item| match item {
            Recorded::Delta(delta) => Some(delta.clone()),
            Recorded::Activity(_) => None,
        })
        .collect()
}

#[test]
fn replays_smoke_already_joined_json_as_ready_snapshot() {
    let (session, store, recorded) = replay_fixture("smoke/already-joined.json");
    assert!(session.is_ready());
    assert_eq!(session.current_connection_id(), Some(1));
    assert_eq!(session.self_client_id(), Some(2));
    assert_eq!(session.current_channel_id(), Some(3));
    let view = session.view(10);
    assert_eq!(view.connection_id, Some(DecimalId(1)));
    assert_eq!(view.self_client_id, Some(DecimalId(2)));
    assert_eq!(view.sync_state, SyncState::Ready);
    assert_eq!(view.channel_id, Some(DecimalId(3)));
    assert_eq!(view.channel_name.as_deref(), Some("[REDACTED]"));
    assert_eq!(view.members.len(), 1);
    let member = &view.members[0];
    assert_eq!(member.id, "ts6:1:2");
    assert!(member.is_self);
    assert_eq!(member.talk_status, TalkStatus::Silent);
    assert!(!member.input_muted);
    assert!(!member.output_muted);
    assert!(!member.input_hardware_disabled);
    assert!(!member.away);
    assert!(!member.is_recording);
    assert!(!member.priority_speaker);

    let current = snapshot(&store);
    assert_eq!(current.source, DataSourceKind::Ts6);
    assert_eq!(current.sync_state, SyncState::Ready);
    assert_eq!(current.connection_id, Some(DecimalId(1)));
    assert_eq!(current.self_client_id, Some(DecimalId(2)));
    assert_eq!(current.channel_id, Some(DecimalId(3)));
    assert_eq!(current.members, view.members);
    assert!(recorded_activities(&recorded).is_empty());
}

#[test]
fn replays_smoke_join_later_ndjson_with_aliases_and_stays_incomplete() {
    let (session, store, recorded) = replay_fixture("smoke/join-later.ndjson");
    assert_eq!(session.current_connection_id(), Some(1));
    assert!(!session.is_ready());
    assert_eq!(session.sync_state(), SyncState::Syncing);
    assert_eq!(session.self_client_id(), None);
    let view = session.view(70);
    assert_eq!(view.connection_id, Some(DecimalId(1)));
    assert_eq!(view.sync_state, SyncState::Syncing);
    assert!(view.members.is_empty());

    let current = snapshot(&store);
    assert_eq!(current.sync_state, SyncState::Syncing);
    assert!(current.members.is_empty());
    assert!(recorded_activities(&recorded).is_empty());
}

#[test]
fn replays_t602_already_joined_capture_snapshot_and_properties() {
    let (session, store, recorded) = replay_fixture("capture/t602-already-joined-and-deny.ndjson");
    assert!(session.is_ready());
    assert_eq!(session.current_connection_id(), Some(4));
    assert_eq!(session.self_client_id(), Some(6));
    let current = snapshot(&store);
    assert_eq!(current.source, DataSourceKind::Ts6);
    assert_eq!(current.sync_state, SyncState::Ready);
    assert_eq!(current.connection_id, Some(DecimalId(4)));
    assert_eq!(current.self_client_id, Some(DecimalId(6)));
    assert_eq!(current.channel_id, Some(DecimalId(1)));
    assert_eq!(current.server_name.as_deref(), Some("[REDACTED]"));
    assert_eq!(member_ids(&current), vec!["ts6:4:1", "ts6:4:2", "ts6:4:6"]);
    assert!(member_by_id(&current, "ts6:4:1").input_hardware_disabled);
    assert!(!member_by_id(&current, "ts6:4:2").input_hardware_disabled);
    let self_member = member_by_id(&current, "ts6:4:6");
    assert!(self_member.is_self);
    assert!(!self_member.input_muted);
    assert!(!self_member.away);
    assert!(!self_member.is_recording);
    assert!(!self_member.priority_speaker);
    assert_eq!(self_member.talk_status, TalkStatus::Silent);
    assert!(recorded_activities(&recorded).is_empty());
}

#[test]
fn replays_t602_full_states_recording_and_self_channel_switches() {
    let (session, store, recorded) = replay_fixture_with(
        "capture/t602-full-states-and-recording.ndjson",
        |seq, session, store, recorded| {
            let current = snapshot(store);
            match seq {
                5 => {
                    assert_eq!(
                        member_by_id(&current, "ts6:5:6").talk_status,
                        TalkStatus::Talking
                    );
                }
                8 => {
                    assert_eq!(
                        member_by_id(&current, "ts6:5:6").talk_status,
                        TalkStatus::Silent
                    );
                }
                17 => assert!(member_by_id(&current, "ts6:5:6").input_muted),
                20 => assert!(!member_by_id(&current, "ts6:5:6").input_muted),
                23 => assert!(member_by_id(&current, "ts6:5:6").output_muted),
                26 => assert!(!member_by_id(&current, "ts6:5:6").output_muted),
                29 => assert!(member_by_id(&current, "ts6:5:6").away),
                32 => assert!(!member_by_id(&current, "ts6:5:6").away),
                35 => assert!(member_by_id(&current, "ts6:5:6").is_recording),
                38 => assert!(!member_by_id(&current, "ts6:5:6").is_recording),
                48 => {
                    assert!(session.is_ready());
                    assert_eq!(current.channel_id, Some(DecimalId(1)));
                    assert_eq!(member_ids(&current), vec!["ts6:5:1", "ts6:5:2", "ts6:5:6"]);
                }
                49 => {
                    assert_eq!(current.channel_id, Some(DecimalId(2)));
                    assert_eq!(member_ids(&current), vec!["ts6:5:6"]);
                    assert!(recorded_activities(recorded).is_empty());
                }
                56 => {
                    assert_eq!(current.channel_id, Some(DecimalId(1)));
                    assert_eq!(member_ids(&current), vec!["ts6:5:1", "ts6:5:2", "ts6:5:6"]);
                    assert!(recorded_activities(recorded).is_empty());
                }
                _ => {}
            }
        },
    );
    assert!(session.is_ready());
    assert_eq!(session.current_connection_id(), Some(5));
    assert_eq!(session.self_client_id(), Some(6));
    let current = snapshot(&store);
    assert_eq!(current.channel_id, Some(DecimalId(1)));
    assert_eq!(current.channel_name.as_deref(), Some("[REDACTED]"));
    assert_eq!(member_ids(&current), vec!["ts6:5:1", "ts6:5:2", "ts6:5:6"]);
    let self_member = member_by_id(&current, "ts6:5:6");
    assert!(self_member.is_self);
    assert_eq!(self_member.talk_status, TalkStatus::Silent);
    assert!(!self_member.input_muted);
    assert!(!self_member.output_muted);
    assert!(!self_member.away);
    assert!(!self_member.is_recording);
    assert!(recorded_activities(&recorded).is_empty());
    assert_eq!(current.session_id, DecimalId(3));
}

#[test]
fn replays_t601_t604_join_later_dual_server_and_isolates_tabs() {
    let (session, store, recorded) = replay_fixture_with(
        "capture/t601-t604-join-later-and-dual-server.ndjson",
        |seq, session, store, recorded| {
            let current = snapshot(store);
            match seq {
                39 => {
                    assert_eq!(session.current_connection_id(), Some(1));
                    assert!(!session.is_ready());
                    assert_eq!(session.self_client_id(), Some(3));
                    assert_eq!(session.current_channel_id(), Some(2));
                    assert!(session.view(0).members.is_empty());
                }
                41 | 42 => {
                    assert!(session.is_ready());
                    assert_eq!(session.current_connection_id(), Some(1));
                    assert_eq!(current.channel_id, Some(DecimalId(2)));
                    assert_eq!(member_ids(&current), vec!["ts6:1:2", "ts6:1:3", "ts6:1:4"]);
                    assert!(recorded_activities(recorded).is_empty());
                }
                75 => {
                    assert_eq!(session.current_connection_id(), Some(1));
                    assert!(session.is_ready());
                    assert_eq!(member_ids(&current), vec!["ts6:1:2", "ts6:1:3", "ts6:1:4"]);
                }
                111 | 128 => {
                    assert_eq!(session.current_connection_id(), Some(8));
                    assert!(session.is_ready());
                    assert_eq!(current.connection_id, Some(DecimalId(8)));
                    assert_eq!(current.self_client_id, Some(DecimalId(9)));
                    assert_eq!(current.channel_id, Some(DecimalId(2)));
                    assert_eq!(member_ids(&current), vec!["ts6:8:5", "ts6:8:6", "ts6:8:9"]);
                    assert!(recorded_activities(recorded).is_empty());
                }
                143 => {
                    assert_eq!(
                        member_ids(&current),
                        vec!["ts6:8:5", "ts6:8:6", "ts6:8:9", "ts6:8:56"]
                    );
                    let activities = recorded_activities(recorded);
                    assert_eq!(activities.len(), 1);
                    assert_eq!(activities[0].kind, crate::domain::ActivityKind::Join);
                    assert_eq!(activities[0].member_id, "ts6:8:56");
                }
                149 => {
                    assert_eq!(member_ids(&current), vec!["ts6:8:5", "ts6:8:6", "ts6:8:9"]);
                    let activities = recorded_activities(recorded);
                    assert_eq!(activities.len(), 2);
                    assert_eq!(activities[1].kind, crate::domain::ActivityKind::Leave);
                    assert_eq!(activities[1].member_id, "ts6:8:56");
                }
                153 => {
                    assert_eq!(session.current_connection_id(), Some(8));
                    assert!(!session.is_ready());
                    assert_eq!(session.current_channel_id(), None);
                    assert!(current.members.is_empty());
                    assert_eq!(recorded_activities(recorded).len(), 2);
                }
                158 => {
                    assert_eq!(session.current_connection_id(), Some(1));
                    assert!(session.is_ready());
                    assert_eq!(current.connection_id, Some(DecimalId(1)));
                    assert_eq!(current.self_client_id, Some(DecimalId(3)));
                    assert_eq!(current.channel_id, Some(DecimalId(2)));
                    assert_eq!(member_ids(&current), vec!["ts6:1:2", "ts6:1:3", "ts6:1:4"]);
                    assert_eq!(recorded_activities(recorded).len(), 2);
                }
                174 => {
                    assert_eq!(session.current_connection_id(), Some(1));
                    assert!(session.is_ready());
                    assert_eq!(current.connection_id, Some(DecimalId(1)));
                    assert_eq!(member_ids(&current), vec!["ts6:1:2", "ts6:1:3", "ts6:1:4"]);
                }
                _ => {}
            }
        },
    );
    assert!(session.is_ready());
    assert_eq!(session.current_connection_id(), Some(1));
    assert_eq!(session.self_client_id(), Some(3));
    let current = snapshot(&store);
    assert_eq!(current.sync_state, SyncState::Ready);
    assert_eq!(current.source, DataSourceKind::Ts6);
    assert_eq!(current.connection_id, Some(DecimalId(1)));
    assert_eq!(current.self_client_id, Some(DecimalId(3)));
    assert_eq!(current.channel_id, Some(DecimalId(2)));
    assert_eq!(current.server_name.as_deref(), Some("[REDACTED]"));
    assert_eq!(member_ids(&current), vec!["ts6:1:2", "ts6:1:3", "ts6:1:4"]);
    let activities = recorded_activities(&recorded);
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0].member_id, "ts6:8:56");
    assert_eq!(activities[1].member_id, "ts6:8:56");
}

#[test]
fn t604_synthetic_cross_connection_and_reconnect_client_id_reuse_does_not_leak() {
    let (store, recorded) = new_store();
    let mut session = Ts6Session::new();
    let auth = json!({
        "type": "auth",
        "status": {"code": 0},
        "payload": {
            "apiKey": "[REDACTED]",
            "currentConnectionId": 1,
            "connections": [
                {
                    "id": 1,
                    "clientId": 10,
                    "status": 4,
                    "properties": {"name": "ServerA"},
                    "channelInfos": {
                        "rootChannels": [
                            {"id": "1", "parentId": "0", "properties": {"name": "Alpha"}}
                        ]
                    },
                    "clientInfos": [
                        {
                            "id": 10,
                            "channelId": "1",
                            "properties": {
                                "nickname": "AliceA",
                                "away": true,
                                "inputMuted": true,
                                "outputMuted": false,
                                "isRecording": false,
                                "isPrioritySpeaker": false,
                                "inputHardware": true,
                                "inputDeactivated": false,
                                "flagTalking": true
                            }
                        },
                        {
                            "id": 11,
                            "channelId": "1",
                            "properties": {
                                "nickname": "PeerA",
                                "away": false,
                                "inputMuted": false,
                                "outputMuted": false,
                                "isRecording": false,
                                "isPrioritySpeaker": false,
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        }
                    ]
                },
                {
                    "id": 2,
                    "clientId": 20,
                    "status": 4,
                    "properties": {"name": "ServerB"},
                    "channelInfos": {
                        "rootChannels": [
                            {"id": "5", "parentId": "0", "properties": {"name": "Beta"}}
                        ]
                    },
                    "clientInfos": [
                        {
                            "id": 20,
                            "channelId": "5",
                            "properties": {
                                "nickname": "SelfB",
                                "away": false,
                                "inputMuted": false,
                                "outputMuted": false,
                                "isRecording": false,
                                "isPrioritySpeaker": false,
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        }
                    ]
                }
            ]
        }
    });
    apply_frame(&mut session, &store, auth, 1);
    let current = snapshot(&store);
    assert_eq!(current.connection_id, Some(DecimalId(1)));
    assert_eq!(member_ids(&current), vec!["ts6:1:10", "ts6:1:11"]);
    let alice_a = member_by_id(&current, "ts6:1:10");
    assert_eq!(alice_a.nickname, "AliceA");
    assert!(alice_a.away);
    assert!(alice_a.input_muted);
    assert_eq!(alice_a.talk_status, TalkStatus::Talking);
    let first_session = current.session_id;

    apply_frame(
        &mut session,
        &store,
        json!({"type": "currentConnectionIdChanged", "payload": {"connectionId": 2}}),
        2,
    );
    let current = snapshot(&store);
    assert_eq!(current.session_id, DecimalId(first_session.0 + 1));
    assert_eq!(current.connection_id, Some(DecimalId(2)));
    assert_eq!(member_ids(&current), vec!["ts6:2:20"]);
    assert!(current
        .members
        .iter()
        .all(|member| !member.id.starts_with("ts6:1:")));

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 2,
                "clientId": 10,
                "newChannelId": "5",
                "oldChannelId": "0",
                "properties": {
                    "nickname": "BobB",
                    "away": false,
                    "inputMuted": false,
                    "outputMuted": false,
                    "isRecording": true,
                    "isPrioritySpeaker": false,
                    "inputHardware": true,
                    "inputDeactivated": false,
                    "flagTalking": false
                }
            }
        }),
        3,
    );
    let current = snapshot(&store);
    assert_eq!(member_ids(&current), vec!["ts6:2:20", "ts6:2:10"]);
    let bob_b = member_by_id(&current, "ts6:2:10");
    assert_eq!(bob_b.nickname, "BobB");
    assert!(!bob_b.away);
    assert!(!bob_b.input_muted);
    assert!(bob_b.is_recording);
    assert_eq!(bob_b.talk_status, TalkStatus::Silent);

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {
                "connectionId": 2,
                "clientId": 10,
                "isWhisper": true,
                "status": 1
            }
        }),
        4,
    );
    let current = snapshot(&store);
    assert_eq!(
        member_by_id(&current, "ts6:2:10").talk_status,
        TalkStatus::Whispering
    );

    apply_frame(
        &mut session,
        &store,
        json!({"type": "currentConnectionIdChanged", "payload": {"connectionId": 1}}),
        5,
    );
    let current = snapshot(&store);
    assert_eq!(current.connection_id, Some(DecimalId(1)));
    assert_eq!(member_ids(&current), vec!["ts6:1:10", "ts6:1:11"]);
    let alice_a = member_by_id(&current, "ts6:1:10");
    assert_eq!(alice_a.nickname, "AliceA");
    assert!(alice_a.away);
    assert!(alice_a.input_muted);
    assert!(!alice_a.is_recording);
    assert_eq!(alice_a.talk_status, TalkStatus::Talking);
    assert_eq!(recorded_activities(&recorded).len(), 1);
    let reconnect_baseline_session = current.session_id;

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 1, "info": null}
        }),
        6,
    );
    assert!(!session.is_ready());
    assert!(snapshot(&store).members.is_empty());

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 2, "info": {"clientId": 10}}
        }),
        7,
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "channels",
            "payload": {
                "connectionId": 1,
                "info": {
                    "rootChannels": [
                        {"id": "10", "parentId": "0", "properties": {"name": "Gamma"}}
                    ]
                }
            }
        }),
        8,
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 10,
                "newChannelId": "10",
                "oldChannelId": "0",
                "properties": {
                    "nickname": "CarolC",
                    "away": false,
                    "inputMuted": false,
                    "outputMuted": false,
                    "isRecording": false,
                    "isPrioritySpeaker": false,
                    "inputHardware": true,
                    "inputDeactivated": false,
                    "flagTalking": false
                }
            }
        }),
        9,
    );
    apply_frame(
        &mut session,
        &store,
        json!({"type": "channelsSubscribed", "payload": {"connectionId": 1}}),
        10,
    );
    assert!(!session.is_ready());
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 4, "info": {"clientId": 10}}
        }),
        11,
    );
    assert!(session.is_ready());
    let current = snapshot(&store);
    assert!(current.session_id.0 > reconnect_baseline_session.0);
    assert_eq!(current.connection_id, Some(DecimalId(1)));
    assert_eq!(member_ids(&current), vec!["ts6:1:10"]);
    let carol_c = member_by_id(&current, "ts6:1:10");
    assert_eq!(carol_c.nickname, "CarolC");
    assert!(!carol_c.away);
    assert!(!carol_c.input_muted);
    assert!(!carol_c.is_recording);
    assert_eq!(carol_c.talk_status, TalkStatus::Silent);
    assert_eq!(recorded_activities(&recorded).len(), 1);

    apply_frame(
        &mut session,
        &store,
        json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 0}}),
        12,
    );
    assert!(session.is_ready());
    assert_eq!(session.current_connection_id(), Some(2));
    let current = snapshot(&store);
    assert_eq!(current.connection_id, Some(DecimalId(2)));
    assert_eq!(member_ids(&current), vec!["ts6:2:10", "ts6:2:20"]);
    let bob_b = member_by_id(&current, "ts6:2:10");
    assert_eq!(bob_b.nickname, "BobB");
    assert_eq!(bob_b.talk_status, TalkStatus::Whispering);
    assert!(bob_b.is_recording);
    assert_eq!(recorded_activities(&recorded).len(), 1);
}

#[test]
fn syncing_member_changes_are_silent_and_property_updates_preserve_missing_fields() {
    let (store, recorded) = new_store();
    let mut session = Ts6Session::new();
    let reset = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 1, "info": null}
        }),
        1,
    );
    assert_eq!(reset.len(), 1);
    assert!(matches!(reset[0], SessionOutput::Reset(_)));
    for (now_ms, frame) in [
        (
            2,
            json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 2, "info": {"clientId": 1}}}),
        ),
        (
            3,
            json!({"type": "serverPropertiesUpdated", "payload": {"connectionId": 1, "properties": {"name": "Srv"}}}),
        ),
        (
            4,
            json!({
                "type": "channels",
                "payload": {
                    "connectionId": 1,
                    "info": {"rootChannels": [{"id": "2", "parentId": "0", "properties": {"name": "Room"}}]}
                }
            }),
        ),
        (
            5,
            json!({
                "type": "clientMoved",
                "payload": {
                    "connectionId": 1,
                    "clientId": 1,
                    "newChannelId": "2",
                    "oldChannelId": "0",
                    "properties": {"nickname": "Self", "away": false, "inputMuted": false, "inputHardware": true, "inputDeactivated": false}
                }
            }),
        ),
        (
            6,
            json!({
                "type": "clientMoved",
                "payload": {
                    "connectionId": 1,
                    "clientId": 2,
                    "newChannelId": "2",
                    "oldChannelId": "0",
                    "properties": {
                        "nickname": "Bob",
                        "away": true,
                        "inputMuted": true,
                        "isRecording": true,
                        "isPrioritySpeaker": true,
                        "inputHardware": true,
                        "inputDeactivated": false
                    }
                }
            }),
        ),
        (
            7,
            json!({
                "type": "clientMoved",
                "payload": {
                    "connectionId": 1,
                    "clientId": 3,
                    "newChannelId": "2",
                    "oldChannelId": "0",
                    "properties": {"nickname": "Carol", "inputHardware": false, "inputDeactivated": false}
                }
            }),
        ),
        (
            8,
            // An earlier status supplied the identity. Without confirmation in
            // status 4, the staged data still waits for explicit subscription.
            json!({"type": "connectStatusChanged", "payload": {"connectionId": 1, "status": 4}}),
        ),
    ] {
        let outputs = apply_frame(&mut session, &store, frame, now_ms);
        assert!(outputs.is_empty(), "同步阶段应保持静默: {outputs:?}");
        assert!(!session.is_ready());
    }
    let ready_outputs = apply_frame(
        &mut session,
        &store,
        json!({"type": "channelsSubscribed", "payload": {"connectionId": 1}}),
        9,
    );
    assert_eq!(ready_outputs.len(), 1);
    assert!(matches!(ready_outputs[0], SessionOutput::Snapshot(_)));
    assert!(session.is_ready());
    assert!(recorded_activities(&recorded).is_empty());
    let current = snapshot(&store);
    assert_eq!(current.server_name.as_deref(), Some("Srv"));
    assert_eq!(current.channel_id, Some(DecimalId(2)));
    assert_eq!(current.channel_name.as_deref(), Some("Room"));
    assert_eq!(member_ids(&current), vec!["ts6:1:1", "ts6:1:2", "ts6:1:3"]);
    let carol = member_by_id(&current, "ts6:1:3");
    assert!(!carol.away);
    assert!(!carol.is_recording);
    assert!(!carol.priority_speaker);
    assert!(carol.input_hardware_disabled);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"inputMuted": false}}
        }),
        10,
    );
    assert_eq!(outputs.len(), 1);
    let current = snapshot(&store);
    let bob = member_by_id(&current, "ts6:1:2");
    assert!(!bob.input_muted);
    assert!(bob.away);
    assert!(bob.is_recording);
    assert!(bob.priority_speaker);
    let delta = recorded_deltas(&recorded).pop().expect("应有增量事件");
    let patch = delta.patch.expect("应有成员补丁");
    assert_eq!(patch.input_muted, Some(false));
    assert_eq!(patch.away, None);
    assert_eq!(patch.is_recording, None);
    assert_eq!(patch.priority_speaker, None);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {
                "connectionId": 1,
                "clientId": 2,
                "properties": {"away": 0, "isRecording": false, "isPrioritySpeaker": false}
            }
        }),
        11,
    );
    assert_eq!(outputs.len(), 1);
    let current = snapshot(&store);
    let bob = member_by_id(&current, "ts6:1:2");
    assert!(!bob.away);
    assert!(!bob.is_recording);
    assert!(!bob.priority_speaker);
    assert!(!bob.input_muted);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {}}
        }),
        12,
    );
    assert!(outputs.is_empty());

    let delta_count_before = recorded_deltas(&recorded).len();
    for (now_ms, flag, value) in [
        (13, "away", true),
        (14, "inputMuted", true),
        (15, "outputMuted", true),
        (16, "isRecording", true),
        (17, "inputHardware", false),
        (18, "inputHardware", true),
        (19, "inputDeactivated", true),
        (20, "inputDeactivated", false),
        (21, "isPrioritySpeaker", true),
        (22, "flagTalking", true),
    ] {
        let outputs = apply_frame(
            &mut session,
            &store,
            json!({
                "type": "clientSelfPropertyUpdated",
                "payload": {"connectionId": 1, "flag": flag, "newValue": value}
            }),
            now_ms,
        );
        assert_eq!(outputs.len(), 1, "{flag}");
    }
    let current = snapshot(&store);
    let self_member = member_by_id(&current, "ts6:1:1");
    assert!(self_member.away);
    assert!(self_member.input_muted);
    assert!(self_member.output_muted);
    assert!(self_member.is_recording);
    assert!(!self_member.input_hardware_disabled);
    assert!(self_member.priority_speaker);
    assert_eq!(self_member.talk_status, TalkStatus::Talking);
    assert_eq!(self_member.talk_started_at_ms, Some(22));
    assert_eq!(recorded_deltas(&recorded).len(), delta_count_before + 10);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": "flagTalking", "newValue": false}
        }),
        23,
    );
    assert_eq!(outputs.len(), 1);
    let current = snapshot(&store);
    let self_member = member_by_id(&current, "ts6:1:1");
    assert_eq!(self_member.talk_status, TalkStatus::Silent);
    assert_eq!(self_member.talk_started_at_ms, None);
    assert_eq!(self_member.last_talk_ended_at_ms, Some(23));
}

#[test]
fn filters_unknown_members_invalid_whispers_and_out_of_channel_talk() {
    let (store, recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 1,
                "connections": [{
                    "id": 1,
                    "clientId": 1,
                    "status": 4,
                    "properties": {"name": "Srv"},
                    "channelInfos": {
                        "rootChannels": [
                            {"id": "2", "parentId": "0", "properties": {"name": "Room"}},
                            {"id": "3", "parentId": "0", "properties": {"name": "Other"}}
                        ]
                    },
                    "clientInfos": [
                        {"id": 1, "channelId": "2", "properties": {"nickname": "Self", "inputHardware": true, "inputDeactivated": false}},
                        {"id": 2, "channelId": "2", "properties": {"nickname": "Alice", "inputHardware": true, "inputDeactivated": false}},
                        {"id": 3, "channelId": "3", "properties": {"nickname": "Bob", "inputHardware": true, "inputDeactivated": false}}
                    ]
                }]
            }
        }),
        1,
    );
    let current = snapshot(&store);
    assert_eq!(member_ids(&current), vec!["ts6:1:1", "ts6:1:2"]);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 99, "status": 1, "isWhisper": false}
        }),
        2,
    );
    assert!(outputs.is_empty());
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 3, "status": 1, "isWhisper": true}
        }),
        3,
    );
    assert!(outputs.is_empty());
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 98, "status": 1, "isWhisper": true}
        }),
        4,
    );
    assert!(outputs.is_empty());
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {
                "connectionId": 1,
                "clientId": 99,
                "properties": {"nickname": "Ghost", "away": true}
            }
        }),
        5,
    );
    assert!(outputs.is_empty());
    assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:1:1", "ts6:1:2"]);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 97,
                "newChannelId": "2",
                "oldChannelId": "0"
            }
        }),
        5,
    );
    assert!(outputs.is_empty());
    assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:1:1", "ts6:1:2"]);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientSelfPropertyUpdated",
            "payload": {"connectionId": 1, "flag": "inputMuted", "newValue": true}
        }),
        6,
    );
    assert_eq!(outputs.len(), 1);
    assert!(member_by_id(&snapshot(&store), "ts6:1:1").input_muted);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 2, "status": 1, "isWhisper": true}
        }),
        7,
    );
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 2, "status": 0, "isWhisper": false}
        }),
        8,
    );
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Silent
    );
    let invalid = session.handle_frame(
        9,
        &json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 2, "status": 7, "isWhisper": false}
        }),
    );
    assert!(invalid.is_err());

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 3,
                "newChannelId": "2",
                "oldChannelId": "3"
            }
        }),
        10,
    );
    assert_eq!(outputs.len(), 1);
    assert!(
        matches!(&outputs[0], SessionOutput::MemberJoined { member, .. } if member.id == "ts6:1:3" && member.nickname == "Bob")
    );
    assert_eq!(
        member_ids(&snapshot(&store)),
        vec!["ts6:1:1", "ts6:1:2", "ts6:1:3"]
    );
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 3,
                "newChannelId": "0",
                "oldChannelId": "2"
            }
        }),
        11,
    );
    assert_eq!(outputs.len(), 1);
    assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:1:1", "ts6:1:2"]);
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 3, "status": 1, "isWhisper": true}
        }),
        12,
    );
    assert!(outputs.is_empty());
    let activities = recorded_activities(&recorded);
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0].member_id, "ts6:1:3");
    assert_eq!(activities[0].kind, crate::domain::ActivityKind::Join);
    assert_eq!(activities[1].member_id, "ts6:1:3");
    assert_eq!(activities[1].kind, crate::domain::ActivityKind::Leave);
}

#[test]
fn auth_selection_prefers_current_then_ready_then_active_snapshot_fallback() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 0,
                "connections": [
                    {"id": 1, "clientId": 10, "status": 1, "clientInfos": []},
                    {
                        "id": 2,
                        "clientId": 20,
                        "status": 4,
                        "properties": {"name": "Srv"},
                        "channelInfos": {"rootChannels": [{"id": "2", "parentId": "0", "properties": {"name": "Room"}}]},
                        "clientInfos": [{"id": 20, "channelId": "2", "properties": {"nickname": "Self"}}]
                    }
                ]
            }
        }),
        1,
    );
    assert_eq!(session.current_connection_id(), Some(2));
    assert!(session.is_ready());

    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new_for_redacted_fixture_replay();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 0,
                "connections": [{
                    "id": 3,
                    "clientId": 30,
                    "status": "[REDACTED]",
                    "properties": {"name": "Srv"},
                    "channelInfos": {"rootChannels": [{"id": "6", "parentId": "0", "properties": {"name": "Room"}}]},
                    "clientInfos": [{"id": 30, "channelId": "6", "properties": {"nickname": "Self"}}]
                }]
            }
        }),
        2,
    );
    assert_eq!(session.current_connection_id(), Some(3));
    assert!(session.is_ready());
    let current = snapshot(&store);
    assert_eq!(member_ids(&current), vec!["ts6:3:30"]);
    let member = &current.members[0];
    assert!(!member.away);
    assert!(!member.is_recording);
    assert!(!member.priority_speaker);
    assert!(!member.input_muted);
    assert!(!member.output_muted);
    assert!(!member.input_hardware_disabled);
}

#[test]
fn auth_selection_preserves_connections_array_order_for_ready_fallback() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 0,
                "connections": [
                    {
                        "id": 8,
                        "clientId": 80,
                        "status": 4,
                        "properties": {"name": "Eight"},
                        "channelInfos": {
                            "rootChannels": [
                                {"id": "80", "parentId": "0", "properties": {"name": "Room8"}}
                            ]
                        },
                        "clientInfos": [
                            {"id": 80, "channelId": "80", "properties": {"nickname": "Self8"}}
                        ]
                    },
                    {
                        "id": 1,
                        "clientId": 10,
                        "status": 4,
                        "properties": {"name": "One"},
                        "channelInfos": {
                            "rootChannels": [
                                {"id": "10", "parentId": "0", "properties": {"name": "Room1"}}
                            ]
                        },
                        "clientInfos": [
                            {"id": 10, "channelId": "10", "properties": {"nickname": "Self1"}}
                        ]
                    }
                ]
            }
        }),
        1,
    );
    assert_eq!(session.current_connection_id(), Some(8));
    assert!(session.is_ready());
    let current = snapshot(&store);
    assert_eq!(current.connection_id, Some(DecimalId(8)));
    assert_eq!(member_ids(&current), vec!["ts6:8:80"]);
}

#[test]
fn default_session_rejects_unknown_missing_invalid_and_redacted_auth_status() {
    for status in [
        Some(json!(5)),
        None,
        Some(json!("invalid")),
        Some(json!("[REDACTED]")),
    ] {
        let mut connection = json!({
            "id": 4,
            "clientId": 6,
            "properties": {"name": "Srv"},
            "channelInfos": {
                "rootChannels": [
                    {"id": "1", "parentId": "0", "properties": {"name": "Lobby"}}
                ]
            },
            "clientInfos": [
                {"id": 6, "channelId": "1", "properties": {"nickname": "Self"}}
            ]
        });
        if let Some(status) = status {
            connection["status"] = status;
        }
        for current_connection_id in [0, 4] {
            let (store, _recorded) = new_store();
            let mut session = Ts6Session::new();
            apply_frame(
                &mut session,
                &store,
                json!({
                    "type": "auth",
                    "status": {"code": 0},
                    "payload": {
                        "currentConnectionId": current_connection_id,
                        "connections": [connection.clone()]
                    }
                }),
                1,
            );
            assert!(
                !session.is_ready(),
                "status={connection:?} current={current_connection_id}"
            );
            assert_eq!(session.sync_state(), SyncState::Syncing);
            assert!(snapshot(&store).members.is_empty());
        }
    }
}

#[test]
fn redacted_fixture_replay_allows_only_redacted_status_fallback() {
    for (status, expected_ready) in [
        (Some(json!("[REDACTED]")), true),
        (Some(json!(5)), false),
        (None, false),
        (Some(json!("invalid")), false),
    ] {
        let mut connection = json!({
            "id": 4,
            "clientId": 6,
            "properties": {"name": "Srv"},
            "channelInfos": {
                "rootChannels": [
                    {"id": "1", "parentId": "0", "properties": {"name": "Lobby"}}
                ]
            },
            "clientInfos": [
                {"id": 6, "channelId": "1", "properties": {"nickname": "Self"}}
            ]
        });
        if let Some(status) = status {
            connection["status"] = status;
        }
        let (store, _recorded) = new_store();
        let mut session = Ts6Session::new_for_redacted_fixture_replay();
        apply_frame(
            &mut session,
            &store,
            json!({
                "type": "auth",
                "status": {"code": 0},
                "payload": {
                    "currentConnectionId": 0,
                    "connections": [connection]
                }
            }),
            1,
        );
        assert_eq!(session.is_ready(), expected_ready);
        if expected_ready {
            assert_eq!(session.current_connection_id(), Some(4));
            assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:4:6"]);
        } else {
            assert_eq!(session.sync_state(), SyncState::Syncing);
            assert!(snapshot(&store).members.is_empty());
        }
    }
}

#[test]
fn session_surfaces_incompatible_auth_payload() {
    let frame = json!({
        "type": "auth",
        "status": {"code": 0},
        "payload": {"connections": {"bad": true}}
    });
    let mut session = Ts6Session::new();
    assert_eq!(
        session.handle_frame(1, &frame),
        Err(ProtocolError::IncompatiblePayload)
    );
    assert!(session.is_protocol_incompatible());
    assert!(!session.is_ready());
    assert_eq!(session.sync_state(), SyncState::Syncing);

    let mut json_session = Ts6Session::new();
    assert!(json_session.handle_json(1, &frame.to_string()).is_empty());
    assert!(json_session.is_protocol_incompatible());
    assert!(!json_session.is_ready());
    assert_eq!(json_session.sync_state(), SyncState::Syncing);

    let malformed_fields = json!({
        "type": "auth",
        "status": {"code": 0},
        "payload": {"connections": [{"id": 4, "clientInfos": "bad"}]}
    });
    assert_eq!(
        session.handle_frame(2, &malformed_fields),
        Err(ProtocolError::IncompatiblePayload)
    );
}

#[test]
fn self_channel_switch_clears_stale_talk_state_of_other_members() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 1,
                "connections": [{
                    "id": 1,
                    "clientId": 1,
                    "status": 4,
                    "properties": {"name": "Srv"},
                    "channelInfos": {
                        "rootChannels": [
                            {"id": "10", "parentId": "0", "properties": {"name": "A"}},
                            {"id": "20", "parentId": "0", "properties": {"name": "B"}}
                        ]
                    },
                    "clientInfos": [
                        {
                            "id": 1,
                            "channelId": "10",
                            "properties": {
                                "nickname": "Self",
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        },
                        {
                            "id": 2,
                            "channelId": "10",
                            "properties": {
                                "nickname": "Alice",
                                "flagTalking": true,
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        }
                    ]
                }]
            }
        }),
        1,
    );
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 1,
                "newChannelId": "20",
                "oldChannelId": "10"
            }
        }),
        2,
    );
    assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:1:1"]);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {
                "connectionId": 1,
                "clientId": 2,
                "status": 0,
                "isWhisper": false
            }
        }),
        3,
    );
    assert!(outputs.is_empty());

    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 1,
                "newChannelId": "10",
                "oldChannelId": "20"
            }
        }),
        4,
    );
    let current = snapshot(&store);
    let alice = member_by_id(&current, "ts6:1:2");
    assert_eq!(alice.talk_status, TalkStatus::Silent);
    assert_eq!(alice.talk_started_at_ms, None);
    assert_eq!(alice.last_talk_ended_at_ms, None);
}

#[test]
fn client_moved_to_zero_removes_cached_identity_before_client_id_reuse() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0},
            "payload": {
                "currentConnectionId": 1,
                "connections": [{
                    "id": 1,
                    "clientId": 1,
                    "status": 4,
                    "properties": {"name": "Srv"},
                    "channelInfos": {
                        "rootChannels": [
                            {"id": "10", "parentId": "0", "properties": {"name": "Room"}}
                        ]
                    },
                    "clientInfos": [
                        {
                            "id": 1,
                            "channelId": "10",
                            "properties": {
                                "nickname": "Self",
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        },
                        {
                            "id": 2,
                            "channelId": "10",
                            "properties": {
                                "nickname": "OldAlice",
                                "away": true,
                                "flagTalking": true,
                                "inputMuted": true,
                                "outputMuted": true,
                                "isRecording": true,
                                "isPrioritySpeaker": true,
                                "inputHardware": true,
                                "inputDeactivated": false
                            }
                        }
                    ]
                }]
            }
        }),
        1,
    );
    let current = snapshot(&store);
    let alice = member_by_id(&current, "ts6:1:2");
    assert_eq!(alice.nickname, "OldAlice");
    assert!(alice.away);
    assert!(alice.input_muted);
    assert!(alice.is_recording);
    assert_eq!(alice.talk_status, TalkStatus::Talking);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 2,
                "newChannelId": "0",
                "oldChannelId": "10"
            }
        }),
        2,
    );
    assert!(matches!(
        outputs.as_slice(),
        [SessionOutput::MemberLeft { member_id, .. }] if member_id == "ts6:1:2"
    ));
    assert_eq!(member_ids(&snapshot(&store)), vec!["ts6:1:1"]);

    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {
                "connectionId": 1,
                "clientId": 2,
                "newChannelId": "10",
                "oldChannelId": "0",
                "properties": {"nickname": "NewAlice"}
            }
        }),
        3,
    );
    assert!(matches!(
        outputs.as_slice(),
        [SessionOutput::MemberJoined { member, .. }] if member.nickname == "NewAlice"
    ));
    let current = snapshot(&store);
    let alice = member_by_id(&current, "ts6:1:2");
    assert_eq!(alice.nickname, "NewAlice");
    assert!(!alice.away);
    assert!(!alice.input_muted);
    assert!(!alice.output_muted);
    assert!(!alice.is_recording);
    assert!(!alice.priority_speaker);
    assert_eq!(alice.talk_status, TalkStatus::Silent);
    assert_eq!(alice.talk_started_at_ms, None);
    assert_eq!(alice.last_talk_ended_at_ms, None);
}

#[test]
fn transport_disconnect_resets_without_activities() {
    let (mut session, store, recorded) = replay_fixture("smoke/already-joined.json");
    let outputs = session.disconnect(100);
    apply_outputs(&store, outputs, 100).expect("应用断线重置失败");
    assert_eq!(session.current_connection_id(), None);
    assert!(!session.is_ready());
    let current = snapshot(&store);
    assert_eq!(current.sync_state, SyncState::Syncing);
    assert!(current.members.is_empty());
    assert_eq!(current.connection_id, None);
    assert!(recorded_activities(&recorded).is_empty());
    assert!(session.disconnect(101).is_empty());
}

#[test]
fn dual_ready_servers_switch_on_self_channel_move_mic_activation_or_self_talk_only() {
    let (store, recorded) = new_store();
    let mut session = Ts6Session::new();
    let auth_outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "auth",
            "status": {"code": 0, "message": "ok"},
            "payload": {
                "currentConnectionId": 2,
                "connections": [
                    {
                        "id": 1,
                        "clientId": 10,
                        "status": 4,
                        "properties": {"name": "Server-1"},
                        "channelInfos": {
                            "rootChannels": [
                                {"id": "100", "parentId": "0", "properties": {"name": "S1-RoomA"}},
                                {"id": "101", "parentId": "0", "properties": {"name": "S1-RoomB"}}
                            ]
                        },
                        "clientInfos": [
                            {
                                "id": 10,
                                "channelId": "100",
                                "properties": {"nickname": "MeS1", "inputHardware": false, "inputDeactivated": false}
                            },
                            {
                                "id": 11,
                                "channelId": "100",
                                "properties": {"nickname": "PeerA", "inputHardware": true, "inputDeactivated": false}
                            },
                            {
                                "id": 12,
                                "channelId": "101",
                                "properties": {"nickname": "PeerB", "inputHardware": true, "inputDeactivated": false}
                            }
                        ]
                    },
                    {
                        "id": 2,
                        "clientId": 20,
                        "status": 4,
                        "properties": {"name": "Server-2"},
                        "channelInfos": {
                            "rootChannels": [
                                {"id": "200", "parentId": "0", "properties": {"name": "S2-Lobby"}}
                            ]
                        },
                        "clientInfos": [
                            {
                                "id": 20,
                                "channelId": "200",
                                "properties": {"nickname": "MeS2", "inputHardware": true, "inputDeactivated": false}
                            },
                            {
                                "id": 21,
                                "channelId": "200",
                                "properties": {"nickname": "PeerS2", "inputHardware": true, "inputDeactivated": false}
                            }
                        ]
                    }
                ]
            }
        }),
        10,
    );
    assert!(matches!(auth_outputs.as_slice(), [SessionOutput::Reset(_)]));
    assert_eq!(session.current_connection_id(), Some(2));
    assert_eq!(snapshot(&store).channel_name.as_deref(), Some("S2-Lobby"));

    // 1. 后台服务器 1 上其他成员发言或移动，绝不抢占当前显示的服务器 2
    let peer_talk = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 11, "isWhisper": false, "status": 1}
        }),
        20,
    );
    assert!(peer_talk.is_empty());
    let peer_move = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 11, "newChannelId": "101", "oldChannelId": "100"}
        }),
        21,
    );
    assert!(peer_move.is_empty());
    assert_eq!(session.current_connection_id(), Some(2));
    assert_eq!(snapshot(&store).channel_name.as_deref(), Some("S2-Lobby"));

    // 2. 自己在服务器 1 切换频道（RoomA -> RoomB），立即切回显示服务器 1 的 RoomB 且不产生虚假动态条
    let self_move = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 10, "newChannelId": "101", "oldChannelId": "100"}
        }),
        30,
    );
    assert!(matches!(self_move.as_slice(), [SessionOutput::Reset(_)]));
    assert_eq!(session.current_connection_id(), Some(1));
    let s1 = snapshot(&store);
    assert_eq!(s1.server_name.as_deref(), Some("Server-1"));
    assert_eq!(s1.channel_name.as_deref(), Some("S1-RoomB"));
    assert_eq!(member_ids(&s1), vec!["ts6:1:10", "ts6:1:11", "ts6:1:12"]);
    assert!(recorded_activities(&recorded).is_empty());

    // 3. 在服务器 2 上重新激活麦克风（先置 inputHardware=false 再激活为 true），立即切回服务器 2
    let _ = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 2, "clientId": 20, "properties": {"inputHardware": false}}
        }),
        40,
    );
    assert_eq!(session.current_connection_id(), Some(1));
    let mic_activate = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 2, "clientId": 20, "properties": {"inputHardware": true}}
        }),
        50,
    );
    assert!(matches!(mic_activate.as_slice(), [SessionOutput::Reset(_)]));
    assert_eq!(session.current_connection_id(), Some(2));
    assert_eq!(snapshot(&store).server_name.as_deref(), Some("Server-2"));

    // 4. 自己在后台服务器 1 开口发言，立即切回显示服务器 1 且自身亮灯
    let self_talk = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "talkStatusChanged",
            "payload": {"connectionId": 1, "clientId": 10, "isWhisper": false, "status": 1}
        }),
        60,
    );
    assert!(matches!(self_talk.as_slice(), [SessionOutput::Reset(_)]));
    assert_eq!(session.current_connection_id(), Some(1));
    let s1_talking = snapshot(&store);
    assert_eq!(
        member_by_id(&s1_talking, "ts6:1:10").talk_status,
        TalkStatus::Talking
    );
    assert!(recorded_activities(&recorded).is_empty());
}

fn single_server_whisper_auth(peer_talking: bool) -> Value {
    json!({
        "type": "auth",
        "status": {"code": 0, "message": "ok"},
        "payload": {
            "currentConnectionId": 1,
            "connections": [{
                "id": 1,
                "clientId": 1,
                "status": 4,
                "properties": {"name": "Srv"},
                "channelInfos": {
                    "rootChannels": [
                        {"id": "10", "parentId": "0", "properties": {"name": "RoomA"}},
                        {"id": "20", "parentId": "0", "properties": {"name": "RoomB"}}
                    ]
                },
                "clientInfos": [
                    {
                        "id": 1,
                        "channelId": "10",
                        "properties": {
                            "nickname": "Self",
                            "inputHardware": true,
                            "inputDeactivated": false,
                            "inputMuted": false
                        }
                    },
                    {
                        "id": 2,
                        "channelId": "10",
                        "properties": {
                            "nickname": "Alice",
                            "flagTalking": peer_talking,
                            "inputHardware": true,
                            "inputDeactivated": false
                        }
                    }
                ]
            }]
        }
    })
}

fn talk_frame(connection_id: u64, client_id: u64, status: u8, is_whisper: Value) -> Value {
    json!({
        "type": "talkStatusChanged",
        "payload": {
            "connectionId": connection_id,
            "clientId": client_id,
            "status": status,
            "isWhisper": is_whisper
        }
    })
}

#[test]
fn confirmed_whisper_survives_same_member_ordinary_updates_until_stop() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(&mut session, &store, single_server_whisper_auth(false), 1);

    // Probe sequence: confirmed whisper start, ~70ms later ordinary start, ~28ms later stop.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 10);
    let whisper = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(whisper.talk_status, TalkStatus::Whispering);
    assert_eq!(whisper.talk_started_at_ms, Some(10));
    assert_eq!(whisper.last_talk_ended_at_ms, None);

    let outputs = apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(false)), 80);
    assert!(outputs.is_empty(), "普通事件不得覆盖已确认耳语");
    let kept = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(kept.talk_status, TalkStatus::Whispering);
    assert_eq!(kept.talk_started_at_ms, Some(10));
    assert_eq!(kept.last_talk_ended_at_ms, None);

    // Ordinary property updates for the same member also keep the confirmed whisper.
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"flagTalking": true}}
        }),
        85,
    );
    assert!(outputs.is_empty());
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );

    let outputs = apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(false)), 100);
    assert_eq!(outputs.len(), 1);
    let stopped = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(stopped.talk_status, TalkStatus::Silent);
    assert_eq!(stopped.talk_started_at_ms, None);
    assert_eq!(stopped.last_talk_ended_at_ms, Some(100));

    // A stopped whisper never leaks into the next ordinary speech.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(false)), 110);
    let talking = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(talking.talk_status, TalkStatus::Talking);
    assert_eq!(talking.talk_started_at_ms, Some(110));
    apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(false)), 120);

    // Missing isWhisper defaults to ordinary talking, never whisper.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, Value::Null), 130);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
    let outputs = apply_frame(&mut session, &store, talk_frame(1, 2, 1, Value::Null), 140);
    assert!(outputs.is_empty());
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
    apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(false)), 150);

    // A stop frame always ends speech even if its isWhisper field is true.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 160);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(true)), 170);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Silent
    );

    // Self outgoing whisper keeps high-confidence evidence across ordinary updates.
    apply_frame(&mut session, &store, talk_frame(1, 1, 1, json!(true)), 200);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:1").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(session.mic_evidence(1), MicEvidence::High);
    let outputs = apply_frame(&mut session, &store, talk_frame(1, 1, 1, json!(false)), 260);
    assert!(outputs.is_empty());
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:1").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(session.mic_evidence(1), MicEvidence::High);
    apply_frame(&mut session, &store, talk_frame(1, 1, 0, json!(false)), 300);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:1").talk_status,
        TalkStatus::Silent
    );
    assert_ne!(session.mic_evidence(1), MicEvidence::High);
    apply_frame(&mut session, &store, talk_frame(1, 1, 1, json!(false)), 310);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:1").talk_status,
        TalkStatus::Talking
    );
}

#[test]
fn ordinary_continuous_talk_and_restart_after_stop_never_inherit_whisper() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(&mut session, &store, single_server_whisper_auth(false), 1);

    // Continuous ordinary talking, including frames with missing/absent/false isWhisper.
    let first = apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(false)), 10);
    assert_eq!(first.len(), 1);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
    for (now_ms, frame) in [
        (40, talk_frame(1, 2, 1, json!(false))),
        (70, talk_frame(1, 2, 1, Value::Null)),
        (
            100,
            json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 2, "status": 1}
            }),
        ),
        (
            110,
            json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 2, "status": 1, "isWhisper": false}
            }),
        ),
    ] {
        let outputs = apply_frame(&mut session, &store, frame, now_ms);
        assert!(outputs.is_empty(), "连续普通发言不得产生耳语或重复变更");
        let member = member_by_id(&snapshot(&store), "ts6:1:2").clone();
        assert_eq!(member.talk_status, TalkStatus::Talking);
        assert_eq!(member.talk_started_at_ms, Some(10));
        assert_eq!(member.last_talk_ended_at_ms, None);
    }
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"flagTalking": true}}
        }),
        115,
    );
    assert!(outputs.is_empty());
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"flagTalking": false}}
        }),
        120,
    );
    let stopped = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(stopped.talk_status, TalkStatus::Silent);
    assert_eq!(stopped.last_talk_ended_at_ms, Some(120));

    // Explicit stop ends a confirmed whisper; a restart is ordinary talking again.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 130);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(false)), 140);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Silent
    );
    let restart = apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(false)), 150);
    assert_eq!(restart.len(), 1);
    for (now_ms, frame) in [
        (180, talk_frame(1, 2, 1, json!(false))),
        (190, talk_frame(1, 2, 1, Value::Null)),
        (
            200,
            json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 2, "status": 1}
            }),
        ),
    ] {
        let outputs = apply_frame(&mut session, &store, frame, now_ms);
        assert!(outputs.is_empty());
        let member = member_by_id(&snapshot(&store), "ts6:1:2").clone();
        assert_eq!(member.talk_status, TalkStatus::Talking);
        assert_eq!(member.talk_started_at_ms, Some(150));
        assert_eq!(member.last_talk_ended_at_ms, Some(140));
    }
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"flagTalking": true}}
        }),
        210,
    );
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
}

#[test]
fn missed_stop_keeps_confirmed_whisper_until_next_stop_or_boundary() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(&mut session, &store, single_server_whisper_auth(false), 1);

    // Residual limitation: if the protocol never delivers status === 0,
    // the confirmed whisper latch must not invent a stop from elapsed time or
    // from later ordinary/missing updates; it stays Whispering until a real
    // stop frame or channel/session boundary clears it.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 10);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    for (now_ms, frame) in [
        (80, talk_frame(1, 2, 1, json!(false))),
        (200, talk_frame(1, 2, 1, json!(false))),
        (400, talk_frame(1, 2, 1, Value::Null)),
        (
            500,
            json!({
                "type": "talkStatusChanged",
                "payload": {"connectionId": 1, "clientId": 2, "status": 1}
            }),
        ),
    ] {
        let outputs = apply_frame(&mut session, &store, frame, now_ms);
        assert!(outputs.is_empty());
        let member = member_by_id(&snapshot(&store), "ts6:1:2").clone();
        assert_eq!(member.talk_status, TalkStatus::Whispering);
        assert_eq!(member.talk_started_at_ms, Some(10));
        assert_eq!(member.last_talk_ended_at_ms, None);
    }
    let outputs = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientPropertiesUpdated",
            "payload": {"connectionId": 1, "clientId": 2, "properties": {"flagTalking": true}}
        }),
        520,
    );
    assert!(outputs.is_empty());
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );

    // The next explicit stop (or channel/session rebuild) clears the latch.
    apply_frame(&mut session, &store, talk_frame(1, 2, 0, json!(false)), 600);
    let stopped = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(stopped.talk_status, TalkStatus::Silent);
    assert_eq!(stopped.last_talk_ended_at_ms, Some(600));
}

#[test]
fn whisper_state_clears_on_channel_switch_and_connection_rebuild() {
    let (store, _recorded) = new_store();
    let mut session = Ts6Session::new();
    apply_frame(&mut session, &store, single_server_whisper_auth(false), 1);

    // Self channel switch clears every member's stale talk/whisper state silently.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 10);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 1, "newChannelId": "20", "oldChannelId": "10"}
        }),
        20,
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 1, "newChannelId": "10", "oldChannelId": "20"}
        }),
        30,
    );
    let after_self_switch = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(after_self_switch.talk_status, TalkStatus::Silent);
    assert_eq!(after_self_switch.talk_started_at_ms, None);
    assert_eq!(after_self_switch.last_talk_ended_at_ms, None);

    // Another member moving channels drops its confirmed whisper latch.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 40);
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 2, "newChannelId": "20", "oldChannelId": "10"}
        }),
        50,
    );
    apply_frame(
        &mut session,
        &store,
        json!({
            "type": "clientMoved",
            "payload": {"connectionId": 1, "clientId": 2, "newChannelId": "10", "oldChannelId": "20"}
        }),
        60,
    );
    let rejoined = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(rejoined.talk_status, TalkStatus::Silent);
    assert_eq!(rejoined.talk_started_at_ms, None);
    assert_eq!(rejoined.last_talk_ended_at_ms, None);
    // A subsequent ordinary start is talking, not stale whisper.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(false)), 70);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Talking
    );

    // Connection leaving Ready and returning rebuilds a clean voice session.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 80);
    assert_eq!(
        member_by_id(&snapshot(&store), "ts6:1:2").talk_status,
        TalkStatus::Whispering
    );
    let leaving = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 2, "info": {"clientId": 1}}
        }),
        90,
    );
    assert!(matches!(leaving.as_slice(), [SessionOutput::Reset(_)]));
    let rebuilt = apply_frame(
        &mut session,
        &store,
        json!({
            "type": "connectStatusChanged",
            "payload": {"connectionId": 1, "status": 4, "info": {"clientId": 1}}
        }),
        100,
    );
    assert!(matches!(rebuilt.as_slice(), [SessionOutput::Snapshot(_)]));
    let after_rebuild = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(after_rebuild.talk_status, TalkStatus::Silent);
    assert_eq!(after_rebuild.talk_started_at_ms, None);
    assert_eq!(after_rebuild.last_talk_ended_at_ms, None);

    // An auth snapshot rebuild never infers whisper from an ordinary flagTalking value.
    apply_frame(&mut session, &store, talk_frame(1, 2, 1, json!(true)), 110);
    apply_frame(&mut session, &store, single_server_whisper_auth(true), 120);
    let after_auth = member_by_id(&snapshot(&store), "ts6:1:2").clone();
    assert_eq!(after_auth.talk_status, TalkStatus::Talking);
    assert_eq!(after_auth.talk_started_at_ms, None);
    assert_eq!(after_auth.last_talk_ended_at_ms, None);
}

#[test]
fn same_client_id_across_ready_connections_keeps_whisper_isolated() {
    let mut session = Ts6Session::new();
    let auth = json!({
        "type": "auth",
        "status": {"code": 0, "message": "ok"},
        "payload": {
            "currentConnectionId": 1,
            "connections": [
                {
                    "id": 1,
                    "clientId": 1,
                    "status": 4,
                    "properties": {"name": "ServerA"},
                    "channelInfos": {
                        "rootChannels": [{"id": "10", "parentId": "0", "properties": {"name": "RoomA"}}]
                    },
                    "clientInfos": [
                        {
                            "id": 1,
                            "channelId": "10",
                            "properties": {"nickname": "SelfA", "inputHardware": true, "inputDeactivated": false, "inputMuted": false}
                        },
                        {
                            "id": 2,
                            "channelId": "10",
                            "properties": {"nickname": "PeerA", "inputHardware": true, "inputDeactivated": false}
                        }
                    ]
                },
                {
                    "id": 2,
                    "clientId": 1,
                    "status": 4,
                    "properties": {"name": "ServerB"},
                    "channelInfos": {
                        "rootChannels": [{"id": "20", "parentId": "0", "properties": {"name": "RoomB"}}]
                    },
                    "clientInfos": [
                        {
                            "id": 1,
                            "channelId": "20",
                            "properties": {"nickname": "SelfB", "inputHardware": true, "inputDeactivated": false, "inputMuted": false}
                        },
                        {
                            "id": 2,
                            "channelId": "20",
                            "properties": {"nickname": "PeerB", "inputHardware": true, "inputDeactivated": false}
                        }
                    ]
                }
            ]
        }
    });
    let _ = session
        .handle_frame(1, &auth)
        .expect("合成双服 auth 应当可解析");
    assert_eq!(session.current_connection_id(), Some(1));

    let member = |session: &Ts6Session, connection_id: u64, member_id: &str| -> ChannelMember {
        session
            .connection_view(Some(connection_id), 0)
            .members
            .into_iter()
            .find(|member| member.id == member_id)
            .unwrap_or_else(|| panic!("缺少成员 {member_id}"))
    };

    // Background server B inbound whisper: confirmed true updates B only.
    let outputs = session
        .handle_frame(10, &talk_frame(2, 2, 1, json!(true)))
        .expect("耳语帧应当可解析");
    assert!(outputs.is_empty());
    assert_eq!(session.current_connection_id(), Some(1));
    assert_eq!(
        member(&session, 2, "ts6:2:2").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(
        member(&session, 1, "ts6:1:2").talk_status,
        TalkStatus::Silent
    );

    // Same clientId ordinary event on B keeps B's confirmed whisper and leaves A untouched.
    let outputs = session
        .handle_frame(80, &talk_frame(2, 2, 1, json!(false)))
        .expect("普通帧应当可解析");
    assert!(outputs.is_empty());
    assert_eq!(
        member(&session, 2, "ts6:2:2").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(
        member(&session, 1, "ts6:1:2").talk_status,
        TalkStatus::Silent
    );

    // Stop on B ends B only; A's same-numbered member remains silent.
    let outputs = session
        .handle_frame(100, &talk_frame(2, 2, 0, json!(false)))
        .expect("停止帧应当可解析");
    assert!(outputs.is_empty());
    assert_eq!(
        member(&session, 2, "ts6:2:2").talk_status,
        TalkStatus::Silent
    );
    assert_eq!(
        member(&session, 2, "ts6:2:2").last_talk_ended_at_ms,
        Some(100)
    );
    assert_eq!(
        member(&session, 1, "ts6:1:2").talk_status,
        TalkStatus::Silent
    );
    assert_eq!(member(&session, 1, "ts6:1:2").last_talk_ended_at_ms, None);

    // Background outbound whisper on B is confirmed true and preserves itself across ordinary start.
    let outputs = session
        .handle_frame(110, &talk_frame(2, 1, 1, json!(true)))
        .expect("后台自身耳语帧应当可解析");
    assert!(matches!(outputs.as_slice(), [SessionOutput::Reset(_)]));
    assert_eq!(session.current_connection_id(), Some(2));
    assert_eq!(
        member(&session, 2, "ts6:2:1").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(
        member(&session, 1, "ts6:1:1").talk_status,
        TalkStatus::Silent
    );
    assert_eq!(session.mic_evidence(2), MicEvidence::High);
    assert_ne!(session.mic_evidence(1), MicEvidence::High);

    let outputs = session
        .handle_frame(170, &talk_frame(2, 1, 1, json!(false)))
        .expect("后台自身普通帧应当可解析");
    assert!(outputs.is_empty());
    assert_eq!(
        member(&session, 2, "ts6:2:1").talk_status,
        TalkStatus::Whispering
    );
    assert_eq!(session.mic_evidence(2), MicEvidence::High);

    // Missing isWhisper on A is ordinary talking for A's member, never whisper.
    let _ = session
        .handle_frame(180, &talk_frame(1, 2, 1, Value::Null))
        .expect("缺失 isWhisper 帧应当可解析");
    assert_eq!(
        member(&session, 1, "ts6:1:2").talk_status,
        TalkStatus::Talking
    );
    assert_eq!(
        member(&session, 2, "ts6:2:2").talk_status,
        TalkStatus::Silent
    );

    let _ = session
        .handle_frame(200, &talk_frame(2, 1, 0, json!(false)))
        .expect("后台自身停止帧应当可解析");
    assert_eq!(
        member(&session, 2, "ts6:2:1").talk_status,
        TalkStatus::Silent
    );
    assert_ne!(session.mic_evidence(2), MicEvidence::High);
}

#[test]
fn server_avatar_updates_distinguish_missing_clear_and_new_checksum() {
    let raw = "A1".repeat(16);
    let check = crate::avatar::Checksum::parse(&raw).unwrap();
    for (properties, expected) in [
        (json!({}), None),
        (json!({"flagAvatar":""}), Some(None)),
        (json!({"flagAvatar":raw}), Some(Some(check))),
    ] {
        let ProtocolEvent::ClientPropertiesUpdated(event) = parsed_event(
            json!({"type":"clientPropertiesUpdated","payload":{"connectionId":3,"clientId":1,"properties":properties}}),
        ) else {
            panic!()
        };
        assert_eq!(event.properties.avatar, expected);
    }
    for (flag, expected) in [(raw, Some(check)), (String::new(), None)] {
        let ProtocolEvent::ClientSelfPropertyUpdated(event) = parsed_event(
            json!({"type":"clientSelfPropertyUpdated","payload":{"connectionId":3,"flag":"flagAvatar","properties":{"flagAvatar":flag}}}),
        ) else {
            panic!()
        };
        assert_eq!(event.flag, SelfPropertyFlag::Avatar(expected));
    }
}

#[test]
fn avatar_survives_unrelated_events_and_is_cleared_by_self_update() {
    let (mut session, store, _) = replay_fixture("smoke/already-joined.json");
    let raw = "ab".repeat(16);
    let update = |properties: Value| json!({"type":"clientPropertiesUpdated","payload":{"connectionId":1,"clientId":2,"properties":properties}});
    apply_frame(&mut session, &store, update(json!({"flagAvatar":raw})), 100);
    let version = snapshot(&store).members[0].avatar_hash.clone().unwrap();
    assert!(version.starts_with("av-"));
    assert!(!serde_json::to_string(&snapshot(&store))
        .unwrap()
        .contains(&raw));
    apply_frame(&mut session, &store, update(json!({"away":true})), 101);
    assert_eq!(
        snapshot(&store).members[0].avatar_hash.as_ref(),
        Some(&version)
    );
    apply_frame(
        &mut session,
        &store,
        json!({"type":"clientSelfPropertyUpdated","payload":{"connectionId":1,"flag":"flagAvatar","properties":{"flagAvatar":""}}}),
        102,
    );
    assert!(snapshot(&store).members[0].avatar_hash.is_none());
}
