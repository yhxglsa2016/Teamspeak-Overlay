use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::domain::{PatchField, TalkStatus};

fn member() -> ChannelMember {
    serde_json::from_value(json!({
        "id": "mock:1:42", "nickname": "Alice", "isSelf": false, "talkStatus": "silent",
        "inputMuted": true, "outputMuted": true, "inputHardwareDisabled": false,
        "away": false, "isRecording": false, "prioritySpeaker": false,
        "talkStartedAtMs": 5, "lastTalkEndedAtMs": null, "avatarHash": "hash", "avatarUrl": null
    }))
    .unwrap()
}

fn upsert(member: ChannelMember) -> MemberChange {
    MemberChange::Upsert {
        member,
        reason: "entered".into(),
    }
}

fn remove() -> MemberChange {
    MemberChange::Remove {
        member_id: member().id,
        reason: "left".into(),
    }
}

fn record() -> (VoiceStateStore, Arc<Mutex<Vec<Value>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&events);
    let store = VoiceStateStore::new(move |event| {
        let value = match event {
            VoiceEvent::Snapshot(value) => json!({"snapshot": value}),
            VoiceEvent::Delta(value) => json!({"delta": value}),
            VoiceEvent::Activity(value) => json!({"activity": value}),
            VoiceEvent::SourceStatus(value) => json!({"status": value}),
        };
        recorder.lock().unwrap().push(value);
    });
    (store, events)
}

fn syncing(store: &VoiceStateStore) -> VoiceSnapshot {
    store
        .reset_session(SessionReset::Syncing(DataSourceKind::Mock), 1)
        .unwrap()
}

#[test]
fn resets_isolate_sessions_and_syncing_is_silent() {
    let (store, events) = record();
    let snapshot = syncing(&store);
    let session = snapshot.session_id;
    assert_eq!(
        store
            .apply_delta(session, upsert(member()), 2)
            .unwrap()
            .unwrap()
            .sequence,
        1
    );
    assert_eq!(
        store
            .apply_delta(session, remove(), 3)
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
    let ready = store
        .replace_snapshot(VoiceSnapshot {
            sync_state: SyncState::Ready,
            members: vec![member()],
            updated_at_ms: 4,
            ..snapshot.clone()
        })
        .unwrap()
        .unwrap();
    assert_eq!(ready.revision, snapshot.revision + 1);
    let left = store.apply_delta(session, remove(), 5).unwrap().unwrap();
    assert_eq!(left.sequence, 1);
    assert_eq!(left.kind, VoiceDeltaKind::MemberLeft);
    store.apply_delta(session, upsert(member()), 6).unwrap();
    assert!(store
        .apply_delta(session, upsert(member()), 7)
        .unwrap()
        .is_none());
    let reset = store.reset_session(SessionReset::Invalidated, 8).unwrap();
    assert_eq!(reset.session_id, DecimalId(session.0 + 1));
    assert_eq!(reset.revision, ready.revision + 1);
    assert!(reset.members.is_empty());
    assert!(store
        .apply_delta(session, upsert(member()), 9)
        .unwrap()
        .is_none());
    assert!(store.replace_snapshot(ready).unwrap().is_none());
    assert!(store
        .apply_delta(reset.session_id, upsert(member()), 10)
        .unwrap()
        .is_none());

    let events = events.lock().unwrap();
    let activities: Vec<_> = events
        .iter()
        .filter_map(|event| event.get("activity"))
        .collect();
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0]["kind"], "leave");
    assert_eq!(activities[1]["kind"], "join");
    assert_eq!(activities[1]["reason"], "entered");
    assert_eq!(
        events.last().unwrap()["snapshot"]["syncState"],
        "invalidated"
    );
}

#[test]
fn patches_emit_only_changed_fields_and_preserve_missing_fields() {
    let store = VoiceStateStore::default();
    let session = syncing(&store).session_id;
    assert!(store.apply_delta(session, remove(), 1).unwrap().is_none());
    store.apply_delta(session, upsert(member()), 2).unwrap();
    let change = MemberChange::Update {
        member_id: member().id,
        patch: VoiceMemberPatch {
            input_muted: Some(false),
            talk_status: Some(TalkStatus::Talking),
            away: Some(false),
            talk_started_at_ms: PatchField::Null,
            avatar_hash: PatchField::Null,
            ..VoiceMemberPatch::default()
        },
    };
    let delta = store.apply_delta(session, change, 3).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(delta).unwrap(),
        json!({
            "sessionId": "1", "revision": 1, "sequence": 2, "kind": "talk_changed",
            "memberId": "mock:1:42", "timestampMs": 3,
            "patch": {"inputMuted": false, "talkStatus": "talking", "talkStartedAtMs": null, "avatarHash": null}
        })
    );
    let snapshot = store.snapshot().unwrap();
    assert!(snapshot.members[0].output_muted);
    assert!(!snapshot.members[0].input_muted);
    assert_eq!(snapshot.members[0].talk_started_at_ms, None);
}

#[test]
fn source_status_is_independently_readable_and_publishes_only_changes() {
    let (store, events) = record();
    let status = SourceStatus {
        mock_enabled: true,
        ..SourceStatus::default()
    };
    assert_eq!(store.update_source_status(status.clone()).unwrap(), status);
    store.update_source_status(status.clone()).unwrap();
    assert_eq!(store.source_status().unwrap(), status);
    assert_eq!(*events.lock().unwrap(), vec![json!({"status": status})]);
}
