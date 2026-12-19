use std::{
    sync::{mpsc, Arc, Barrier, Mutex},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

use super::*;
use crate::domain::{DataSourceKind, MultiServerLayout, Ts6AuthState};
use crate::voice::{tests::member, VoiceEvent};

fn ready(channel: u64) -> ConnectionSnapshotInput {
    ConnectionSnapshotInput {
        in_server: true,
        channel_id: Some(DecimalU64(channel)),
        server_name: Some("测试服务器".into()),
        sync_state: SyncState::Ready,
        members: vec![member()],
        ..ConnectionSnapshotInput::default()
    }
}

fn open(store: &VoiceStateStore, source: ConnectionSource) -> VoiceCollectionGroup {
    store.open_connection(source, ready(1)).unwrap()
}

fn multi(keys: &[ConnectionKey]) -> CollectionProjection {
    CollectionProjection {
        keys: keys.to_vec(),
        layout: VoiceCollectionLayout {
            height_priority_keys: keys.to_vec(),
            multi_server: MultiServerLayout {
                enabled: true,
                ..MultiServerLayout::default()
            },
            ..VoiceCollectionLayout::default()
        },
        ..CollectionProjection::default()
    }
}

fn evidence(
    store: &VoiceStateStore,
    key: &ConnectionKey,
    previous: VoiceGroupCursor,
    evidence: MicEvidence,
) -> Option<ConnectionDeltaCommit> {
    store
        .apply_connection_delta(
            key,
            previous,
            ConnectionChange::MicEvidence(evidence),
            100,
            ActivityDelivery::Immediate,
        )
        .unwrap()
}

fn leave(
    store: &VoiceStateStore,
    key: &ConnectionKey,
    previous: VoiceGroupCursor,
    delivery: ActivityDelivery,
) -> ConnectionDeltaCommit {
    store
        .apply_connection_delta(
            key,
            previous,
            ConnectionChange::Member(MemberChange::Remove {
                member_id: member().id,
                reason: "left".into(),
            }),
            110,
            delivery,
        )
        .unwrap()
        .unwrap()
}

fn recovery(store: &VoiceStateStore, group: &VoiceCollectionGroup) -> VoiceGroupRecoveryRequest {
    let state = store.lock().unwrap();
    VoiceGroupRecoveryRequest {
        token: DecimalU64(17),
        view_epoch: state.connections.version.view_epoch,
        collection_revision: state.connections.version.collection_revision,
        key: group.key.clone(),
        admission: state.connections.admissions[&group.key],
        known_cursor: group.cursor(),
    }
}

fn recorded() -> (VoiceStateStore, Arc<Mutex<Vec<Value>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let collection = Arc::clone(&events);
    let status = Arc::clone(&events);
    let store = VoiceStateStore::with_collection_publisher(
        move |event| {
            if let VoiceEvent::SourceStatus(payload) = event {
                status.lock().unwrap().push(json!({ "status": payload }));
            }
        },
        move |event| {
            let payload = match event {
                CollectionVoiceEvent::Collection {
                    event,
                    has_valid_data,
                } => json!({ "structure": event, "valid": has_valid_data }),
                CollectionVoiceEvent::Snapshot {
                    event,
                    has_valid_data,
                } => json!({ "snapshot": event, "valid": has_valid_data }),
                CollectionVoiceEvent::Delta {
                    event,
                    has_valid_data,
                } => json!({ "delta": event, "valid": has_valid_data }),
                CollectionVoiceEvent::Activity(event) => json!({ "activity": event }),
                CollectionVoiceEvent::ConnectionsChanged => json!({ "connections": true }),
            };
            collection.lock().unwrap().push(payload);
        },
    );
    (store, events)
}

#[test]
fn connection_versions_and_members_are_isolated_through_resync_channel_change_and_removal() {
    let (store, events) = recorded();
    assert_eq!(
        store.collection_snapshot().unwrap().view_epoch,
        DecimalU64(1)
    );
    let a = open(&store, ConnectionSource::Ts6);
    let b = open(&store, ConnectionSource::Ts3);
    assert_eq!(a.snapshot.members[0].id, b.snapshot.members[0].id);
    assert_eq!(b.snapshot.session_id.0, a.snapshot.session_id.0 + 1);
    assert_eq!(a.snapshot.revision, DecimalU64(1));
    assert_eq!(a.sequence, DecimalU64(0));
    let mut projection = multi(&[a.key.clone(), b.key.clone()]);
    assert!(store.set_collection_projection(projection.clone()).unwrap());
    let initial = store.collection_snapshot().unwrap();
    assert_eq!(
        (initial.view_epoch.0, initial.collection_revision.0),
        (2, 0)
    );

    let mut b_member = member();
    b_member.id = "mock:1:88".into();
    let b_cursor = store
        .apply_connection_delta(
            &b.key,
            b.cursor(),
            ConnectionChange::Member(MemberChange::Upsert {
                member: b_member,
                reason: "entered".into(),
            }),
            101,
            ActivityDelivery::Immediate,
        )
        .unwrap()
        .unwrap()
        .cursor;
    assert_eq!(b_cursor.sequence, DecimalU64(1));
    let b_baseline = store.connection_baseline(&b.key).unwrap().unwrap();
    assert_eq!(b_baseline.snapshot.members.len(), 2);
    let a_step = leave(&store, &a.key, a.cursor(), ActivityDelivery::Immediate).cursor;
    assert_eq!(a_step.sequence, DecimalU64(1));
    assert!(evidence(&store, &a.key, a.cursor(), MicEvidence::High).is_none());
    assert_eq!(
        store.collection_snapshot().unwrap().version(),
        initial.version()
    );

    let a_resync = store
        .replace_connection_snapshot(&a.key, a_step, ready(1))
        .unwrap()
        .unwrap();
    assert_eq!(a_resync.session_id, a.snapshot.session_id);
    assert_eq!((a_resync.revision.0, a_resync.sequence.0), (2, 0));
    let changed_channel = store
        .replace_connection_snapshot(&a.key, a_resync, ready(2))
        .unwrap()
        .unwrap();
    assert!(changed_channel.session_id > b_cursor.session_id);
    assert_eq!(
        (changed_channel.revision.0, changed_channel.sequence.0),
        (1, 0)
    );
    assert!(store
        .replace_connection_snapshot(&a.key, a_resync, ready(1))
        .unwrap()
        .is_none());
    assert_eq!(
        store.collection_snapshot().unwrap().version(),
        initial.version()
    );

    projection.layout.max_visible_users = 9;
    assert!(store.set_collection_projection(projection.clone()).unwrap());
    assert!(!store.set_collection_projection(projection).unwrap());
    assert_eq!(
        store.collection_snapshot().unwrap().collection_revision,
        DecimalU64(1)
    );
    assert!(store
        .retain_reconnecting_placeholder(&a.key, changed_channel, 1_000)
        .unwrap());
    assert!(store.remove_connection(&a.key).unwrap());
    assert!(!store.remove_connection(&a.key).unwrap());
    assert!(evidence(&store, &a.key, changed_channel, MicEvidence::High).is_none());
    assert_eq!(
        store.collection_snapshot().unwrap().collection_revision,
        DecimalU64(3)
    );
    assert_eq!(store.connection_baseline(&b.key).unwrap(), Some(b_baseline));
    assert_eq!(
        store.lock().unwrap().connections.entries[&b.key].activity_watermark,
        DecimalU64(1)
    );

    let events = events.lock().unwrap();
    let snapshot = events
        .iter()
        .find_map(|event| event.get("snapshot"))
        .unwrap();
    assert_eq!(snapshot["group"]["sequence"], "0");
    assert_eq!(snapshot["group"]["snapshot"]["revision"], "2");
    let activity = events
        .iter()
        .find_map(|event| event.get("activity"))
        .unwrap();
    assert_eq!(activity["key"], json!(b.key));
    assert_eq!(activity["sequence"], "1");
    assert_eq!(activity["viewEpoch"], "2");
}

#[test]
fn recovery_echoes_only_current_admission_and_never_overwrites_a_newer_group() {
    let store = VoiceStateStore::default();
    let group = open(&store, ConnectionSource::Ts6);
    let other = open(&store, ConnectionSource::Ts3);
    let view = multi(&[group.key.clone(), other.key.clone()]);
    store.set_collection_projection(view.clone()).unwrap();
    let request = recovery(&store, &group);
    let old_reply = store.recover_voice_group(&request).unwrap();
    assert!(request.accepts(&old_reply));
    let later = evidence(&store, &group.key, group.cursor(), MicEvidence::High)
        .unwrap()
        .cursor;
    assert!(old_reply.is_regression_against(&later));
    assert_eq!(
        store.recover_voice_group(&request).unwrap().cursor(),
        Some(later)
    );
    let mut future = request.clone();
    future.known_cursor.sequence = DecimalU64(10);
    assert_eq!(
        store.recover_voice_group(&future),
        Err(StoreError::StaleRecovery)
    );
    assert_eq!(
        store.connection_baseline(&other.key).unwrap(),
        Some(other.clone())
    );

    store
        .set_collection_projection(multi(std::slice::from_ref(&other.key)))
        .unwrap();
    let absent = store.recover_voice_group(&request).unwrap();
    assert!(request.accepts(&absent));
    assert!(absent.group.is_none());
    assert!(store.group_snapshot(&group.key).unwrap().group.is_none());
    store.set_collection_projection(view.clone()).unwrap();
    assert_eq!(
        store.recover_voice_group(&request),
        Err(StoreError::StaleRecovery)
    );
    let readmitted = store.collection_snapshot().unwrap().groups.remove(0);
    assert_eq!(readmitted.cursor(), later);
    let new_request = recovery(&store, &readmitted);
    assert!(!new_request.accepts(&old_reply));
    let mut next_view = view;
    next_view.mode = DataSourceMode::Ts6;
    next_view.keys = vec![group.key.clone()];
    next_view
        .layout
        .height_priority_keys
        .clone_from(&next_view.keys);
    store.set_collection_projection(next_view).unwrap();
    assert_eq!(
        store.recover_voice_group(&new_request),
        Err(StoreError::StaleRecovery)
    );
}

#[test]
fn eviction_covers_old_removals_with_a_recovery_floor() {
    let store = VoiceStateStore::default();
    let survivor = open(&store, ConnectionSource::Ts3);
    store
        .set_collection_projection(multi(std::slice::from_ref(&survivor.key)))
        .unwrap();
    let mut removed_requests = Vec::new();
    for _ in 0..=MAX_REMOVAL_BARRIERS {
        let group = open(&store, ConnectionSource::Ts6);
        store
            .set_collection_projection(multi(&[survivor.key.clone(), group.key.clone()]))
            .unwrap();
        removed_requests.push(recovery(&store, &group));
        assert!(store.remove_connection(&group.key).unwrap());
        assert!(store.group_snapshot(&group.key).unwrap().group.is_none());
    }
    let state = store.lock().unwrap();
    let book = &state.connections;
    assert_eq!(book.removals.len(), MAX_REMOVAL_BARRIERS);
    assert_eq!(book.recovery_floor, DecimalU64(2));
    assert!(book
        .removals
        .iter()
        .all(|barrier| barrier.key != removed_requests[0].key));
    drop(state);

    assert_eq!(
        store.recover_voice_group(&removed_requests[0]),
        Err(StoreError::StaleRecovery)
    );
    assert!(store
        .recover_voice_group(&removed_requests[1])
        .unwrap()
        .group
        .is_none());
    assert_eq!(
        store.collection_snapshot().unwrap().groups,
        vec![survivor.clone()]
    );
    let fresh = recovery(&store, &survivor);
    assert_eq!(
        store.recover_voice_group(&fresh).unwrap().group,
        Some(survivor)
    );
}

#[test]
fn deferred_activity_is_bound_to_view_admission_session_revision_and_baseline() {
    let (store, events) = recorded();
    let group = open(&store, ConnectionSource::Ts6);
    let view = multi(std::slice::from_ref(&group.key));
    store.set_collection_projection(view.clone()).unwrap();
    let first = leave(
        &store,
        &group.key,
        group.cursor(),
        ActivityDelivery::Deferred,
    );
    let activity = first.activity.unwrap();
    assert!(store.publish_connection_activity(activity.clone()).unwrap());
    assert!(!store.publish_connection_activity(activity).unwrap());

    let rebuilt = store
        .replace_connection_snapshot(&group.key, first.cursor, ready(1))
        .unwrap()
        .unwrap();
    let second = leave(&store, &group.key, rebuilt, ActivityDelivery::Deferred);
    let late = second.activity.unwrap();
    store.set_collection_projection(multi(&[])).unwrap();
    store.set_collection_projection(view.clone()).unwrap();
    // Simulate a late producer frame stamped in the current collection. Even
    // with a current route, the admission's sequence is a silent baseline.
    let mut at_baseline = late.clone();
    at_baseline.version = store.collection_snapshot().unwrap().version();
    assert!(!store.publish_connection_activity(at_baseline).unwrap());
    assert!(!store.publish_connection_activity(late).unwrap());

    let rebuilt = store
        .replace_connection_snapshot(&group.key, second.cursor, ready(1))
        .unwrap()
        .unwrap();
    let third = leave(&store, &group.key, rebuilt, ActivityDelivery::Deferred);
    let again = store
        .replace_connection_snapshot(&group.key, third.cursor, ready(1))
        .unwrap()
        .unwrap();
    assert_eq!(again.sequence, DecimalU64(0));
    assert!(!store
        .publish_connection_activity(third.activity.unwrap())
        .unwrap());
    let fourth = leave(&store, &group.key, again, ActivityDelivery::Deferred);
    assert!(store
        .publish_connection_activity(fourth.activity.unwrap())
        .unwrap());

    let rebuilt = store
        .replace_connection_snapshot(&group.key, fourth.cursor, ready(1))
        .unwrap()
        .unwrap();
    let fifth = leave(&store, &group.key, rebuilt, ActivityDelivery::Deferred);
    let mut quiet = view.clone();
    quiet.layout.activity_feed_enabled = false;
    store.set_collection_projection(quiet).unwrap();
    store.set_collection_projection(view).unwrap();
    assert!(!store
        .publish_connection_activity(fifth.activity.unwrap())
        .unwrap());
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.get("activity").is_some())
            .count(),
        2
    );
    assert!(events
        .windows(2)
        .any(|pair| pair[0]["delta"]["sequence"] == "1" && pair[1]["activity"]["sequence"] == "1"));
}

#[test]
fn inline_publisher_uses_committed_collection_validity_and_placeholder_expiration() {
    let (store, events) = recorded();
    let (finished, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        let a = open(&store, ConnectionSource::Ts6);
        let b = open(&store, ConnectionSource::Ts3);
        store
            .set_collection_projection(multi(&[a.key.clone(), b.key.clone()]))
            .unwrap();
        let a_invalid = ConnectionSnapshotInput {
            sync_state: SyncState::Invalidated,
            ..ConnectionSnapshotInput::default()
        };
        store
            .replace_connection_snapshot(&a.key, a.cursor(), a_invalid)
            .unwrap()
            .unwrap();
        evidence(&store, &b.key, b.cursor(), MicEvidence::High).unwrap();
        let b = store.connection_baseline(&b.key).unwrap().unwrap();
        store
            .retain_reconnecting_placeholder(&b.key, b.cursor(), 1_000)
            .unwrap();
        assert_eq!(store.next_placeholder_deadline_ms().unwrap(), Some(3_000));
        assert!(!store.expire_connection_placeholders(2_999).unwrap());
        assert!(store.source_status().unwrap().active_sources.is_empty());
        assert!(store.expire_connection_placeholders(3_000).unwrap());
        assert_eq!(store.next_placeholder_deadline_ms().unwrap(), None);
        finished.send(()).unwrap();
    });
    result.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    let events = events.lock().unwrap();
    let validity: Vec<_> = events
        .iter()
        .filter_map(|event| event["valid"].as_bool())
        .collect();
    assert_eq!(validity, [true, true, true, true, false]);
    let delta = events.iter().find_map(|event| event.get("delta")).unwrap();
    assert_eq!(delta["kind"], "group_updated");
    assert_eq!(delta["micEvidence"], "high");
    assert!(delta.get("memberId").is_none());
    let placeholder = events
        .iter()
        .find_map(|event| event["structure"]["updatedGroups"].get(0))
        .unwrap();
    assert_eq!(placeholder["sequence"], "0");
    assert_eq!(placeholder["snapshot"]["syncState"], "invalidated");
    assert_eq!(placeholder["snapshot"]["members"], json!([]));
    assert_eq!(placeholder["micEvidence"], "none");
    assert_eq!(placeholder["reconnecting"], true);
}

#[test]
fn source_status_aggregates_background_connections_and_deduplicates_publication() {
    let (store, events) = recorded();
    let ts3 = open(&store, ConnectionSource::Ts3);
    let ts6 = open(&store, ConnectionSource::Ts6);
    let background = store
        .open_connection(
            ConnectionSource::Ts6,
            ConnectionSnapshotInput {
                sync_state: SyncState::Syncing,
                ..ready(1)
            },
        )
        .unwrap();
    let background_status = store.source_status().unwrap();
    assert!(background_status.active_sources.is_empty());
    assert!(background_status.ts6.ready && background_status.ts6.syncing);
    let view = multi(&[ts3.key.clone(), ts6.key.clone()]);
    store.set_collection_projection(view.clone()).unwrap();
    let status = store.source_status().unwrap();
    assert_eq!(
        status.active_sources,
        [DataSourceKind::Ts6, DataSourceKind::Ts3]
    );
    assert_eq!(status.active_source, DataSourceKind::Ts6);
    assert!(status.ts6.ready && status.ts6.syncing && status.ts6.in_server);
    assert_eq!(status.ts6.ready_connection_count, 1);
    assert_eq!(status.ts3.ready_connection_count, 1);
    let mut metadata = status.clone();
    metadata.ts6.auth_state = Ts6AuthState::Ready;
    let status = store.update_source_status(metadata).unwrap();
    assert_eq!(status.ts6.auth_state, Ts6AuthState::Ready);
    store.update_source_status(status.clone()).unwrap();
    evidence(&store, &ts6.key, ts6.cursor(), MicEvidence::Medium).unwrap();
    assert!(store.set_connection_hidden(&background.key, true).unwrap());
    let mock = open(&store, ConnectionSource::Mock);
    let mut mock_view = multi(std::slice::from_ref(&mock.key));
    mock_view.mock_enabled = true;
    store.set_collection_projection(mock_view).unwrap();
    let mock_status = store.source_status().unwrap();
    assert_eq!(mock_status.active_sources, [DataSourceKind::Mock]);
    assert!(mock_status.mock_enabled && mock_status.ts6.ready && mock_status.ts6.syncing);
    let connections = store.voice_connections().unwrap().connections;
    assert_eq!(
        connections
            .iter()
            .map(|entry| entry.key.connection_id.0)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert!(connections[2].hidden && !connections[2].selected);
    assert!(connections[3].selected);
    store.set_collection_projection(view).unwrap();
    assert_eq!(store.source_status().unwrap(), status);
    assert!(store.remove_connection(&background.key).unwrap());
    assert!(!store.set_connection_hidden(&background.key, false).unwrap());
    assert!(!store.source_status().unwrap().ts6.syncing);
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.get("status").is_some())
            .count(),
        8
    );
}

#[test]
fn same_cursor_racing_writes_commit_only_once() {
    let store = Arc::new(VoiceStateStore::default());
    let group = open(&store, ConnectionSource::Ts6);
    let barrier = Arc::new(Barrier::new(2));
    let write = |mic| {
        let barrier = Arc::clone(&barrier);
        let store = Arc::clone(&store);
        let key = group.key.clone();
        let cursor = group.cursor();
        thread::spawn(move || {
            barrier.wait();
            evidence(&store, &key, cursor, mic).is_some()
        })
    };
    let one = write(MicEvidence::High);
    let two = write(MicEvidence::Medium);
    assert_ne!(one.join().unwrap(), two.join().unwrap());
    assert_eq!(
        store
            .connection_baseline(&group.key)
            .unwrap()
            .unwrap()
            .sequence,
        DecimalU64(1)
    );
}
