use std::{
    collections::HashSet,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde_json::json;

use crate::{
    domain::{
        ActivityKind, ChannelActivityEvent, ChannelMember, DataSourceKind, DecimalId, SourceStatus,
        SyncState, TalkStatus, VoiceDeltaEvent, VoiceDeltaKind, VoiceSnapshot,
    },
    voice::{VoiceEvent, VoiceStateStore},
};

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum RecordedEvent {
    Snapshot(VoiceSnapshot),
    Delta(VoiceDeltaEvent),
    Activity(ChannelActivityEvent),
    Status(SourceStatus),
}

fn recorded_store() -> (Arc<VoiceStateStore>, Arc<Mutex<Vec<RecordedEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let store = VoiceStateStore::new(move |event| {
        let recorded = match event {
            VoiceEvent::Snapshot { snapshot, .. } => RecordedEvent::Snapshot(snapshot.clone()),
            VoiceEvent::Delta { delta, .. } => RecordedEvent::Delta(delta.clone()),
            VoiceEvent::Activity(activity) => RecordedEvent::Activity(activity.clone()),
            VoiceEvent::SourceStatus(status) => RecordedEvent::Status(status.clone()),
        };
        if let Ok(mut guard) = sink.lock() {
            guard.push(recorded);
        }
    });
    (Arc::new(store), events)
}

fn event_session(event: &RecordedEvent) -> Option<DecimalId> {
    match event {
        RecordedEvent::Snapshot(snapshot) => Some(snapshot.session_id),
        RecordedEvent::Delta(delta) => Some(delta.session_id),
        RecordedEvent::Activity(activity) => Some(activity.session_id),
        RecordedEvent::Status(_) => None,
    }
}

fn expected_hidden_counts(snapshot: &VoiceSnapshot) -> (usize, usize) {
    const N: usize = 8;
    let mut talkers: Vec<&ChannelMember> = snapshot
        .members
        .iter()
        .filter(|member| member.talk_status != TalkStatus::Silent)
        .collect();
    talkers.sort_by(|left, right| {
        right
            .priority_speaker
            .cmp(&left.priority_speaker)
            .then_with(|| left.talk_started_at_ms.cmp(&right.talk_started_at_ms))
            .then_with(|| left.id.cmp(&right.id))
    });
    let visible_talkers = talkers.len().min(N);
    let hidden_talking = talkers.len().saturating_sub(visible_talkers);
    let hidden_total = snapshot.members.len().saturating_sub(N);
    (hidden_total, hidden_talking)
}

fn assert_toggle_action(
    engine: &MockEngine,
    store: &VoiceStateStore,
    member_id: &str,
    action: MockAction,
    expected_on: impl Fn(&ChannelMember) -> bool,
) {
    let before_session = engine.state().unwrap().session_id;
    let next = engine.trigger_action(action.clone()).unwrap();
    assert_eq!(next.session_id, before_session);
    let snapshot = store.snapshot().unwrap();
    let member = snapshot
        .members
        .iter()
        .find(|member| member.id == member_id)
        .unwrap();
    assert!(expected_on(member));
    let toggled_back = engine.trigger_action(action).unwrap();
    assert_eq!(toggled_back.session_id, before_session);
    let snapshot = store.snapshot().unwrap();
    let member = snapshot
        .members
        .iter()
        .find(|member| member.id == member_id)
        .unwrap();
    assert!(!expected_on(member));
}

#[test]
fn fixed_scripts_are_deterministic_and_repeatable() {
    for script in MockScriptId::ALL {
        let first = run_script_deterministically(script, 10_000).unwrap();
        let second = run_script_deterministically(script, 10_000).unwrap();
        assert_eq!(first, second, "{}", script.as_str());
        assert_eq!(first.snapshots.len(), 2);
        assert_eq!(first.snapshots[0].sync_state, SyncState::Syncing);
        assert_eq!(first.snapshots[0].source, DataSourceKind::Mock);
        assert_eq!(first.snapshots[1].sync_state, SyncState::Ready);
        assert_eq!(first.snapshots[1].source, DataSourceKind::Mock);
        assert!(!first.deltas.is_empty());
        assert_eq!(first.source_statuses.len(), 1);
        assert!(first.source_statuses[0].mock_enabled);
        assert_eq!(first.source_statuses[0].active_source, DataSourceKind::Mock);

        let session = first.snapshots[1].session_id;
        let mut last_timestamp = 10_000;
        for delta in &first.deltas {
            assert_eq!(delta.session_id, session);
            assert!(delta.timestamp_ms >= last_timestamp);
            last_timestamp = delta.timestamp_ms;
        }
        for activity in &first.activities {
            assert_eq!(activity.session_id, session);
            assert_eq!(activity.source, DataSourceKind::Mock);
        }
    }
}

#[test]
fn s01_cycles_offscreen_members_quickly_in_twelve_person_channel() {
    let trace = run_script_deterministically(MockScriptId::S01RapidInterrupt, 5_000).unwrap();
    let ready = &trace.snapshots[1];
    assert_eq!(ready.members.len(), 12);
    assert!(ready
        .members
        .iter()
        .all(|member| member.talk_status == TalkStatus::Silent));

    let talk_changes: Vec<&VoiceDeltaEvent> = trace
        .deltas
        .iter()
        .filter(|delta| delta.kind == VoiceDeltaKind::TalkChanged)
        .collect();
    let expected_ids: Vec<String> = (8..=11)
        .flat_map(|index| [member_id_at(index), member_id_at(index)])
        .collect();
    let actual_ids: Vec<String> = talk_changes
        .iter()
        .map(|delta| delta.member_id.clone())
        .collect();
    assert_eq!(actual_ids, expected_ids);
    for (index, delta) in talk_changes.iter().enumerate() {
        assert_eq!(delta.sequence, (index as u64) + 1);
        let patch = delta.patch.as_ref().unwrap();
        assert_eq!(
            patch.talk_status,
            Some(if index % 2 == 0 {
                TalkStatus::Talking
            } else {
                TalkStatus::Silent
            })
        );
    }
    assert_eq!(trace.deltas[0].timestamp_ms, 5_300);
    assert_eq!(trace.deltas[1].timestamp_ms, 5_500);
    assert!(trace.activities.is_empty());
    assert_eq!(trace.final_snapshot.members.len(), 12);
    assert!(trace
        .final_snapshot
        .members
        .iter()
        .all(|member| member.talk_status == TalkStatus::Silent));
}

#[test]
fn s02_has_ten_simultaneous_talkers_and_full_seat_priority_interruption() {
    let trace = run_script_deterministically(MockScriptId::S02FullTalkingPriority, 20_000).unwrap();
    let ready = &trace.snapshots[1];
    assert_eq!(ready.members.len(), 12);

    let final_snapshot = &trace.final_snapshot;
    assert_eq!(final_snapshot.members.len(), 12);
    let talkers: Vec<&ChannelMember> = final_snapshot
        .members
        .iter()
        .filter(|member| member.talk_status != TalkStatus::Silent)
        .collect();
    assert_eq!(talkers.len(), 10);
    let priority_id = member_id_at(11);
    let priority = final_snapshot
        .members
        .iter()
        .find(|member| member.id == priority_id)
        .unwrap();
    assert!(priority.priority_speaker);
    assert_eq!(priority.talk_status, TalkStatus::Talking);
    assert_eq!(
        final_snapshot
            .members
            .iter()
            .filter(|member| member.priority_speaker)
            .count(),
        1
    );
    assert_eq!(expected_hidden_counts(final_snapshot), (4, 2));

    let priority_start = trace
        .deltas
        .iter()
        .rposition(|delta| {
            delta.member_id == priority_id && delta.kind == VoiceDeltaKind::TalkChanged
        })
        .unwrap();
    for index in 2..=9 {
        let talker_id = member_id_at(index);
        let start = trace
            .deltas
            .iter()
            .position(|delta| {
                delta.member_id == talker_id && delta.kind == VoiceDeltaKind::TalkChanged
            })
            .unwrap();
        assert!(start < priority_start);
    }
    assert!(trace.deltas[priority_start..]
        .iter()
        .all(|delta| delta.member_id == priority_id));
}

#[test]
fn s03_crosses_threshold_with_real_join_and_leave_activity_events() {
    let trace = run_script_deterministically(MockScriptId::S03ThresholdCrossing, 30_000).unwrap();
    assert_eq!(trace.snapshots[1].members.len(), 8);

    let expected_kinds = vec![
        ActivityKind::Join,
        ActivityKind::Leave,
        ActivityKind::Join,
        ActivityKind::Leave,
        ActivityKind::Join,
        ActivityKind::Leave,
    ];
    let actual_kinds: Vec<ActivityKind> = trace.activities.iter().map(|item| item.kind).collect();
    assert_eq!(actual_kinds, expected_kinds);
    let actual_members: Vec<String> = trace
        .activities
        .iter()
        .map(|item| item.member_id.clone())
        .collect();
    assert_eq!(
        actual_members,
        vec![
            member_id_at(8),
            member_id_at(8),
            member_id_at(8),
            member_id_at(8),
            member_id_at(9),
            member_id_at(9),
        ]
    );
    let delta_kinds: Vec<VoiceDeltaKind> = trace.deltas.iter().map(|delta| delta.kind).collect();
    assert_eq!(
        delta_kinds,
        vec![
            VoiceDeltaKind::MemberJoined,
            VoiceDeltaKind::MemberLeft,
            VoiceDeltaKind::MemberJoined,
            VoiceDeltaKind::MemberLeft,
            VoiceDeltaKind::MemberJoined,
            VoiceDeltaKind::MemberLeft,
        ]
    );
    assert_eq!(trace.activities[0].timestamp_ms, 30_400);
    assert_eq!(trace.activities[5].timestamp_ms, 32_400);
    assert_eq!(trace.final_snapshot.members.len(), 8);
    let event_ids: HashSet<&str> = trace
        .activities
        .iter()
        .map(|item| item.event_id.as_str())
        .collect();
    assert_eq!(event_ids.len(), trace.activities.len());
}

#[test]
fn s03_follows_current_max_visible_users_and_stays_deterministic() {
    for max_visible_users in [3u8, 5, 8, 12, 20] {
        let first = run_script_deterministically_for(
            MockScriptId::S03ThresholdCrossing,
            max_visible_users,
            50_000,
        )
        .unwrap();
        let second = run_script_deterministically_for(
            MockScriptId::S03ThresholdCrossing,
            max_visible_users,
            50_000,
        )
        .unwrap();
        assert_eq!(first, second, "N={max_visible_users}");

        let expected_count = usize::from(max_visible_users);
        assert_eq!(first.snapshots[1].members.len(), expected_count);
        assert!(first.snapshots[1]
            .members
            .iter()
            .all(|member| member.nickname != "Unknown"));

        let guest_one = member_id_at(expected_count);
        let guest_two = member_id_at(expected_count + 1);
        assert_eq!(
            first
                .activities
                .iter()
                .map(|item| item.kind)
                .collect::<Vec<_>>(),
            vec![
                ActivityKind::Join,
                ActivityKind::Leave,
                ActivityKind::Join,
                ActivityKind::Leave,
                ActivityKind::Join,
                ActivityKind::Leave,
            ]
        );
        assert_eq!(
            first
                .activities
                .iter()
                .map(|item| item.member_id.clone())
                .collect::<Vec<_>>(),
            vec![
                guest_one.clone(),
                guest_one.clone(),
                guest_one.clone(),
                guest_one,
                guest_two.clone(),
                guest_two,
            ]
        );
        assert!(first
            .activities
            .iter()
            .all(|item| item.nickname != "Unknown"));
        assert_eq!(
            first
                .deltas
                .iter()
                .map(|delta| delta.kind)
                .collect::<Vec<_>>(),
            vec![
                VoiceDeltaKind::MemberJoined,
                VoiceDeltaKind::MemberLeft,
                VoiceDeltaKind::MemberJoined,
                VoiceDeltaKind::MemberLeft,
                VoiceDeltaKind::MemberJoined,
                VoiceDeltaKind::MemberLeft,
            ],
            "N={max_visible_users}"
        );
        assert_eq!(first.deltas[0].timestamp_ms, 50_400);
        assert_eq!(first.deltas[5].timestamp_ms, 52_400);
        assert_eq!(first.final_snapshot.members.len(), expected_count);
    }
}

#[test]
fn s03_clamps_max_visible_users_and_keeps_classic_n8_definition() {
    assert_eq!(
        script_definition_for(MockScriptId::S03ThresholdCrossing, 1).initial_member_count,
        3
    );
    assert_eq!(
        script_definition_for(MockScriptId::S03ThresholdCrossing, 30).initial_member_count,
        20
    );
    assert_eq!(
        script_definition_for(MockScriptId::S03ThresholdCrossing, 8),
        script_definition(MockScriptId::S03ThresholdCrossing)
    );
}

#[test]
fn showcase_covers_talking_whisper_membership_flags_and_priority_speaker() {
    let trace = run_script_deterministically(MockScriptId::Showcase, 40_000).unwrap();
    let final_snapshot = &trace.final_snapshot;
    assert_eq!(final_snapshot.members.len(), 12);
    assert!(final_snapshot
        .members
        .iter()
        .any(|member| member.id == "mock:1:2001" && member.nickname == "Mimosa"));
    assert!(final_snapshot
        .members
        .iter()
        .all(|member| member.id != member_id_at(8)));

    let member = |index: usize| {
        final_snapshot
            .members
            .iter()
            .find(|member| member.id == member_id_at(index))
            .unwrap()
    };
    assert_eq!(member(1).talk_status, TalkStatus::Silent);
    assert!(member(1).last_talk_ended_at_ms.is_some());
    assert_eq!(member(2).talk_status, TalkStatus::Whispering);
    assert!(member(3).input_muted);
    assert!(member(4).output_muted);
    assert!(member(5).input_hardware_disabled);
    assert!(member(6).away);
    assert!(member(7).is_recording);
    assert!(member(11).priority_speaker);
    assert_eq!(member(11).talk_status, TalkStatus::Talking);

    assert!(trace.deltas.iter().any(|delta| {
        delta.member_id == member_id_at(1)
            && delta
                .patch
                .as_ref()
                .is_some_and(|patch| patch.talk_status == Some(TalkStatus::Talking))
    }));
    assert!(trace
        .activities
        .iter()
        .any(|item| item.kind == ActivityKind::Join && item.nickname == "Mimosa"));
    assert!(trace
        .activities
        .iter()
        .any(|item| { item.kind == ActivityKind::Leave && item.member_id == member_id_at(8) }));
}

#[test]
fn start_preset_and_load_preset_actions_reset_sessions_and_status() {
    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));
    let initial = engine.state().unwrap();
    assert!(!initial.enabled);
    assert!(initial.session_id.is_none());
    assert_eq!(
        initial
            .scripts
            .iter()
            .map(|script| script.id)
            .collect::<Vec<_>>(),
        MockScriptId::ALL
            .into_iter()
            .chain(MockScriptId::MULTI)
            .collect::<Vec<_>>()
    );

    let state5 = engine.start_preset(MockPreset::Preset5).unwrap();
    assert!(state5.enabled);
    assert!(!state5.script_running);
    assert!(!state5.random_running);
    assert_eq!(state5.active_preset, Some(MockPreset::Preset5));
    let session5 = state5.session_id.unwrap();
    let snapshot5 = store.snapshot().unwrap();
    assert_eq!(snapshot5.session_id, session5);
    assert_eq!(snapshot5.source, DataSourceKind::Mock);
    assert_eq!(snapshot5.sync_state, SyncState::Ready);
    assert_eq!(snapshot5.members.len(), 5);
    let status5 = store.source_status().unwrap();
    assert!(status5.mock_enabled);
    assert_eq!(status5.active_source, DataSourceKind::Mock);

    {
        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 4);
        assert!(matches!(
            &recorded[0],
            RecordedEvent::Snapshot(snapshot)
                if snapshot.source == DataSourceKind::None
                    && snapshot.sync_state == SyncState::Invalidated
        ));
        assert!(matches!(
            &recorded[1],
            RecordedEvent::Snapshot(snapshot)
                if snapshot.sync_state == SyncState::Syncing
                    && snapshot.source == DataSourceKind::Mock
        ));
        assert!(matches!(
            &recorded[2],
            RecordedEvent::Status(status)
                if status.mock_enabled && status.active_source == DataSourceKind::Mock
        ));
        assert!(matches!(
            &recorded[3],
            RecordedEvent::Snapshot(snapshot)
                if snapshot.sync_state == SyncState::Ready && snapshot.members.len() == 5
        ));
    }

    let state12 = engine.trigger_action(MockAction::LoadPreset12).unwrap();
    assert_eq!(state12.active_preset, Some(MockPreset::Preset12));
    let session12 = state12.session_id.unwrap();
    assert!(session12.0 > session5.0);
    assert_eq!(store.snapshot().unwrap().members.len(), 12);
    assert_eq!(
        store.source_status().unwrap().active_source,
        DataSourceKind::Mock
    );
}

#[test]
fn interrupt_and_ten_talking_actions_control_twelve_person_channel() {
    let (store, _events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));

    let interrupted = engine
        .trigger_action(MockAction::Member11Interrupt)
        .unwrap();
    assert!(interrupted.enabled);
    assert_eq!(interrupted.active_preset, Some(MockPreset::Preset12));
    let session = interrupted.session_id.unwrap();
    assert_eq!(store.snapshot().unwrap().members.len(), 12);
    let target_id = member_id_at(10);
    let target = store
        .snapshot()
        .unwrap()
        .members
        .into_iter()
        .find(|member| member.id == target_id)
        .unwrap();
    assert_eq!(target.talk_status, TalkStatus::Talking);
    assert!(target.talk_started_at_ms.is_some());

    let stopped = engine
        .trigger_action(MockAction::Member11Interrupt)
        .unwrap();
    assert_eq!(stopped.session_id, Some(session));
    let target = store
        .snapshot()
        .unwrap()
        .members
        .into_iter()
        .find(|member| member.id == target_id)
        .unwrap();
    assert_eq!(target.talk_status, TalkStatus::Silent);
    assert!(target.talk_started_at_ms.is_none());
    assert!(target.last_talk_ended_at_ms.is_some());

    let ten = engine
        .trigger_action(MockAction::TenTalkingWithPriority)
        .unwrap();
    assert_eq!(ten.session_id, Some(session));
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.members.len(), 12);
    let talkers: Vec<&ChannelMember> = snapshot
        .members
        .iter()
        .filter(|member| member.talk_status != TalkStatus::Silent)
        .collect();
    assert_eq!(talkers.len(), 10);
    let priority = snapshot
        .members
        .iter()
        .find(|member| member.id == member_id_at(11))
        .unwrap();
    assert!(priority.priority_speaker);
    assert_eq!(priority.talk_status, TalkStatus::Talking);
    assert_eq!(expected_hidden_counts(&snapshot), (4, 2));
}

#[test]
fn showcase_then_twelve_person_actions_reset_atomically_without_unknown_member() {
    let (store, _events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));

    engine.run_script(MockScriptId::Showcase).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let state = engine.state().unwrap();
        let snapshot = store.snapshot().unwrap();
        let finished = !state.script_running
            && snapshot
                .members
                .iter()
                .any(|member| member.id == "mock:1:2001" && member.nickname == "Mimosa")
            && snapshot
                .members
                .iter()
                .all(|member| member.id != member_id_at(8));
        if finished {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Showcase 应在超时前自然结束并替换成员"
        );
        thread::sleep(Duration::from_millis(20));
    }

    let ten_talking = engine
        .trigger_action(MockAction::TenTalkingWithPriority)
        .unwrap();
    assert!(ten_talking.enabled);
    let interrupted = engine
        .trigger_action(MockAction::Member11Interrupt)
        .unwrap();
    assert!(interrupted.enabled);

    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.members.len(), 12);
    for index in 0..12 {
        let id = member_id_at(index);
        assert!(
            snapshot.members.iter().any(|member| member.id == id),
            "缺少标准成员 {id}"
        );
    }
    assert!(snapshot
        .members
        .iter()
        .all(|member| member.id != "mock:1:2001"));
}

#[test]
fn fixed_script_natural_completion_clears_running_state_and_notifies_callback() {
    let (store, _events) = recorded_store();
    let (tx, rx) = mpsc::channel();
    let engine = MockEngine::with_state_callback(Arc::clone(&store), move |state| {
        let _ = tx.send(state);
    });

    let started = engine
        .run_script(MockScriptId::S02FullTalkingPriority)
        .unwrap();
    assert!(started.script_running);

    let notified = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("固定剧本自然结束后应推送最新状态");
    assert!(notified.enabled);
    assert!(!notified.script_running);
    assert!(!notified.random_running);
    assert_eq!(
        notified.active_script,
        Some(MockScriptId::S02FullTalkingPriority)
    );
    assert_eq!(notified.session_id, started.session_id);

    let current = engine.state().unwrap();
    assert!(!current.script_running);
    assert_eq!(current.session_id, started.session_id);
}

#[test]
fn auto_random_seed_stays_within_javascript_safe_integer_range() {
    let (store, _events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    for _ in 0..8 {
        let state = engine.start_random(None).unwrap();
        let seed = state.random_seed.expect("自动随机种子应写入运行态");
        assert!(seed >= 1, "seed = {seed}");
        assert!(seed <= MAX_SAFE_INTEGER, "seed = {seed}");
    }
    engine.stop().unwrap();
}

#[test]
fn manual_toggles_and_membership_actions_cover_all_states() {
    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));
    let started = engine.start_preset(MockPreset::Preset12).unwrap();
    let session = started.session_id.unwrap();

    engine
        .trigger_action(MockAction::ToggleWhisper { member_id: None })
        .unwrap();
    let snapshot = store.snapshot().unwrap();
    let default_member = snapshot
        .members
        .iter()
        .find(|member| member.id == member_id_at(1))
        .unwrap();
    assert_eq!(default_member.talk_status, TalkStatus::Whispering);
    assert!(default_member.talk_started_at_ms.is_some());
    engine
        .trigger_action(MockAction::ToggleWhisper {
            member_id: Some(member_id_at(1)),
        })
        .unwrap();
    let snapshot = store.snapshot().unwrap();
    let default_member = snapshot
        .members
        .iter()
        .find(|member| member.id == member_id_at(1))
        .unwrap();
    assert_eq!(default_member.talk_status, TalkStatus::Silent);
    assert!(default_member.talk_started_at_ms.is_none());
    assert!(default_member.last_talk_ended_at_ms.is_some());

    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(3),
        MockAction::ToggleInputMuted {
            member_id: Some(member_id_at(3)),
        },
        |member| member.input_muted,
    );
    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(4),
        MockAction::ToggleOutputMuted {
            member_id: Some(member_id_at(4)),
        },
        |member| member.output_muted,
    );
    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(5),
        MockAction::ToggleHardwareDisabled {
            member_id: Some(member_id_at(5)),
        },
        |member| member.input_hardware_disabled,
    );
    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(6),
        MockAction::ToggleAway {
            member_id: Some(member_id_at(6)),
        },
        |member| member.away,
    );
    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(7),
        MockAction::ToggleRecording {
            member_id: Some(member_id_at(7)),
        },
        |member| member.is_recording,
    );
    assert_toggle_action(
        &engine,
        &store,
        &member_id_at(8),
        MockAction::TogglePrioritySpeaker {
            member_id: Some(member_id_at(8)),
        },
        |member| member.priority_speaker,
    );

    let before_count = store.snapshot().unwrap().members.len();
    let joined = engine
        .trigger_action(MockAction::MemberJoin {
            member_id: None,
            nickname: None,
        })
        .unwrap();
    assert_eq!(joined.session_id, Some(session));
    assert_eq!(joined.active_preset, Some(MockPreset::Preset12));
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.members.len(), before_count + 1);
    let guest = snapshot
        .members
        .iter()
        .find(|member| member.id == "mock:1:2001")
        .unwrap();
    assert_eq!(guest.nickname, "Guest1");
    assert!(!guest.is_self);
    assert!(events.lock().unwrap().iter().any(|event| matches!(
        event,
        RecordedEvent::Activity(activity)
            if activity.kind == ActivityKind::Join
                && activity.member_id == "mock:1:2001"
                && activity.nickname == "Guest1"
                && activity.session_id == session
    )));

    let left = engine
        .trigger_action(MockAction::MemberLeave {
            member_id: Some("mock:1:2001".to_string()),
        })
        .unwrap();
    assert_eq!(left.session_id, Some(session));
    assert_eq!(store.snapshot().unwrap().members.len(), before_count);
    assert!(events.lock().unwrap().iter().any(|event| matches!(
        event,
        RecordedEvent::Activity(activity)
            if activity.kind == ActivityKind::Leave
                && activity.member_id == "mock:1:2001"
                && activity.session_id == session
    )));

    engine
        .trigger_action(MockAction::MemberJoin {
            member_id: None,
            nickname: None,
        })
        .unwrap();
    let default_left = engine
        .trigger_action(MockAction::MemberLeave { member_id: None })
        .unwrap();
    assert_eq!(default_left.session_id, Some(session));
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.members.len(), before_count);
    assert!(snapshot
        .members
        .iter()
        .all(|member| member.id != "mock:1:2002"));

    assert!(matches!(
        engine.trigger_action(MockAction::ToggleAway {
            member_id: Some("mock:1:9999".to_string()),
        }),
        Err(MockError::UnknownMember)
    ));
}

#[test]
fn switching_scripts_and_stopping_cancel_old_tasks_without_leaks() {
    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));

    let first = engine.run_script(MockScriptId::S01RapidInterrupt).unwrap();
    assert!(first.enabled);
    assert!(first.script_running);
    assert_eq!(first.active_script, Some(MockScriptId::S01RapidInterrupt));
    let first_session = first.session_id.unwrap();

    let second = engine
        .run_script(MockScriptId::S02FullTalkingPriority)
        .unwrap();
    assert!(second.script_running);
    assert_eq!(
        second.active_script,
        Some(MockScriptId::S02FullTalkingPriority)
    );
    let second_session = second.session_id.unwrap();
    assert!(second_session.0 > first_session.0);
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.session_id, second_session);
    assert_eq!(snapshot.sync_state, SyncState::Ready);
    assert_eq!(snapshot.members.len(), 12);

    let old_count = events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event_session(event) == Some(first_session))
        .count();
    let marker = events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(450));
    {
        let recorded = events.lock().unwrap();
        assert_eq!(
            recorded
                .iter()
                .filter(|event| event_session(event) == Some(first_session))
                .count(),
            old_count
        );
        for event in &recorded[marker..] {
            if let Some(session) = event_session(event) {
                assert_eq!(session, second_session);
            }
        }
    }

    let stop_started = Instant::now();
    let stopped = engine.stop().unwrap();
    assert!(stop_started.elapsed() < Duration::from_secs(1));
    assert!(!stopped.enabled);
    assert!(!stopped.script_running);
    assert!(!stopped.random_running);
    assert!(stopped.active_script.is_none());
    assert!(stopped.active_preset.is_none());
    assert!(stopped.session_id.is_none());
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.sync_state, SyncState::Invalidated);
    assert_eq!(snapshot.source, DataSourceKind::None);
    assert!(snapshot.members.is_empty());
    let status = store.source_status().unwrap();
    assert!(!status.mock_enabled);
    assert_eq!(status.active_source, DataSourceKind::None);

    let count_after_stop = events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(450));
    {
        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), count_after_stop);
        assert!(matches!(
            &recorded[recorded.len() - 2],
            RecordedEvent::Snapshot(snapshot)
                if snapshot.sync_state == SyncState::Invalidated
                    && snapshot.source == DataSourceKind::None
        ));
        assert!(matches!(
            &recorded[recorded.len() - 1],
            RecordedEvent::Status(status)
                if !status.mock_enabled && status.active_source == DataSourceKind::None
        ));
    }
}

#[test]
fn reset_action_clears_running_script_and_disables_mock() {
    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));
    let started = engine.run_script(MockScriptId::S01RapidInterrupt).unwrap();
    let old_session = started.session_id.unwrap();

    let reset_started = Instant::now();
    let state = engine.trigger_action(MockAction::Reset).unwrap();
    assert!(reset_started.elapsed() < Duration::from_secs(1));
    assert!(!state.enabled);
    assert!(state.active_preset.is_none());
    assert!(state.active_script.is_none());
    assert!(!state.script_running);
    assert!(!state.random_running);
    assert!(state.session_id.is_none());
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.sync_state, SyncState::Invalidated);
    assert!(snapshot.session_id.0 > old_session.0);
    assert!(snapshot.members.is_empty());
    let status = store.source_status().unwrap();
    assert!(!status.mock_enabled);
    assert_eq!(status.active_source, DataSourceKind::None);

    let marker = events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(450));
    assert_eq!(events.lock().unwrap().len(), marker);
}

#[test]
fn random_simulation_is_seed_deterministic_emits_events_and_cancels_cleanly() {
    let mut first = XorShift64::new(123_456_789);
    let mut second = XorShift64::new(123_456_789);
    let sequence_a: Vec<u64> = (0..16).map(|_| first.next_u64()).collect();
    let sequence_b: Vec<u64> = (0..16).map(|_| second.next_u64()).collect();
    assert_eq!(sequence_a, sequence_b);
    assert!(sequence_a.iter().all(|value| *value != 0));
    let mut zero_a = XorShift64::new(0);
    let mut zero_b = XorShift64::new(0);
    assert_eq!(zero_a.next_u64(), zero_b.next_u64());
    assert_ne!(zero_a.next_u64(), 0);

    let snapshot = VoiceSnapshot {
        source: DataSourceKind::Mock,
        sync_state: SyncState::Ready,
        members: preset_members(MockPreset::Preset12),
        ..VoiceSnapshot::default()
    };
    let mut sim_a = RandomSimulator::new(42);
    let mut sim_b = RandomSimulator::new(42);
    let mut ops_a = Vec::new();
    let mut ops_b = Vec::new();
    for _ in 0..24 {
        ops_a.push((sim_a.next_delay_ms(), sim_a.next_op(&snapshot)));
        ops_b.push((sim_b.next_delay_ms(), sim_b.next_op(&snapshot)));
    }
    assert_eq!(ops_a, ops_b);
    let mut sim_c = RandomSimulator::new(43);
    let ops_c: Vec<_> = (0..24)
        .map(|_| (sim_c.next_delay_ms(), sim_c.next_op(&snapshot)))
        .collect();
    assert_ne!(ops_a, ops_c);

    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));
    let started = engine.start_random(Some(42)).unwrap();
    assert!(started.enabled);
    assert!(started.random_running);
    assert!(!started.script_running);
    assert_eq!(started.random_seed, Some(42));
    assert_eq!(started.active_preset, Some(MockPreset::Preset12));
    let session = started.session_id.unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_event = false;
    loop {
        let found = events.lock().unwrap().iter().any(|event| match event {
            RecordedEvent::Delta(delta) => delta.session_id == session,
            RecordedEvent::Activity(activity) => activity.session_id == session,
            _ => false,
        });
        if found {
            saw_event = true;
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(saw_event, "随机模拟应在超时前产生状态事件");

    let switched = engine.run_script(MockScriptId::S01RapidInterrupt).unwrap();
    assert!(!switched.random_running);
    assert!(switched.script_running);
    assert_eq!(
        switched.active_script,
        Some(MockScriptId::S01RapidInterrupt)
    );
    assert!(switched.random_seed.is_none());

    let random_again = engine.start_random(Some(7)).unwrap();
    assert!(!random_again.script_running);
    assert!(random_again.random_running);
    assert_eq!(random_again.random_seed, Some(7));

    let stopped = engine.stop().unwrap();
    assert!(!stopped.enabled);
    assert!(!stopped.random_running);
    assert!(!stopped.script_running);
    let marker = events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(450));
    assert_eq!(events.lock().unwrap().len(), marker);
}

#[test]
fn wire_contract_uses_camel_case_tags_and_ids() {
    for script in MockScriptId::ALL.into_iter().chain(MockScriptId::MULTI) {
        let wire = serde_json::to_value(script).unwrap();
        assert_eq!(wire, json!(script.as_str()));
        assert_eq!(
            serde_json::from_value::<MockScriptId>(wire).unwrap(),
            script
        );
    }
    assert_eq!(
        serde_json::to_value(MockPreset::Preset5).unwrap(),
        json!("preset5")
    );
    assert_eq!(
        serde_json::to_value(MockPreset::Preset12).unwrap(),
        json!("preset12")
    );

    let state = MockRuntimeState {
        enabled: true,
        active_preset: Some(MockPreset::Preset12),
        active_script: None,
        script_running: false,
        random_running: false,
        random_seed: Some(42),
        session_id: Some(DecimalId(7)),
        scripts: script_infos(),
    };
    let wire = serde_json::to_value(&state).unwrap();
    assert_eq!(wire["activePreset"], json!("preset12"));
    assert_eq!(wire["activeScript"], json!(null));
    assert_eq!(wire["sessionId"], json!("7"));
    assert_eq!(wire["scripts"][0]["id"], json!("s01"));
    assert_eq!(wire["scripts"][0]["stepCount"], json!(8));
    assert_eq!(
        serde_json::from_value::<MockRuntimeState>(wire).unwrap(),
        state
    );

    let actions = [
        (MockAction::LoadPreset5, json!({"type": "loadPreset5"})),
        (MockAction::LoadPreset12, json!({"type": "loadPreset12"})),
        (
            MockAction::Member11Interrupt,
            json!({"type": "member11Interrupt"}),
        ),
        (
            MockAction::TenTalkingWithPriority,
            json!({"type": "tenTalkingWithPriority"}),
        ),
        (
            MockAction::ToggleWhisper {
                member_id: Some("mock:1:1002".to_string()),
            },
            json!({"type": "toggleWhisper", "memberId": "mock:1:1002"}),
        ),
        (
            MockAction::ToggleWhisper { member_id: None },
            json!({"type": "toggleWhisper"}),
        ),
        (
            MockAction::MemberJoin {
                member_id: None,
                nickname: None,
            },
            json!({"type": "memberJoin"}),
        ),
        (
            MockAction::MemberLeave {
                member_id: Some("mock:1:1002".to_string()),
            },
            json!({"type": "memberLeave", "memberId": "mock:1:1002"}),
        ),
        (
            MockAction::ToggleInputMuted { member_id: None },
            json!({"type": "toggleInputMuted"}),
        ),
        (
            MockAction::ToggleOutputMuted { member_id: None },
            json!({"type": "toggleOutputMuted"}),
        ),
        (
            MockAction::ToggleHardwareDisabled { member_id: None },
            json!({"type": "toggleHardwareDisabled"}),
        ),
        (
            MockAction::ToggleAway { member_id: None },
            json!({"type": "toggleAway"}),
        ),
        (
            MockAction::ToggleRecording { member_id: None },
            json!({"type": "toggleRecording"}),
        ),
        (
            MockAction::TogglePrioritySpeaker { member_id: None },
            json!({"type": "togglePrioritySpeaker"}),
        ),
        (MockAction::Reset, json!({"type": "reset"})),
    ];
    for (action, expected) in actions {
        let wire = serde_json::to_value(&action).unwrap();
        assert_eq!(wire, expected);
        assert_eq!(serde_json::from_value::<MockAction>(wire).unwrap(), action);
    }
}

#[test]
fn manual_mock_join_and_leave_with_inline_callback_never_deadlocks() {
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        // Mirrors lib.rs main-thread inline publish callback behavior during trigger_mock_action.
        let validity_history = Arc::new(Mutex::new((false, Vec::<bool>::new())));
        let delta_flags = Arc::new(Mutex::new(Vec::<(VoiceDeltaKind, bool)>::new()));
        let validity_sink = Arc::clone(&validity_history);
        let delta_sink = Arc::clone(&delta_flags);

        let store = Arc::new(VoiceStateStore::new(move |event| match event {
            VoiceEvent::Snapshot { has_valid_data, .. } => {
                let mut guard = validity_sink.lock().unwrap();
                if guard.0 != has_valid_data {
                    guard.0 = has_valid_data;
                    guard.1.push(has_valid_data);
                }
            }
            VoiceEvent::Delta {
                delta,
                has_valid_data,
            } => {
                delta_sink
                    .lock()
                    .unwrap()
                    .push((delta.kind, has_valid_data));
                let mut guard = validity_sink.lock().unwrap();
                if guard.0 != has_valid_data {
                    guard.0 = has_valid_data;
                    guard.1.push(has_valid_data);
                }
            }
            VoiceEvent::Activity(_) | VoiceEvent::SourceStatus(_) => {}
        }));

        let engine = MockEngine::new(Arc::clone(&store));
        engine.start_preset(MockPreset::Preset5).unwrap();

        // Manual join (5 -> 6 members).
        engine
            .trigger_action(MockAction::MemberJoin {
                member_id: Some("mock:1:9001".to_string()),
                nickname: Some("TempGuest".to_string()),
            })
            .unwrap();

        // Leave all 6 members one by one; the 6th leave transitions has_valid_data true -> false.
        for _ in 0..6 {
            engine
                .trigger_action(MockAction::MemberLeave { member_id: None })
                .unwrap();
        }
        assert!(store.snapshot().unwrap().members.is_empty());

        // Rapid join / leave burst from empty Ready session.
        for index in 0..4 {
            let member_id = format!("mock:1:91{index}");
            engine
                .trigger_action(MockAction::MemberJoin {
                    member_id: Some(member_id.clone()),
                    nickname: Some(format!("Burst{index}")),
                })
                .unwrap();
            engine
                .trigger_action(MockAction::MemberLeave {
                    member_id: Some(member_id),
                })
                .unwrap();
        }

        // Re-join once and stop.
        engine
            .trigger_action(MockAction::MemberJoin {
                member_id: Some("mock:1:9200".to_string()),
                nickname: Some("FinalGuest".to_string()),
            })
            .unwrap();
        engine.stop().unwrap();

        let transitions = validity_history.lock().unwrap().1.clone();
        let deltas = delta_flags.lock().unwrap().clone();
        let _ = done_tx.send((transitions, deltas));
    });

    let (transitions, deltas) = done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("Mock 手动成员进出在同步内联发布回调下发生死锁或超时");
    assert_eq!(
        transitions,
        vec![
            true,  // Preset5 Ready (5 members)
            false, // 6th MemberLeave (1 -> 0)
            true, false, // Burst 0 join -> leave
            true, false, // Burst 1 join -> leave
            true, false, // Burst 2 join -> leave
            true, false, // Burst 3 join -> leave
            true,  // FinalGuest join (0 -> 1)
            false, // stop() Invalidated
        ]
    );
    assert_eq!(
        deltas,
        vec![
            (VoiceDeltaKind::MemberJoined, true),
            (VoiceDeltaKind::MemberLeft, true),
            (VoiceDeltaKind::MemberLeft, true),
            (VoiceDeltaKind::MemberLeft, true),
            (VoiceDeltaKind::MemberLeft, true),
            (VoiceDeltaKind::MemberLeft, true),
            (VoiceDeltaKind::MemberLeft, false),
            (VoiceDeltaKind::MemberJoined, true),
            (VoiceDeltaKind::MemberLeft, false),
            (VoiceDeltaKind::MemberJoined, true),
            (VoiceDeltaKind::MemberLeft, false),
            (VoiceDeltaKind::MemberJoined, true),
            (VoiceDeltaKind::MemberLeft, false),
            (VoiceDeltaKind::MemberJoined, true),
            (VoiceDeltaKind::MemberLeft, false),
            (VoiceDeltaKind::MemberJoined, true),
        ]
    );
}

#[test]
fn stop_is_idempotent_and_non_blocking_when_called_repeatedly() {
    let (store, events) = recorded_store();
    let engine = MockEngine::new(Arc::clone(&store));

    // Stopping a never-started engine multiple times is a safe no-op.
    for _ in 0..2 {
        let state = engine.stop().unwrap();
        assert!(!state.enabled);
        assert!(!state.script_running);
        assert!(!state.random_running);
    }
    assert!(events.lock().unwrap().is_empty());

    // Start a background script, then stop repeatedly.
    engine.run_script(MockScriptId::S01RapidInterrupt).unwrap();
    let started = Instant::now();
    let first = engine.stop().unwrap();
    assert!(!first.enabled);
    assert!(!first.script_running);
    let event_count_after_first = events.lock().unwrap().len();

    let second = engine.stop().unwrap();
    let third = engine.stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(second, first);
    assert_eq!(third, first);
    assert_eq!(events.lock().unwrap().len(), event_count_after_first);
}

#[test]
fn dropping_mock_engine_wakes_and_joins_running_background_threads_promptly() {
    // Case 1: running fixed script.
    let (script_store, script_events) = recorded_store();
    let script_engine = MockEngine::new(Arc::clone(&script_store));
    let running = script_engine
        .run_script(MockScriptId::S02FullTalkingPriority)
        .unwrap();
    assert!(running.script_running);

    let drop_started = Instant::now();
    drop(script_engine);
    assert!(
        drop_started.elapsed() < Duration::from_secs(1),
        "Drop 运行中的剧本 MockEngine 应立即唤醒并 join 后台线程"
    );
    let count_after_drop = script_events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        script_events.lock().unwrap().len(),
        count_after_drop,
        "Drop 后不应再有孤儿剧本线程向 store 推送事件"
    );

    // Case 2: infinite random simulator loop.
    let (random_store, random_events) = recorded_store();
    let random_engine = MockEngine::new(Arc::clone(&random_store));
    let random_state = random_engine.start_random(Some(99)).unwrap();
    assert!(random_state.random_running);

    let drop_started = Instant::now();
    drop(random_engine);
    assert!(
        drop_started.elapsed() < Duration::from_secs(1),
        "Drop 运行中的随机模拟 MockEngine 应立即唤醒并 join 后台线程"
    );
    let count_after_drop = random_events.lock().unwrap().len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        random_events.lock().unwrap().len(),
        count_after_drop,
        "Drop 后不应再有孤儿随机线程向 store 推送事件"
    );
}

#[test]
fn p207_stale_task_generation_completion_is_ignored_on_switch_and_stop() {
    let (store, _events) = recorded_store();
    let (tx, rx) = mpsc::channel();
    let engine = MockEngine::with_state_callback(Arc::clone(&store), move |state| {
        let _ = tx.send(state);
    });

    // 启动第一个剧本任务，记录其 task_generation。
    let first = engine.run_script(MockScriptId::S01RapidInterrupt).unwrap();
    assert!(first.script_running);
    let gen_first = engine.current_task_generation();

    // 切换至随机任务，分配全新 task_generation。
    let second = engine.start_random(Some(123)).unwrap();
    assert!(second.random_running);
    let gen_second = engine.current_task_generation();
    assert!(gen_second > gen_first);

    // 模拟旧剧本任务的过期自然结束回调迟到：不得清除当前运行中的随机任务，也不得发送过期通知。
    engine.simulate_finish_task(gen_first, super::engine::TaskKind::Script);
    assert!(engine.state().unwrap().random_running);
    assert!(
        rx.try_recv().is_err(),
        "过期 task_generation 回调不得触发状态通知"
    );

    // 切换预设后，旧随机任务的过期完成回调同样必须被忽略。
    let preset = engine.start_preset(MockPreset::Preset5).unwrap();
    assert!(preset.enabled);
    assert!(!preset.random_running);
    let gen_preset = engine.current_task_generation();
    assert!(gen_preset > gen_second);
    engine.simulate_finish_task(gen_second, super::engine::TaskKind::Random);
    assert!(rx.try_recv().is_err());

    // 停止后再次重放任意旧代号回调同样被忽略。
    let stopped = engine.stop().unwrap();
    assert!(!stopped.enabled);
    engine.simulate_finish_task(gen_first, super::engine::TaskKind::Script);
    engine.simulate_finish_task(gen_second, super::engine::TaskKind::Random);
    engine.simulate_finish_task(gen_preset, super::engine::TaskKind::Script);
    assert!(rx.try_recv().is_err());
}
