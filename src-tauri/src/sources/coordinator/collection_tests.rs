use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::domain::{
    ChannelMember, ConnectionKey, DecimalU64, MicEvidence, MultiServerLayout, SyncState,
    VoiceCollectionEvent, VoiceCollectionGroup, VoiceCollectionSnapshot, VoiceGroupCursor,
    VoiceMemberPatch,
};
use crate::voice::{
    ActivityDelivery, CollectionVoiceEvent, ConnectionChange, ConnectionSnapshotInput, MemberChange,
};

use super::*;

fn member(id: &str, is_self: bool) -> ChannelMember {
    ChannelMember {
        id: id.into(),
        nickname: id.into(),
        is_self,
        talk_status: TalkStatus::Silent,
        input_muted: false,
        output_muted: false,
        input_hardware_disabled: false,
        away: false,
        is_recording: false,
        priority_speaker: false,
        talk_started_at_ms: None,
        last_talk_ended_at_ms: None,
        avatar_hash: None,
        avatar_url: None,
    }
}

#[derive(Default)]
struct Published {
    structures: Vec<(VoiceCollectionEvent, bool)>,
    activities: usize,
}

struct Harness {
    now: Arc<AtomicU64>,
    coordinator: Arc<SourceCoordinator>,
    store: Arc<VoiceStateStore>,
    published: Arc<Mutex<Published>>,
}

impl Harness {
    fn new(multi: bool) -> Self {
        let now = Arc::new(AtomicU64::new(1_000));
        let published = Arc::new(Mutex::new(Published::default()));
        let sink = Arc::clone(&published);
        let store = Arc::new(VoiceStateStore::with_collection_publisher(
            |_| {},
            move |event| {
                let mut output = sink.lock().unwrap();
                match event {
                    CollectionVoiceEvent::Collection {
                        event,
                        has_valid_data,
                    } => output.structures.push((event.clone(), has_valid_data)),
                    CollectionVoiceEvent::Activity(_) => output.activities += 1,
                    _ => {}
                }
            },
        ));
        let clock = Arc::clone(&now);
        let coordinator = Arc::new(
            SourceCoordinator::new(Arc::clone(&store))
                .with_clock(Arc::new(move || clock.load(Ordering::Relaxed))),
        );
        coordinator.initialize().unwrap();
        let harness = Self {
            now,
            coordinator,
            store,
            published,
        };
        harness.configure(DataSourceMode::Auto, multi, 3, 5, 12);
        harness
    }

    fn time(&self, now: u64) {
        self.now.store(now, Ordering::Relaxed);
    }

    fn configure(
        &self,
        mode: DataSourceMode,
        enabled: bool,
        max_visible_servers: u8,
        max_visible_users_per_group: u8,
        max_visible_users_total: u8,
    ) {
        self.coordinator
            .apply_voice_config(
                mode,
                PreferredSource::Ts6,
                VoiceCollectionLayout {
                    multi_server: MultiServerLayout {
                        enabled,
                        max_visible_servers,
                        max_visible_users_per_group,
                        max_visible_users_total,
                    },
                    ..VoiceCollectionLayout::default()
                },
            )
            .unwrap();
    }

    fn input(&self, mic_evidence: MicEvidence) -> ConnectionSnapshotInput {
        ConnectionSnapshotInput {
            in_server: true,
            channel_id: Some(DecimalU64(1)),
            sync_state: SyncState::Ready,
            mic_evidence,
            timestamp_ms: self.now.load(Ordering::Relaxed),
            members: vec![member("self", true)],
            ..ConnectionSnapshotInput::default()
        }
    }

    fn open(&self, source: ConnectionSource, mic: MicEvidence) -> VoiceCollectionGroup {
        self.store.open_connection(source, self.input(mic)).unwrap()
    }

    fn view(&self) -> VoiceCollectionSnapshot {
        self.store.collection_snapshot().unwrap()
    }

    fn keys(&self) -> Vec<ConnectionKey> {
        self.view()
            .groups
            .into_iter()
            .map(|group| group.key)
            .collect()
    }

    fn drop_connection(&self, group: &VoiceCollectionGroup) {
        assert!(self
            .store
            .disconnect_voice_connection(
                &group.key,
                group.cursor(),
                self.now.load(Ordering::Relaxed)
            )
            .unwrap());
    }

    fn apply(&self, group: &VoiceCollectionGroup, change: ConnectionChange) -> VoiceGroupCursor {
        self.store
            .apply_connection_delta(
                &group.key,
                group.cursor(),
                change,
                self.now.load(Ordering::Relaxed),
                ActivityDelivery::Immediate,
            )
            .unwrap()
            .unwrap()
            .cursor
    }

    fn talk(&self, group: &VoiceCollectionGroup, stamp: u64) {
        self.apply(
            group,
            ConnectionChange::Member(MemberChange::Update {
                member_id: "self".into(),
                patch: VoiceMemberPatch {
                    talk_status: Some(TalkStatus::Talking),
                    talk_started_at_ms: crate::domain::PatchField::Value(stamp),
                    ..VoiceMemberPatch::default()
                },
            }),
        );
    }

    fn advance(&self, now: u64) -> SourceStatus {
        self.time(now);
        self.coordinator.arbitrate_if_due(now).unwrap()
    }
}

#[test]
fn source_mode_and_multi_server_matrix_with_mixed_ready_and_syncing() {
    for multi in [false, true] {
        let h = Harness::new(multi);
        let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
        let b = h.open(ConnectionSource::Ts3, MicEvidence::None);
        let c = h.open(ConnectionSource::Ts6, MicEvidence::None);
        h.store
            .open_connection(
                ConnectionSource::Ts6,
                ConnectionSnapshotInput {
                    sync_state: SyncState::Syncing,
                    ..h.input(MicEvidence::None)
                },
            )
            .unwrap();
        assert_eq!(
            h.keys(),
            if multi {
                vec![a.key.clone(), b.key.clone(), c.key.clone()]
            } else {
                vec![a.key.clone()]
            }
        );
        let status = h.coordinator.source_status().unwrap();
        assert_eq!(
            status.active_sources,
            if multi {
                vec![DataSourceKind::Ts6, DataSourceKind::Ts3]
            } else {
                vec![DataSourceKind::Ts6]
            }
        );
        assert_eq!(status.active_source, DataSourceKind::Ts6);
        assert_eq!(status.ts6.ready_connection_count, 2);
        assert!(status.ts6.ready && status.ts6.syncing);
        assert_eq!(status.ts3.ready_connection_count, 1);
        h.configure(DataSourceMode::Ts6, multi, 3, 5, 12);
        assert_eq!(
            h.keys(),
            if multi {
                vec![a.key.clone(), c.key.clone()]
            } else {
                vec![a.key]
            }
        );
        h.configure(DataSourceMode::Ts3, multi, 3, 5, 12);
        assert_eq!(h.keys(), vec![b.key.clone()]);
        h.drop_connection(&b);
        assert!(h.keys().is_empty());
        assert_eq!(
            h.coordinator.source_status().unwrap().active_source,
            DataSourceKind::None
        );
    }
}

#[test]
fn single_mode_keeps_v1_source_hold_talk_window_and_current_connection_fallback() {
    let h = Harness::new(false);
    let ts3 = h.open(ConnectionSource::Ts3, MicEvidence::High);
    let ts6 = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let tab = h.open(ConnectionSource::Ts6, MicEvidence::None);
    assert_eq!(h.keys(), vec![ts3.key.clone()]);
    h.advance(10_999);
    assert_eq!(h.keys(), vec![ts3.key.clone()]);
    h.advance(11_000);
    assert_eq!(h.keys(), vec![ts6.key.clone()]);
    assert!(h.store.set_current_voice_connection(&tab.key).unwrap());
    assert_eq!(h.keys(), vec![tab.key.clone()]);
    h.time(11_001);
    h.talk(&ts3, 11_001);
    assert_eq!(h.keys(), vec![ts3.key.clone()]);
    h.advance(41_001);
    assert_eq!(h.keys(), vec![ts3.key]);
    h.advance(41_002);
    assert_eq!(h.keys(), vec![tab.key.clone()]);
    h.drop_connection(&tab);
    assert_eq!(h.keys(), vec![ts6.key]);
}

#[test]
fn higher_rank_waits_for_ten_seconds_and_new_admission_appends() {
    let h = Harness::new(true);
    h.configure(DataSourceMode::Auto, true, 2, 5, 12);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let b = h.open(ConnectionSource::Ts6, MicEvidence::Medium);
    h.time(2_000);
    let c = h.open(ConnectionSource::Ts3, MicEvidence::High);
    assert_eq!(h.keys(), vec![a.key.clone(), b.key.clone()]);
    assert_eq!(h.view().layout.overflow_server_count, 1);
    assert_eq!(
        h.coordinator.next_arbitration_deadline_ms().unwrap(),
        Some(11_000)
    );
    h.advance(10_999);
    assert_eq!(h.keys(), vec![a.key, b.key.clone()]);
    h.advance(11_000);
    assert_eq!(h.keys(), vec![b.key.clone(), c.key.clone()]);
    assert_eq!(h.view().layout.height_priority_keys, vec![c.key, b.key]);
}

#[test]
fn ranking_changes_only_resample_height_priority_on_structure_and_unhide_interrupts_hold() {
    let h = Harness::new(true);
    h.configure(DataSourceMode::Auto, true, 2, 5, 12);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let b = h.open(ConnectionSource::Ts3, MicEvidence::None);
    let baseline = h.view();
    h.apply(&b, ConnectionChange::MicEvidence(MicEvidence::High));
    assert_eq!(h.view().collection_revision, baseline.collection_revision);
    assert_eq!(
        h.view().layout.height_priority_keys,
        baseline.layout.height_priority_keys
    );
    let c = h.open(ConnectionSource::Ts6, MicEvidence::Medium);
    assert_eq!(h.keys(), vec![a.key, b.key.clone()]);
    assert!(h.store.set_connection_hidden(&c.key, true).unwrap());
    let before_unhide = h.view().collection_revision;
    assert!(h.store.set_connection_hidden(&c.key, false).unwrap());
    assert_eq!(h.keys(), vec![b.key.clone(), c.key.clone()]);
    assert_eq!(h.view().layout.height_priority_keys, vec![b.key, c.key]);
    assert_eq!(h.view().collection_revision.0, before_unhide.0 + 1);
}

#[test]
fn same_talk_round_cannot_renew_recent_talk_rank() {
    let h = Harness::new(true);
    h.configure(DataSourceMode::Auto, true, 2, 5, 12);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let b = h.open(ConnectionSource::Ts3, MicEvidence::None);
    let c = h.open(ConnectionSource::Ts3, MicEvidence::None);
    h.time(2_000);
    h.talk(&c, 2_000);
    h.advance(11_000);
    assert_eq!(h.keys(), vec![a.key.clone(), c.key.clone()]);
    h.time(20_000);
    let cursor = h
        .store
        .connection_baseline(&c.key)
        .unwrap()
        .unwrap()
        .cursor();
    let mut baseline = h.input(MicEvidence::None);
    baseline.members[0].talk_status = TalkStatus::Talking;
    baseline.members[0].talk_started_at_ms = Some(2_000);
    h.store
        .replace_connection_snapshot(&c.key, cursor, baseline)
        .unwrap()
        .unwrap();
    h.advance(32_000);
    assert_eq!(h.keys(), vec![a.key.clone(), c.key]);
    h.advance(32_001);
    assert_eq!(h.keys(), vec![a.key, b.key]);
}

#[test]
fn placeholder_preserves_slots_and_expiry_adds_fourth_server_in_one_commit() {
    let h = Harness::new(true);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::High);
    let b = h.open(ConnectionSource::Ts3, MicEvidence::Medium);
    let c = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let before = h.view();
    h.time(12_000);
    h.drop_connection(&a);
    let occupied = h.view();
    let d = h.open(ConnectionSource::Ts3, MicEvidence::None);
    assert_eq!(h.keys(), vec![a.key.clone(), b.key.clone(), c.key.clone()]);
    assert_eq!(occupied.layout.multi_server, before.layout.multi_server);
    assert_eq!(
        occupied.layout.height_priority_keys,
        vec![b.key.clone(), c.key.clone(), a.key.clone()]
    );
    assert!(occupied.groups[0].reconnecting);
    assert!(occupied.groups[0].snapshot.members.is_empty());
    assert_eq!(occupied.groups[0].mic_evidence, MicEvidence::None);
    assert!(occupied.groups[0].snapshot.session_id > a.snapshot.session_id);
    assert_eq!(occupied.groups[1..], before.groups[1..]);
    let publication = h
        .published
        .lock()
        .unwrap()
        .structures
        .iter()
        .find(|(event, _)| event.collection_revision == occupied.collection_revision)
        .unwrap()
        .clone();
    assert_eq!(
        publication.0.updated_groups,
        vec![occupied.groups[0].clone()]
    );
    assert!(publication.1);
    h.advance(13_999);
    assert_eq!(h.keys().len(), 3);
    let revision = h.view().collection_revision;
    h.time(14_000);
    assert!(!h.store.set_connection_hidden(&a.key, true).unwrap());
    assert_eq!(h.view().collection_revision, revision);
    h.published.lock().unwrap().structures.clear();
    h.advance(14_000);
    let published = h.published.lock().unwrap();
    assert_eq!(published.structures.len(), 1);
    let event = &published.structures[0].0;
    assert_eq!(event.collection_revision.0, revision.0 + 1);
    assert_eq!(event.keys, vec![b.key, c.key, d.key.clone()]);
    assert_eq!(event.added_groups[0].key, d.key);
    assert!(!h.store.set_connection_hidden(&a.key, false).unwrap());
}

#[test]
fn manual_last_disconnect_hiding_and_epoch_supersede_the_grace_period() {
    let h = Harness::new(true);
    h.configure(DataSourceMode::Ts6, true, 3, 5, 12);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
    let b = h.open(ConnectionSource::Ts6, MicEvidence::None);
    h.open(ConnectionSource::Ts3, MicEvidence::None);
    h.drop_connection(&a);
    let new = h.open(ConnectionSource::Ts6, MicEvidence::None);
    h.drop_connection(&b);
    assert!(h.store.set_connection_hidden(&a.key, true).unwrap());
    assert!(!h.store.set_connection_hidden(&a.key, false).unwrap());
    h.drop_connection(&new);
    assert!(h.keys().is_empty());
    let status = h.coordinator.source_status().unwrap();
    assert_eq!(status.active_source, DataSourceKind::None);
    assert_eq!(status.ts3.ready_connection_count, 1);
    let old_epoch = h.view().view_epoch;
    h.configure(DataSourceMode::Auto, true, 3, 5, 12);
    let current = h.view();
    assert_eq!(current.view_epoch.0, old_epoch.0 + 1);
    assert!(current.groups.iter().all(|group| !group.reconnecting));
    h.drop_connection(&current.groups[0]);
    assert!(h.view().groups[0].reconnecting);
    h.configure(DataSourceMode::Ts6, false, 3, 5, 12);
    assert!(h.keys().is_empty());
    assert_eq!(h.coordinator.next_arbitration_deadline_ms().unwrap(), None);
}

#[test]
fn budget_hot_update_publishes_revision_and_prioritizes_live_groups() {
    let h = Harness::new(true);
    let a = h.open(ConnectionSource::Ts6, MicEvidence::High);
    let b = h.open(ConnectionSource::Ts6, MicEvidence::Medium);
    let c = h.open(ConnectionSource::Ts3, MicEvidence::None);
    h.drop_connection(&a);
    let occupied = h.view();
    h.configure(DataSourceMode::Auto, true, 2, 2, 4);
    let after = h.view();
    assert_eq!(after.view_epoch, occupied.view_epoch);
    assert_eq!(
        after.collection_revision.0,
        occupied.collection_revision.0 + 1
    );
    assert_eq!(h.keys(), vec![b.key, c.key]);
    assert_eq!(after.layout.multi_server.max_visible_users_per_group, 2);
    assert_eq!(after.layout.multi_server.max_visible_users_total, 4);
    h.configure(DataSourceMode::Auto, true, 2, 3, 5);
    assert_eq!(
        h.view().collection_revision.0,
        after.collection_revision.0 + 1
    );
    h.configure(DataSourceMode::Auto, false, 2, 3, 5);
    assert_eq!(h.view().view_epoch.0, after.view_epoch.0 + 1);
    assert_eq!(h.view().collection_revision.0, 0);
}

#[test]
fn mock_epoch_takeover_and_silent_restore_for_single_and_multi_groups() {
    for multi in [false, true] {
        let h = Harness::new(multi);
        let a = h.open(ConnectionSource::Ts6, MicEvidence::None);
        let b = h.open(ConnectionSource::Ts3, MicEvidence::None);
        let m1 = h.open(ConnectionSource::Mock, MicEvidence::None);
        let m2 = h.open(ConnectionSource::Mock, MicEvidence::None);
        let real_epoch = h.view().view_epoch;
        assert!(h.coordinator.activate_mock(false).is_ok());
        assert_eq!(
            h.keys(),
            if multi {
                vec![m1.key, m2.key]
            } else {
                vec![m1.key]
            }
        );
        assert_eq!(h.view().view_epoch.0, real_epoch.0 + 1);
        let new_member = member("background", false);
        h.apply(
            &a,
            ConnectionChange::Member(MemberChange::Upsert {
                member: new_member.clone(),
                reason: "join".into(),
            }),
        );
        h.published.lock().unwrap().structures.clear();
        h.coordinator.deactivate_mock().unwrap();
        let restored = h.view();
        assert_eq!(restored.view_epoch.0, real_epoch.0 + 2);
        assert_eq!(restored.collection_revision.0, 0);
        assert_eq!(
            h.keys(),
            if multi {
                vec![a.key, b.key]
            } else {
                vec![a.key]
            }
        );
        assert_eq!(restored.groups[0].sequence.0, 1);
        assert_eq!(restored.groups[0].snapshot.members[1], new_member);
        let events = h.published.lock().unwrap();
        assert_eq!(events.structures.len(), 1);
        assert_eq!(events.structures[0].0.added_groups, restored.groups);
        assert_eq!(events.activities, 0);
    }
}

#[test]
fn legacy_mock_snapshot_and_delta_write_the_managed_single_group() {
    let h = Harness::new(true);
    let first = h.coordinator.activate_mock(true).unwrap();
    let baseline = VoiceSnapshot {
        source: DataSourceKind::Mock,
        session_id: first,
        connection_id: Some(DecimalId(11)),
        channel_id: Some(DecimalId(4)),
        sync_state: SyncState::Ready,
        ..VoiceSnapshot::default()
    };
    assert!(h
        .coordinator
        .submit_snapshot(DataSourceKind::Mock, baseline.clone())
        .unwrap());
    let group = h.view().groups.remove(0);
    let member = member("mock:one", false);
    assert!(h
        .coordinator
        .submit_delta(
            DataSourceKind::Mock,
            VoiceDeltaEvent {
                session_id: first,
                kind: crate::domain::VoiceDeltaKind::MemberJoined,
                member_id: member.id.clone(),
                member: Some(member.clone()),
                ..VoiceDeltaEvent::default()
            },
            None
        )
        .unwrap());
    assert_eq!(h.view().groups[0].snapshot.members, vec![member]);
    let second = h.coordinator.activate_mock(true).unwrap();
    assert!(h.keys().is_empty());
    assert!(h
        .coordinator
        .submit_snapshot(
            DataSourceKind::Mock,
            VoiceSnapshot {
                session_id: second,
                ..baseline
            }
        )
        .unwrap());
    assert_ne!(h.keys(), vec![group.key]);
}

#[test]
fn current_runtime_adapters_can_feed_both_sources_and_resume_in_place() {
    let h = Harness::new(true);
    let baseline = |source, raw_id| VoiceSnapshot {
        source,
        connection_id: Some(DecimalId(raw_id)),
        channel_id: Some(DecimalId(1)),
        sync_state: SyncState::Ready,
        ..VoiceSnapshot::default()
    };
    let mut ts6 = baseline(DataSourceKind::Ts6, 42);
    ts6.members.push(member("ts6:42:5", true));
    h.coordinator.sync_current_ts6(Some(ts6), 1_000).unwrap();
    let ready_ts3 = Ts3Status {
        in_server: true,
        ready: true,
        ready_connection_count: 1,
        ..Ts3Status::default()
    };
    let ts3 = baseline(DataSourceKind::Ts3, 82);
    h.coordinator
        .accept_ts3_snapshot(ready_ts3.clone(), ts3.clone(), None)
        .unwrap();
    let groups = h.view().groups;
    assert_eq!(groups.len(), 2);
    let a = &groups[0];
    let b = &groups[1];
    assert_eq!(
        a.snapshot.members[0].id,
        format!("ts6:{}:5", a.key.connection_id)
    );
    h.coordinator
        .update_current_ts6(
            &VoiceDeltaEvent {
                kind: crate::domain::VoiceDeltaKind::MemberJoined,
                member_id: "ts6:42:6".into(),
                member: Some(member("ts6:42:6", false)),
                timestamp_ms: 1_001,
                ..VoiceDeltaEvent::default()
            },
            "join",
        )
        .unwrap();
    assert_eq!(
        h.view().groups[0].snapshot.members[1].id,
        format!("ts6:{}:6", a.key.connection_id)
    );
    h.coordinator
        .mark_ts3_synchronizing(Ts3Status {
            ready: false,
            syncing: true,
            ..ready_ts3.clone()
        })
        .unwrap();
    assert_eq!(h.keys(), vec![a.key.clone()]);
    assert!(h.coordinator.source_status().unwrap().ts3.syncing);
    h.coordinator
        .accept_ts3_snapshot(ready_ts3.clone(), ts3, None)
        .unwrap();
    assert_eq!(h.keys(), vec![a.key.clone(), b.key.clone()]);
    assert_eq!(
        h.view().groups[1].snapshot.session_id,
        b.snapshot.session_id
    );
    h.coordinator.sync_current_ts6(None, 1_002).unwrap();
    assert!(h.view().groups[0].reconnecting);
    assert_eq!(
        h.coordinator.source_status().unwrap().active_sources,
        vec![DataSourceKind::Ts3]
    );
}

#[tokio::test]
async fn shared_timer_observes_store_deadline_and_is_joinable() {
    let h = Harness::new(true);
    let group = h.open(ConnectionSource::Ts3, MicEvidence::None);
    h.drop_connection(&group);
    h.time(2_990);
    let timer = h.coordinator.spawn_deadline_timer().unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !h.keys().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(h.coordinator.next_arbitration_deadline_ms().unwrap(), None);
    tokio::time::timeout(Duration::from_secs(1), timer.shutdown())
        .await
        .unwrap();
}
