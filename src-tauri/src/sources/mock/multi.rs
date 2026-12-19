use crate::{
    domain::{
        ConnectionKey, ConnectionSource, DecimalId, DecimalU64, MicEvidence, MultiServerLayout,
        SyncState, TalkStatus,
    },
    sources::coordinator::SourceCoordinator,
    voice::{ActivityDelivery, ConnectionChange, ConnectionSnapshotInput, MemberChange},
};

use super::{
    engine::MockError,
    scripts::{build_members, MockScriptId},
};

pub(super) struct Scenario {
    servers: Vec<Server>,
    pub steps: Vec<(u64, Action)>,
    layout: MultiServerLayout,
}

#[derive(Clone, Copy)]
struct Server {
    name: &'static str,
    members: usize,
}

impl Server {
    fn snapshot(self, now: u64) -> ConnectionSnapshotInput {
        let mut members = build_members(self.members);
        // Same adapter-local client IDs on every server, with distinct nicknames.
        for member in &mut members {
            member.nickname = format!("{} / {}", self.name, member.nickname);
        }
        ConnectionSnapshotInput {
            in_server: true,
            server_name: Some(self.name.to_owned()),
            self_client_id: Some(DecimalU64(1001)),
            channel_id: Some(DecimalU64(1)),
            channel_name: Some("模拟频道".to_owned()),
            sync_state: SyncState::Ready,
            members,
            mic_evidence: MicEvidence::Medium,
            timestamp_ms: now,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Talk {
        group: usize,
        count: usize,
        talking: bool,
    },
    Disconnect(usize),
    Reconnect(usize),
    Churn {
        group: usize,
        guest: u64,
        join: bool,
    },
    Tick,
}

pub(super) fn definition(id: MockScriptId) -> Option<Scenario> {
    use Action::*;
    use MockScriptId::*;

    let (server_count, member_count, max_servers, max_per_group, max_total, steps) = match id {
        M01 => (3, 5, 3, 5, 15, vec![]),
        M02 => (
            3,
            10,
            3,
            5,
            15,
            vec![
                (
                    800,
                    Talk {
                        group: 0,
                        count: 10,
                        talking: true,
                    },
                ),
                (
                    800,
                    Talk {
                        group: 1,
                        count: 10,
                        talking: true,
                    },
                ),
                (
                    800,
                    Talk {
                        group: 2,
                        count: 10,
                        talking: true,
                    },
                ),
                (
                    3500,
                    Talk {
                        group: 0,
                        count: 10,
                        talking: false,
                    },
                ),
            ],
        ),
        M03 => (
            2,
            5,
            2,
            5,
            10,
            vec![
                (
                    800,
                    Talk {
                        group: 0,
                        count: 1,
                        talking: true,
                    },
                ),
                (
                    1800,
                    Talk {
                        group: 1,
                        count: 1,
                        talking: true,
                    },
                ),
                (
                    2200,
                    Talk {
                        group: 0,
                        count: 1,
                        talking: false,
                    },
                ),
            ],
        ),
        M04 => (
            3,
            5,
            3,
            5,
            15,
            vec![(1000, Disconnect(1)), (3000, Reconnect(1))],
        ),
        M05 => (5, 10, 5, 10, 20, vec![]),
        M06 => (
            3,
            5,
            3,
            5,
            15,
            (0..12)
                .flat_map(|index| {
                    let group = index % 3;
                    let guest = 2001 + index as u64;
                    let time = 1000 + index as u64 * 20;
                    [
                        (
                            time,
                            Churn {
                                group,
                                guest,
                                join: true,
                            },
                        ),
                        (
                            time + 10,
                            Churn {
                                group,
                                guest,
                                join: false,
                            },
                        ),
                    ]
                })
                .collect(),
        ),
        M07 => (
            4,
            5,
            3,
            5,
            15,
            vec![
                (
                    1000,
                    Talk {
                        group: 3,
                        count: 1,
                        talking: true,
                    },
                ),
                (10_000, Tick),
            ],
        ),
        M08 => (
            3,
            5,
            3,
            5,
            15,
            vec![(1000, Disconnect(0)), (4200, Reconnect(0))],
        ),
        _ => return None,
    };
    let names = [
        "TS6 主服",
        "TS6 副服",
        "TS3 联动服",
        "TS3 候补服",
        "TS6 测试服",
    ];
    Some(Scenario {
        servers: names[..server_count]
            .iter()
            .map(|name| Server {
                name: if id == M08 { "同名服务器" } else { name },
                members: member_count,
            })
            .collect(),
        steps,
        layout: MultiServerLayout {
            enabled: true,
            max_visible_servers: max_servers,
            max_visible_users_per_group: max_per_group,
            max_visible_users_total: max_total,
        },
    })
}

impl Scenario {
    pub fn start(
        &self,
        coordinator: &SourceCoordinator,
        now: u64,
    ) -> Result<(DecimalId, Vec<ConnectionKey>), MockError> {
        let inputs = self
            .servers
            .iter()
            .map(|server| server.snapshot(now))
            .collect();
        let (session, groups) =
            coordinator.activate_multi_mock(self.layout.clone(), inputs, now)?;
        Ok((session, groups.into_iter().map(|group| group.key).collect()))
    }

    pub fn apply(
        &self,
        coordinator: &SourceCoordinator,
        keys: &mut [ConnectionKey],
        action: Action,
        now: u64,
    ) -> Result<(), MockError> {
        let store = coordinator.store();
        match action {
            Action::Talk {
                group,
                count,
                talking,
            } => {
                let baseline = store
                    .connection_baseline(&keys[group])?
                    .ok_or(MockError::SessionLost)?;
                let mut cursor = baseline.cursor();
                for mut member in baseline.snapshot.members.into_iter().take(count) {
                    member.talk_status = if talking {
                        TalkStatus::Talking
                    } else {
                        TalkStatus::Silent
                    };
                    member.talk_started_at_ms = talking.then_some(now);
                    member.last_talk_ended_at_ms = (!talking).then_some(now);
                    if let Some(commit) = store.apply_connection_delta(
                        &keys[group],
                        cursor,
                        ConnectionChange::Member(MemberChange::Upsert {
                            member,
                            reason: "mock_talk".to_owned(),
                        }),
                        now,
                        ActivityDelivery::Immediate,
                    )? {
                        cursor = commit.cursor;
                    }
                }
            }
            Action::Disconnect(group) => {
                let baseline = store
                    .connection_baseline(&keys[group])?
                    .ok_or(MockError::SessionLost)?;
                store.disconnect_voice_connection(&keys[group], baseline.cursor(), now)?;
            }
            Action::Reconnect(group) => {
                coordinator.arbitrate_if_due(now)?;
                let snapshot = self.servers[group].snapshot(now);
                keys[group] = store.open_connection(ConnectionSource::Mock, snapshot)?.key;
            }
            Action::Churn { group, guest, join } => {
                let baseline = store
                    .connection_baseline(&keys[group])?
                    .ok_or(MockError::SessionLost)?;
                let member_id = format!("mock:{}:{guest}", keys[group].connection_id);
                let change = if join {
                    let mut member = build_members(1).remove(0);
                    member.is_self = false;
                    member.id = member_id;
                    member.nickname = format!("访客 {guest}");
                    MemberChange::Upsert {
                        member,
                        reason: "mock_join".to_owned(),
                    }
                } else {
                    MemberChange::Remove {
                        member_id,
                        reason: "mock_leave".to_owned(),
                    }
                };
                store.apply_connection_delta(
                    &keys[group],
                    baseline.cursor(),
                    ConnectionChange::Member(change),
                    now,
                    ActivityDelivery::Immediate,
                )?;
            }
            Action::Tick => {
                coordinator.arbitrate_if_due(now)?;
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    };

    use crate::{
        domain::{DataSourceKind, DataSourceMode, VoiceCollectionLayout, VoiceCollectionSnapshot},
        sources::{mock::MockEngine, status::PreferredSource},
        voice::{CollectionVoiceEvent, VoiceStateStore},
    };

    use super::*;

    type ActivityLog = Arc<Mutex<Vec<serde_json::Value>>>;

    fn setup() -> (Arc<SourceCoordinator>, Arc<AtomicU64>, ActivityLog) {
        let activities = ActivityLog::default();
        let sink = Arc::clone(&activities);
        let store = Arc::new(VoiceStateStore::with_collection_publisher(
            |_| {},
            move |event| {
                if let CollectionVoiceEvent::Activity(activity) = event {
                    sink.lock()
                        .unwrap()
                        .push(serde_json::to_value(activity).unwrap());
                }
            },
        ));
        let time = Arc::new(AtomicU64::new(1000));
        let clock = Arc::clone(&time);
        let coordinator = Arc::new(
            SourceCoordinator::new(store)
                .with_clock(Arc::new(move || clock.load(Ordering::Relaxed))),
        );
        coordinator
            .apply_voice_config(
                DataSourceMode::Auto,
                PreferredSource::Ts6,
                VoiceCollectionLayout {
                    multi_server: MultiServerLayout {
                        enabled: true,
                        ..MultiServerLayout::default()
                    },
                    ..VoiceCollectionLayout::default()
                },
            )
            .unwrap();
        (coordinator, time, activities)
    }

    fn replay(id: MockScriptId) -> (Vec<VoiceCollectionSnapshot>, Vec<serde_json::Value>) {
        let (coordinator, clock, activities) = setup();
        let scenario = definition(id).unwrap();
        let (_, mut keys) = scenario.start(&coordinator, 1000).unwrap();
        let store = coordinator.store();
        let mut snapshots = vec![store.collection_snapshot().unwrap()];
        for &(offset, action) in &scenario.steps {
            let time = 1000 + offset;
            clock.store(time, Ordering::Relaxed);
            scenario
                .apply(&coordinator, &mut keys, action, time)
                .unwrap();
            snapshots.push(store.collection_snapshot().unwrap());
        }
        let activity_log = activities.lock().unwrap().clone();
        (snapshots, activity_log)
    }

    #[test]
    fn multi_mock_scripts_are_deterministic_and_exercise_their_boundaries() {
        for id in MockScriptId::MULTI {
            let trace = replay(id);
            assert_eq!(trace, replay(id), "{id:?}");
            let (snapshots, activities) = trace;
            let first = &snapshots[0];
            let last = snapshots.last().unwrap();
            match id {
                MockScriptId::M01 => {
                    assert_eq!(first.groups.len(), 3);
                    assert_eq!(
                        first
                            .groups
                            .iter()
                            .filter(|group| group
                                .snapshot
                                .server_name
                                .as_deref()
                                .unwrap()
                                .starts_with("TS6"))
                            .count(),
                        2
                    );
                    assert!(first.groups[2]
                        .snapshot
                        .server_name
                        .as_deref()
                        .unwrap()
                        .starts_with("TS3"));
                }
                MockScriptId::M02 => {
                    assert!(snapshots[3].groups.iter().all(|group| group
                        .snapshot
                        .members
                        .iter()
                        .all(|member| member.talk_status == TalkStatus::Talking)));
                }
                MockScriptId::M03 => {
                    let a = &last.groups[0].snapshot.members[0];
                    let b = &last.groups[1].snapshot.members[0];
                    assert_ne!(a.id, b.id);
                    assert_eq!(a.id.rsplit(':').next(), b.id.rsplit(':').next());
                    assert_eq!(
                        (a.talk_status, b.talk_status),
                        (TalkStatus::Silent, TalkStatus::Talking)
                    );
                }
                MockScriptId::M04 => {
                    assert_eq!(snapshots[1].groups.len(), 3);
                    let placeholder = &snapshots[1].groups[1];
                    assert_eq!(placeholder.key, first.groups[1].key);
                    assert!(placeholder.reconnecting && placeholder.snapshot.members.is_empty());
                    assert_eq!(last.groups.len(), 3);
                    assert!(last.groups.iter().all(|group| !group.reconnecting));
                    assert_eq!(last.groups[0], first.groups[0]);
                    assert_eq!(last.groups[1], first.groups[2]);
                    assert_ne!(last.groups[2].key, placeholder.key);
                }
                MockScriptId::M05 => {
                    assert_eq!(first.groups.len(), 5);
                    assert!(first
                        .groups
                        .iter()
                        .all(|group| group.snapshot.members.len() == 10));
                    assert_eq!(first.layout.multi_server.max_visible_users_total, 20);
                }
                MockScriptId::M06 => {
                    assert_eq!(activities.len(), 24);
                    for group in &first.groups {
                        let events: Vec<_> = activities
                            .iter()
                            .filter(|event| {
                                event["key"] == serde_json::to_value(&group.key).unwrap()
                            })
                            .collect();
                        assert_eq!(events.len(), 8);
                        assert!(
                            events[7]["timestampMs"].as_u64().unwrap()
                                - events[0]["timestampMs"].as_u64().unwrap()
                                < 500
                        );
                    }
                }
                MockScriptId::M07 => {
                    assert_eq!(first.ordered_keys(), snapshots[1].ordered_keys());
                    assert_eq!(first.groups.len(), 3);
                    assert_eq!(first.layout.overflow_server_count, 1);
                    assert_ne!(first.ordered_keys(), last.ordered_keys());
                    assert_eq!(last.groups.len(), 3);
                    assert_eq!(last.layout.overflow_server_count, 1);
                    assert!(!first.ordered_keys().contains(&last.groups[2].key));
                }
                MockScriptId::M08 => {
                    assert!(last
                        .groups
                        .iter()
                        .all(|group| group.snapshot.server_name.as_deref() == Some("同名服务器")));
                    assert_eq!(last.groups[0].key, first.groups[1].key);
                    assert_eq!(last.groups[1].key, first.groups[2].key);
                    assert!(last.groups[2].key.connection_id > first.groups[2].key.connection_id);
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn cancellation_and_exit_restore_real_collection_and_remove_mock_lifetimes() {
        let (coordinator, _, activities) = setup();
        let store = coordinator.store();
        let real = store
            .open_connection(
                ConnectionSource::Ts6,
                Server {
                    name: "真实源测试",
                    members: 1,
                }
                .snapshot(1000),
            )
            .unwrap();
        let real_view = store.collection_snapshot().unwrap();
        let engine = MockEngine::with_coordinator(coordinator);
        assert!(engine.run_script(MockScriptId::M07).unwrap().script_running);
        let first = store.collection_snapshot().unwrap();
        assert_eq!(
            store.source_status().unwrap().active_sources,
            vec![DataSourceKind::Mock]
        );
        assert!(engine.run_script(MockScriptId::M06).unwrap().script_running);
        assert!(first
            .ordered_keys()
            .iter()
            .all(|key| store.connection_baseline(key).unwrap().is_none()));

        let reset = engine
            .trigger_action(crate::sources::mock::MockAction::Reset)
            .unwrap();
        assert!(!reset.enabled && !reset.script_running);
        let restored = store.collection_snapshot().unwrap();
        assert_eq!(restored.groups, vec![real]);
        assert_eq!(restored.layout, real_view.layout);
        assert_eq!(
            store.source_status().unwrap().active_sources,
            vec![DataSourceKind::Ts6]
        );
        assert_eq!(store.voice_connections().unwrap().connections.len(), 1);
        assert!(activities.lock().unwrap().is_empty());

        assert!(engine.run_script(MockScriptId::M04).unwrap().script_running);
        drop(engine);
        assert_eq!(
            store.collection_snapshot().unwrap().groups,
            real_view.groups
        );
        assert_eq!(store.voice_connections().unwrap().connections.len(), 1);
        assert!(!store.source_status().unwrap().mock_enabled);
    }
}
