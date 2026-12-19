use std::{
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

use super::*;
use crate::domain::{PatchField, TalkStatus, Ts3Status, Ts6AuthState, Ts6Status};

pub(super) fn member() -> ChannelMember {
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
            VoiceEvent::Snapshot {
                snapshot,
                has_valid_data,
            } => json!({"snapshot": snapshot, "hasValidData": has_valid_data}),
            VoiceEvent::Delta {
                delta,
                has_valid_data,
            } => json!({"delta": delta, "hasValidData": has_valid_data}),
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

#[test]
fn set_source_mode_updates_only_mode_without_overwriting_mock_or_active_source() {
    let (store, events) = record();
    let initial = SourceStatus {
        mode: DataSourceMode::Auto,
        active_source: DataSourceKind::Mock,
        active_sources: vec![DataSourceKind::Mock],
        ts6: Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            syncing: false,
            last_error: Some("prev".into()),
        },
        ts3: Ts3Status {
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: false,
            ready: false,
            ready_connection_count: 0,
            port: Some(23579),
            syncing: false,
            plugin_version: Some("1.0.0".into()),
            bridge_protocol_version: None,
            last_error: None,
        },
        mock_enabled: true,
    };
    store.update_source_status(initial.clone()).unwrap();
    events.lock().unwrap().clear();

    // Unchanged mode must not emit a duplicate status event.
    assert_eq!(
        store.set_source_mode(DataSourceMode::Auto).unwrap(),
        initial
    );
    assert!(events.lock().unwrap().is_empty());

    // Switching mode preserves active_source, mock_enabled, ts6, and ts3.
    let ts6_mode = store.set_source_mode(DataSourceMode::Ts6).unwrap();
    let mut expected = initial.clone();
    expected.mode = DataSourceMode::Ts6;
    assert_eq!(ts6_mode, expected);
    assert_eq!(store.source_status().unwrap(), expected);
    assert_eq!(*events.lock().unwrap(), vec![json!({"status": expected})]);

    // Switching again to Ts3 also preserves all other fields.
    let ts3_mode = store.set_source_mode(DataSourceMode::Ts3).unwrap();
    expected.mode = DataSourceMode::Ts3;
    assert_eq!(ts3_mode, expected);
    assert_eq!(store.source_status().unwrap(), expected);
    assert_eq!(events.lock().unwrap().len(), 2);
}

fn named_member(id: &str, nickname: &str) -> ChannelMember {
    let mut item = member();
    item.id = id.into();
    item.nickname = nickname.into();
    item
}

#[test]
fn inline_publish_callback_tracks_valid_data_without_deadlocking_on_membership_changes() {
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        // Mirrors lib.rs: synchronous inline callback invoked directly on the caller thread
        // under VoiceStateStore's mutex, updating an OverlayManager-like validity tracker
        // purely from VoiceEvent's has_valid_data without ever re-entering VoiceStateStore.
        let overlay_valid = Arc::new(Mutex::new((false, Vec::<bool>::new())));
        let raw_flags = Arc::new(Mutex::new(Vec::<(&'static str, bool)>::new()));
        let overlay_sink = Arc::clone(&overlay_valid);
        let raw_sink = Arc::clone(&raw_flags);

        let store = VoiceStateStore::new(move |event| match event {
            VoiceEvent::Snapshot { has_valid_data, .. } => {
                raw_sink.lock().unwrap().push(("snapshot", has_valid_data));
                let mut state = overlay_sink.lock().unwrap();
                if state.0 != has_valid_data {
                    state.0 = has_valid_data;
                    state.1.push(has_valid_data);
                }
            }
            VoiceEvent::Delta { has_valid_data, .. } => {
                raw_sink.lock().unwrap().push(("delta", has_valid_data));
                let mut state = overlay_sink.lock().unwrap();
                if state.0 != has_valid_data {
                    state.0 = has_valid_data;
                    state.1.push(has_valid_data);
                }
            }
            VoiceEvent::Activity(_) | VoiceEvent::SourceStatus(_) => {}
        });

        let alice = named_member("mock:1:1", "Alice");
        let bob = named_member("mock:1:2", "Bob");

        // Syncing session stays invalid even when members arrive before Ready.
        let syncing_snapshot = syncing(&store);
        let session = syncing_snapshot.session_id;
        store
            .apply_delta(session, upsert(alice.clone()), 2)
            .unwrap();

        // Transition to Ready with Alice -> has_valid_data becomes true.
        store
            .replace_snapshot(VoiceSnapshot {
                sync_state: SyncState::Ready,
                members: vec![alice.clone()],
                updated_at_ms: 3,
                ..syncing_snapshot
            })
            .unwrap();

        // Join Bob -> still true; leave Alice -> still true; leave last member Bob -> false.
        store.apply_delta(session, upsert(bob.clone()), 4).unwrap();
        store
            .apply_delta(
                session,
                MemberChange::Remove {
                    member_id: alice.id.clone(),
                    reason: "left".into(),
                },
                5,
            )
            .unwrap();
        store
            .apply_delta(
                session,
                MemberChange::Remove {
                    member_id: bob.id.clone(),
                    reason: "left".into(),
                },
                6,
            )
            .unwrap();

        // Rapid consecutive join/leave transitions on Ready session.
        store
            .apply_delta(session, upsert(alice.clone()), 7)
            .unwrap();
        store
            .apply_delta(
                session,
                MemberChange::Remove {
                    member_id: alice.id.clone(),
                    reason: "left".into(),
                },
                8,
            )
            .unwrap();
        store.apply_delta(session, upsert(bob.clone()), 9).unwrap();
        store
            .apply_delta(session, upsert(alice.clone()), 10)
            .unwrap();
        store
            .apply_delta(
                session,
                MemberChange::Remove {
                    member_id: bob.id.clone(),
                    reason: "left".into(),
                },
                11,
            )
            .unwrap();
        store
            .apply_delta(
                session,
                MemberChange::Remove {
                    member_id: alice.id.clone(),
                    reason: "left".into(),
                },
                12,
            )
            .unwrap();
        store.apply_delta(session, upsert(bob.clone()), 13).unwrap();
        store.reset_session(SessionReset::Invalidated, 14).unwrap();

        let transitions = overlay_valid.lock().unwrap().1.clone();
        let raw = raw_flags.lock().unwrap().clone();
        let _ = done_tx.send((transitions, raw));
    });

    let (transitions, raw) = done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("同步内联发布回调发生死锁或超时");
    assert_eq!(
        transitions,
        vec![true, false, true, false, true, false, true, false]
    );
    assert_eq!(
        raw,
        vec![
            ("snapshot", false),
            ("delta", false),
            ("snapshot", true),
            ("delta", true),
            ("delta", true),
            ("delta", false),
            ("delta", true),
            ("delta", false),
            ("delta", true),
            ("delta", true),
            ("delta", true),
            ("delta", false),
            ("delta", true),
            ("snapshot", false),
        ]
    );
}
