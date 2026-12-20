use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::{timeout, Instant},
};

use crate::{
    domain::{
        BridgeProtocolVersion, ConnectionSource, DataSourceMode, DecimalU64,
        MicEvidence as DomainMic, SyncState as DomainSync, VoiceCollectionLayout,
    },
    security::BridgeSecret,
    sources::{coordinator::SourceCoordinator, status::PreferredSource},
    voice::{CollectionVoiceEvent, ConnectionSnapshotInput, VoiceStateStore},
};

use super::{
    protocol::{
        self as wire,
        v2::{
            self, BatchHeader, BridgeFrame, ConnectionData, ConnectionFrame, ConnectionHeader,
            InvalidationReason, MicEvidence, ReceivedFrame, ResyncScope, ScopedReason, V2Message,
            Version,
        },
        Auth, AuthErrorCode, DeltaKind, DeltaPayload, Hello, MemberPatch, Message, Ping,
        SnapshotMember, SnapshotPayload, TalkStatus,
    },
    runtime::Ts3Runtime,
    session::{SessionOutcome, V2Change},
    v2_session::V2Session,
    BridgeEvent, BridgeServer, BridgeServerConfig,
};

const SECRET: [u8; 32] = [0x46; 32];
const SESSION: &str = "test-session";

fn payload(id: u64, revision: u64) -> SnapshotPayload {
    SnapshotPayload {
        connection_id: id,
        self_client_id: 1,
        sync_state: wire::SyncState::Ready,
        revision,
        server_name: Some(format!("Server {id}")),
        channel_id: 9,
        channel_name: None,
        updated_at_ms: 1_000,
        members: vec![SnapshotMember {
            client_id: 1,
            nickname: format!("Self {id}"),
            is_self: true,
            talk_status: TalkStatus::Silent,
            input_muted: false,
            output_muted: false,
            input_hardware_disabled: false,
            away: false,
            is_recording: false,
            priority_speaker: false,
            talk_started_at_ms: None,
            last_talk_ended_at_ms: None,
            avatar_cache_hint: None,
        }],
    }
}

fn delta() -> ConnectionData {
    ConnectionData::Delta(DeltaPayload {
        kind: DeltaKind::MemberUpdate,
        client_id: 1,
        timestamp_ms: 1_100,
        talk_status: None,
        properties: Some(MemberPatch {
            nickname: Some("updated".into()),
            ..MemberPatch::default()
        }),
        member: None,
        reason: None,
    })
}

fn v2(message: V2Message) -> ReceivedFrame {
    ReceivedFrame::Frame(BridgeFrame::V2(message))
}

struct Frames {
    session: String,
    seq: u64,
    batch_id: u64,
    in_batch: bool,
}

impl Frames {
    fn new(session: &str) -> Self {
        Self {
            session: session.into(),
            seq: 0,
            batch_id: 0,
            in_batch: false,
        }
    }

    fn batch(&mut self) -> BatchHeader {
        self.seq += 1;
        BatchHeader {
            bridge_session_id: self.session.clone(),
            seq: self.seq,
            batch_id: self.batch_id,
        }
    }

    fn begin(&mut self, ids: &[u64]) -> ReceivedFrame {
        self.batch_id += 1;
        self.in_batch = true;
        v2(V2Message::SyncBegin {
            header: self.batch(),
            connection_ids: ids.to_vec(),
        })
    }

    fn end(&mut self) -> ReceivedFrame {
        self.in_batch = false;
        v2(V2Message::SyncEnd(self.batch()))
    }

    fn frame(&mut self, connection_id: u64, revision: u64, data: ConnectionData) -> ReceivedFrame {
        self.seq += 1;
        v2(V2Message::Connection(ConnectionFrame {
            header: ConnectionHeader {
                bridge_session_id: self.session.clone(),
                connection_id,
                revision,
                voice_session_id: 1,
                seq: self.seq,
                batch_id: self.in_batch.then_some(self.batch_id),
            },
            data,
        }))
    }

    fn ready(&mut self, id: u64, revision: u64) -> ReceivedFrame {
        self.frame(
            id,
            revision,
            ConnectionData::Snapshot(payload(id, revision)),
        )
    }
}

fn scopes(outcome: &SessionOutcome) -> Vec<ResyncScope> {
    outcome
        .scoped_responses
        .iter()
        .map(|frame| {
            let V2Message::Resync { scope, .. } = frame else {
                panic!("expected resync")
            };
            *scope
        })
        .collect()
}

fn install_pair() -> (V2Session, Frames, Instant) {
    let now = Instant::now();
    let mut session = V2Session::new(SESSION.into());
    session.start(now);
    let mut frames = Frames::new(SESSION);
    for frame in [
        frames.begin(&[1, 2]),
        frames.ready(1, 1),
        frames.ready(2, 1),
        frames.end(),
    ] {
        assert!(!session.receive(frame, now).close);
    }
    (session, frames, now)
}

#[test]
fn silent_handler_escalates_at_17_seconds_while_other_handler_keeps_advancing() {
    for result in ["recover", "invalid_target", "no_batch", "incomplete_batch"] {
        let (mut session, mut frames, now) = install_pair();
        let local = ResyncScope::Connection {
            connection_id: 1,
            reason: ScopedReason::BaseMismatch,
        };
        let trigger = session.receive(frames.frame(1, 2, delta()), now);
        assert_eq!(scopes(&trigger), vec![local]);
        for second in 1..=17 {
            let at = now + Duration::from_secs(second);
            let active = session.receive(frames.frame(2, 1, delta()), at);
            assert!(!active.close);
            assert!(active.events.iter().any(|event| matches!(
                event,
                BridgeEvent::V2Delta {
                    connection_id: 2,
                    ..
                }
            )));
            let expected = match second {
                6 | 12 => vec![local],
                17 => vec![ResyncScope::All],
                _ => vec![],
            };
            assert_eq!(scopes(&active), expected, "t={second}s");
            assert_eq!(
                session
                    .receive(
                        v2(V2Message::Control(Message::Ping(Ping { ts_ms: second }))),
                        at
                    )
                    .responses
                    .len(),
                1
            );
        }
        let at = now + Duration::from_secs(18);
        if result == "no_batch" {
            assert!(
                !session
                    .receive(frames.frame(2, 1, delta()), now + Duration::from_secs(46))
                    .close
            );
            assert!(
                session
                    .receive(frames.frame(2, 1, delta()), now + Duration::from_secs(47))
                    .close
            );
            continue;
        }
        assert!(!session.receive(frames.begin(&[1, 2]), at).close);
        assert!(!session.receive(frames.ready(2, 2), at).close);
        if result == "incomplete_batch" {
            assert!(!session.tick(now + Duration::from_secs(46)).close);
            assert!(session.tick(now + Duration::from_secs(47)).close);
            continue;
        }
        let mut target = payload(1, 2);
        if result == "invalid_target" {
            target.members.clear();
        }
        assert!(
            !session
                .receive(frames.frame(1, 2, ConnectionData::Snapshot(target)), at)
                .close
        );
        let commit = session.receive(frames.end(), at);
        assert_eq!(commit.close, result == "invalid_target");
        if result == "recover" {
            assert_eq!(commit.events.len(), 1);
            assert_eq!(session.deadline(), None);
            assert!(!session.receive(frames.frame(1, 2, delta()), at).close);
        }
    }
}

#[test]
fn fragment_clock_is_independent_and_timeout_drains_old_fragments() {
    let (mut session, mut frames, now) = install_pair();
    let initiated = session.receive(frames.frame(1, 2, delta()), now);
    assert_eq!(scopes(&initiated).len(), 1);
    let start = now + Duration::from_secs(4);
    let fragment = |chunk_index| ConnectionData::SnapshotChunk {
        chunk_index,
        total_chunks: 3,
        data: "{}".into(),
    };
    assert!(
        !session
            .receive(frames.frame(1, 2, fragment(0)), start)
            .close
    );
    let deadline = start + Duration::from_secs(5);
    assert_eq!(session.deadline(), Some(deadline));
    assert!(
        !session
            .receive(
                frames.frame(1, 2, fragment(1)),
                deadline - Duration::from_millis(1)
            )
            .close
    );
    assert_eq!(session.deadline(), Some(deadline));
    assert!(scopes(&session.tick(deadline)).is_empty());
    let drained = session.receive(frames.frame(1, 2, fragment(2)), deadline);
    assert!(scopes(&drained).is_empty() && !drained.close);
    assert_eq!(
        scopes(&session.tick(deadline + Duration::from_secs(1))),
        vec![ResyncScope::Connection {
            connection_id: 1,
            reason: ScopedReason::ChunkTimeout
        }]
    );
    assert!(
        !session
            .receive(frames.ready(1, 3), deadline + Duration::from_secs(1))
            .close
    );
    assert_eq!(session.deadline(), None);
}

#[test]
fn failed_batch_baseline_consumes_hints_without_mutating_the_other_handler() {
    let (mut session, mut frames, now) = install_pair();
    assert!(!session.receive(frames.begin(&[1, 2]), now).close);
    assert!(!session.receive(frames.ready(2, 2), now).close);
    for data in [
        ConnectionData::Mic(MicEvidence::High),
        ConnectionData::Focus(true),
    ] {
        assert!(session
            .receive(frames.frame(2, 2, data), now)
            .events
            .is_empty());
    }
    let ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Connection(frame))) = frames.ready(1, 2)
    else {
        unreachable!()
    };
    let invalid = ReceivedFrame::InvalidConnectionData {
        header: frame.header,
        kind: v2::ConnectionKind::Snapshot,
        chunk_position: None,
        error: wire::ProtocolError::InvalidSnapshot,
    };
    assert!(scopes(&session.receive(invalid, now)).is_empty());
    for data in [
        ConnectionData::Mic(MicEvidence::High),
        ConnectionData::Focus(true),
    ] {
        let discard = session.receive(frames.frame(1, 2, data), now);
        assert!(!discard.close && discard.events.is_empty() && scopes(&discard).is_empty());
    }
    let commit = session.receive(frames.end(), now);
    assert!(!commit.close);
    assert_eq!(scopes(&commit).len(), 1);
    let [BridgeEvent::V2Update { update, .. }] = commit.events.as_slice() else {
        panic!("one commit")
    };
    assert_eq!(update.focus, Some(Some(2)));
    assert!(matches!(
        update.changes[0],
        (1, V2Change::Unavailable(true))
    ));
    assert!(matches!(
        update.changes[1],
        (2, V2Change::Ready(_, _, MicEvidence::High))
    ));
}

#[test]
fn failed_batch_preserves_local_retry_floor() {
    let (mut session, mut frames, now) = install_pair();
    assert_eq!(
        scopes(&session.receive(frames.frame(1, 2, delta()), now)).len(),
        1
    );
    let timed_out = now + Duration::from_secs(5);
    assert!(scopes(&session.tick(timed_out)).is_empty());
    assert_eq!(
        scopes(&session.request_full_sync(timed_out)),
        vec![ResyncScope::All]
    );
    assert!(!session.receive(frames.begin(&[1, 2]), timed_out).close);
    let ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Connection(frame))) = frames.ready(1, 2)
    else {
        unreachable!()
    };
    let invalid = ReceivedFrame::InvalidConnectionData {
        header: frame.header,
        kind: v2::ConnectionKind::Snapshot,
        chunk_position: None,
        error: wire::ProtocolError::InvalidSnapshot,
    };
    assert!(!session.receive(invalid, timed_out).close);
    assert!(!session.receive(frames.ready(2, 2), timed_out).close);
    assert!(scopes(&session.receive(frames.end(), timed_out)).is_empty());
    assert!(scopes(&session.tick(timed_out + Duration::from_millis(999))).is_empty());
    assert_eq!(
        scopes(&session.tick(timed_out + Duration::from_secs(1))).len(),
        1
    );
}

#[test]
fn recovery_ends_on_invalidation_removal_and_batch_coverage() {
    for terminal in ["invalidate", "remove", "batch", "replacement"] {
        let (mut session, mut frames, now) = install_pair();
        assert_eq!(
            scopes(&session.receive(frames.frame(1, 2, delta()), now)).len(),
            1
        );
        let completed = match terminal {
            "invalidate" => session.receive(
                frames.frame(
                    1,
                    2,
                    ConnectionData::Invalidated(InvalidationReason::Syncing),
                ),
                now,
            ),
            "remove" => session.receive(frames.frame(1, 1, ConnectionData::Removed), now),
            "replacement" => session.receive(frames.ready(1, 2), now),
            _ => {
                assert!(!session.receive(frames.begin(&[1, 2]), now).close);
                assert!(!session.tick(now + Duration::from_secs(6)).close);
                assert!(
                    !session
                        .receive(frames.ready(1, 2), now + Duration::from_secs(6))
                        .close
                );
                assert!(
                    !session
                        .receive(frames.ready(2, 2), now + Duration::from_secs(6))
                        .close
                );
                session.receive(frames.end(), now + Duration::from_secs(6))
            }
        };
        assert!(!completed.close);
        assert_eq!(session.deadline(), None);
        assert!(scopes(&session.tick(now + Duration::from_secs(20))).is_empty());
        if terminal == "remove" {
            assert!(session.receive(frames.ready(1, 8), now).events.is_empty());
        }
    }
}

#[test]
fn batch_membership_removal_and_empty_list_are_authoritative() {
    let (mut session, mut frames, now) = install_pair();
    assert!(!session.receive(frames.begin(&[1, 2]), now).close);
    assert!(session.receive(frames.ready(1, 2), now).events.is_empty());
    assert_eq!(
        session
            .receive(frames.frame(1, 2, ConnectionData::Removed), now)
            .events
            .len(),
        1
    );
    assert!(session.receive(frames.ready(2, 2), now).events.is_empty());
    let commit = session.receive(frames.end(), now);
    assert!(!commit.close);
    assert!(!session.receive(frames.ready(3, 1), now).close);
    assert!(!session.receive(frames.begin(&[]), now).close);
    let empty = session.receive(frames.end(), now);
    let [BridgeEvent::V2Update { update, .. }] = empty.events.as_slice() else {
        panic!("one commit")
    };
    assert_eq!(
        update.changes,
        vec![(2, V2Change::Removed), (3, V2Change::Removed)]
    );
    for id in [1, 2, 3] {
        let late = session.receive(frames.ready(id, 3), now);
        assert!(!late.close && late.events.is_empty());
    }
    assert!(!session.receive(frames.begin(&[4]), now).close);
    assert!(session.receive(frames.end(), now).close);
}

struct Harness {
    server: BridgeServer,
    store: Arc<VoiceStateStore>,
    coordinator: Arc<SourceCoordinator>,
    collections: Arc<Mutex<Vec<(usize, usize)>>>,
}

impl Harness {
    fn new() -> Self {
        Self::with_avatars(Arc::default())
    }

    fn with_avatars(avatars: Arc<crate::avatar::AvatarService>) -> Self {
        let collections = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&collections);
        let store = Arc::new(VoiceStateStore::with_collection_publisher(
            |_| {},
            move |event| {
                if let CollectionVoiceEvent::Collection { event, .. } = event {
                    observed
                        .lock()
                        .unwrap()
                        .push((event.added_groups.len(), event.updated_groups.len()));
                }
            },
        ));
        let coordinator = Arc::new(SourceCoordinator::new(Arc::clone(&store)));
        let mut layout = VoiceCollectionLayout::default();
        layout.multi_server.enabled = true;
        layout.multi_server.max_visible_servers = 5;
        coordinator
            .apply_voice_config(DataSourceMode::Auto, PreferredSource::Ts6, layout)
            .unwrap();
        let runtime = Mutex::new(Ts3Runtime::new(Arc::clone(&coordinator), avatars));
        runtime
            .lock()
            .unwrap()
            .consume(BridgeEvent::Listening { port: 0 });
        let server = BridgeServer::spawn(
            BridgeServerConfig::new(0, Arc::new(BridgeSecret::from_bytes(SECRET))),
            move |event| runtime.lock().unwrap().consume(event),
        )
        .unwrap();
        Self {
            server,
            store,
            coordinator,
            collections,
        }
    }

    async fn wait(&self, predicate: impl Fn() -> bool) {
        timeout(Duration::from_secs(3), async {
            while !predicate() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("expected runtime state");
    }

    async fn ready(&self, amount: u64) {
        self.wait(|| {
            self.store
                .source_status()
                .unwrap()
                .ts3
                .ready_connection_count
                == amount
        })
        .await;
    }

    fn add_ts6_pair(&self) -> Vec<crate::domain::VoiceCollectionGroup> {
        (1..=2)
            .map(|id| {
                self.store
                    .open_connection(
                        ConnectionSource::Ts6,
                        ConnectionSnapshotInput {
                            in_server: true,
                            sync_state: DomainSync::Ready,
                            server_name: Some(format!("TS6 {id}")),
                            channel_id: Some(DecimalU64(9)),
                            ..ConnectionSnapshotInput::default()
                        },
                    )
                    .unwrap()
            })
            .collect()
    }
}

struct Peer {
    io: BufReader<TcpStream>,
    version: Version,
}

impl Peer {
    async fn connect(server: &BridgeServer, version: Version) -> Self {
        Self {
            io: BufReader::new(TcpStream::connect(server.local_addr()).await.unwrap()),
            version,
        }
    }

    fn control(&self, message: Message) -> BridgeFrame {
        match self.version {
            Version::V1 => BridgeFrame::V1(message),
            Version::V2 => BridgeFrame::V2(V2Message::Control(message)),
        }
    }

    async fn raw(&mut self, line: &str) {
        self.io.get_mut().write_all(line.as_bytes()).await.unwrap();
    }

    async fn send(&mut self, frame: BridgeFrame) {
        self.raw(&v2::encode_line(&frame).unwrap()).await;
    }

    async fn send_v2(&mut self, frame: ReceivedFrame) {
        let ReceivedFrame::Frame(frame) = frame else {
            panic!("expected valid frame")
        };
        self.send(frame).await;
    }

    async fn read(&mut self) -> Option<BridgeFrame> {
        let mut line = String::new();
        let read = timeout(Duration::from_secs(2), self.io.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        (read != 0).then(|| v2::decode(line.trim_end().as_bytes(), Some(self.version)).unwrap())
    }

    async fn challenge(&mut self) -> (String, String) {
        let nonce = "0123456789abcdef0123456789abcdef".to_owned();
        self.send(self.control(Message::Hello(Hello {
            plugin_version: "1.0.0".into(),
            ts3_api_version: 26,
            client_nonce: nonce.clone(),
            ts_ms: 0,
        })))
        .await;
        let Some(
            BridgeFrame::V1(Message::Challenge(challenge))
            | BridgeFrame::V2(V2Message::Control(Message::Challenge(challenge))),
        ) = self.read().await
        else {
            panic!("expected challenge")
        };
        assert_eq!(
            challenge.server_proof,
            wire::server_proof(&SECRET, &nonce, &challenge.server_nonce)
        );
        (nonce, challenge.server_nonce)
    }

    async fn auth(&mut self) -> String {
        let (client, server) = self.challenge().await;
        self.send(self.control(Message::Auth(Auth {
            client_proof: wire::client_proof(&SECRET, &client, &server),
        })))
        .await;
        let Some(
            BridgeFrame::V1(Message::AuthOk(ok))
            | BridgeFrame::V2(V2Message::Control(Message::AuthOk(ok))),
        ) = self.read().await
        else {
            panic!("expected auth_ok")
        };
        ok.bridge_session_id
    }
}

#[tokio::test]
async fn loopback_v2_atomically_installs_two_servers_and_seq_gap_preserves_ts6() {
    let h = Harness::new();
    let ts6 = h.add_ts6_pair();
    let mut plugin = Peer::connect(&h.server, Version::V2).await;
    let session_id = plugin.auth().await;
    let mut frames = Frames::new(&session_id);
    plugin.send_v2(frames.begin(&[11, 12])).await;
    for id in [11, 12] {
        let json = wire::encode_snapshot_payload(&payload(id, 1));
        let (first, second) = json.split_at(json.len() / 2);
        for (index, data) in [first, second].into_iter().enumerate() {
            plugin
                .send_v2(frames.frame(
                    id,
                    1,
                    ConnectionData::SnapshotChunk {
                        chunk_index: index as u32,
                        total_chunks: 2,
                        data: data.to_owned(),
                    },
                ))
                .await;
            plugin
                .send(plugin.control(Message::Ping(Ping { ts_ms: id })))
                .await;
            assert!(matches!(
                plugin.read().await,
                Some(BridgeFrame::V2(V2Message::Control(Message::Pong(_))))
            ));
        }
        let mic = if id == 11 {
            MicEvidence::High
        } else {
            MicEvidence::Medium
        };
        plugin
            .send_v2(frames.frame(id, 1, ConnectionData::Mic(mic)))
            .await;
    }
    assert_eq!(
        h.store.source_status().unwrap().ts3.ready_connection_count,
        0
    );
    plugin.send_v2(frames.end()).await;
    h.ready(2).await;
    assert!(h.collections.lock().unwrap().contains(&(2, 0)));
    let status = h.store.source_status().unwrap();
    assert_eq!(
        status.ts3.bridge_protocol_version,
        Some(BridgeProtocolVersion::V2)
    );
    assert_eq!(status.ts3.plugin_version.as_deref(), Some("1.0.0"));
    assert!(!status.ts3.syncing);
    let view = h.store.collection_snapshot().unwrap();
    let groups: Vec<_> = view
        .groups
        .iter()
        .filter(|group| group.key.source == ConnectionSource::Ts3)
        .collect();
    assert_eq!(groups.len(), 2);
    assert_ne!(
        groups[0].snapshot.members[0].id,
        groups[1].snapshot.members[0].id
    );
    assert_eq!(groups[0].mic_evidence, DomainMic::High);
    assert_eq!(groups[1].mic_evidence, DomainMic::None);
    plugin.send_v2(frames.frame(11, 1, delta())).await;
    plugin.send_v2(frames.ready(11, 1)).await; // Duplicate cannot overwrite the applied delta.
    plugin
        .send(plugin.control(Message::Ping(Ping { ts_ms: 10 })))
        .await;
    let _ = plugin.read().await;
    assert_eq!(
        h.store
            .connection_baseline(&groups[0].key)
            .unwrap()
            .unwrap()
            .snapshot
            .members[0]
            .nickname,
        "updated"
    );
    frames.seq += 1;
    plugin.send_v2(frames.frame(11, 1, delta())).await;
    assert!(plugin.read().await.is_none());
    h.ready(0).await;
    for group in ts6 {
        assert_eq!(
            h.store.connection_baseline(&group.key).unwrap(),
            Some(group)
        );
    }
    let mut reconnect = Peer::connect(&h.server, Version::V2).await;
    let new_id = reconnect.auth().await;
    assert_ne!(new_id, session_id);
    let mut after = Frames::new(&new_id);
    for frame in [after.begin(&[11]), after.ready(11, 1), after.end()] {
        reconnect.send_v2(frame).await;
    }
    h.ready(1).await;
    let entries = h.store.voice_connections().unwrap();
    assert!(entries
        .connections
        .iter()
        .any(|entry| entry.key.source == ConnectionSource::Ts3
            && entry.sync_state == DomainSync::Ready
            && groups.iter().all(|old| entry.key != old.key)));
    h.server.request_full_sync();
    let request = reconnect.read().await;
    assert!(matches!(
        request,
        Some(BridgeFrame::V2(V2Message::Resync {
            scope: ResyncScope::All,
            ..
        }))
    ));
    reconnect.send_v2(after.begin(&[])).await;
    reconnect.send_v2(after.end()).await;
    h.ready(0).await;
    timeout(Duration::from_secs(2), h.server.shutdown())
        .await
        .unwrap();
    assert!(reconnect.read().await.is_none());
}

#[tokio::test]
async fn v1_socket_is_single_handler_while_ts6_stays_multi_server() {
    let h = Harness::new();
    h.add_ts6_pair();
    let mut plugin = Peer::connect(&h.server, Version::V1).await;
    let session_id = plugin.auth().await;
    for (seq, id) in [(1, 11), (2, 12)] {
        plugin
            .send(BridgeFrame::V1(Message::Snapshot(wire::SnapshotFrame {
                header: wire::DataFrameHeader {
                    bridge_session_id: session_id.clone(),
                    voice_session_id: seq,
                    seq,
                },
                payload: payload(id, 1),
            })))
            .await;
    }
    h.wait(|| {
        let view = h.store.collection_snapshot().unwrap();
        view.groups
            .iter()
            .any(|group| group.snapshot.server_name.as_deref() == Some("Server 12"))
    })
    .await;
    let source = h.coordinator.source_status().unwrap();
    assert_eq!(
        source.ts3.bridge_protocol_version,
        Some(BridgeProtocolVersion::V1)
    );
    assert_eq!(source.ts3.ready_connection_count, 1);
    assert_eq!(source.ts6.ready_connection_count, 2);
    h.server.shutdown().await;
}

#[tokio::test]
async fn v1_self_mic_tracks_ordinary_talk_from_baseline_through_deltas() {
    let h = Harness::new();
    let mut plugin = Peer::connect(&h.server, Version::V1).await;
    let session_id = plugin.auth().await;
    let header = |seq| wire::DataFrameHeader {
        bridge_session_id: session_id.clone(),
        voice_session_id: 1,
        seq,
    };
    let mut snapshot = payload(11, 1);
    snapshot.members[0].talk_status = TalkStatus::Talking;
    snapshot.members[0].talk_started_at_ms = Some(999);
    plugin
        .send(BridgeFrame::V1(Message::Snapshot(wire::SnapshotFrame {
            header: header(1),
            payload: snapshot,
        })))
        .await;
    h.ready(1).await;
    let mic = || h.store.collection_snapshot().unwrap().groups[0].mic_evidence;
    assert_eq!(mic(), DomainMic::High);
    for (seq, talk_status, expected) in [
        (2, TalkStatus::Silent, DomainMic::None),
        (3, TalkStatus::Talking, DomainMic::High),
        (4, TalkStatus::Whispering, DomainMic::None),
        (5, TalkStatus::Silent, DomainMic::None),
    ] {
        plugin
            .send(BridgeFrame::V1(Message::Delta(wire::DeltaFrame {
                header: header(seq),
                payload: DeltaPayload {
                    kind: DeltaKind::Talk,
                    client_id: 1,
                    timestamp_ms: 1_000 + seq,
                    talk_status: Some(talk_status),
                    member: None,
                    properties: None,
                    reason: None,
                },
            })))
            .await;
        plugin
            .send(plugin.control(Message::Ping(Ping { ts_ms: seq })))
            .await;
        assert!(matches!(
            plugin.read().await,
            Some(BridgeFrame::V1(Message::Pong(_)))
        ));
        assert_eq!(mic(), expected);
    }
    h.server.shutdown().await;
}

#[tokio::test]
async fn v2_local_avatar_changes_clear_leave_and_do_not_survive_id_or_session_reuse() {
    let root = tempfile::tempdir().unwrap();
    let server = "S".repeat(40);
    let file = format!("avatar_{}", "a".repeat(40));
    let hint = format!(r"{server}\clients\{file}");
    let clients = root.path().join(&server).join("clients");
    std::fs::create_dir_all(&clients).unwrap();
    let write_avatar = |name, color| {
        let file = std::fs::File::create(clients.join(name)).unwrap();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb(color)))
            .write_to(&mut std::io::BufWriter::new(file), image::ImageFormat::Png)
            .unwrap();
    };
    write_avatar(file.as_str(), [20, 25, 50]);
    let avatars = Arc::new(crate::avatar::AvatarService::with_test_root(
        root.path().to_owned(),
    ));
    let h = Harness::with_avatars(Arc::clone(&avatars));
    let mut plugin = Peer::connect(&h.server, Version::V2).await;
    let session_id = plugin.auth().await;
    let mut frames = Frames::new(&session_id);
    let mut baseline = payload(11, 1);
    let mut remote = baseline.members[0].clone();
    remote.client_id = 2;
    remote.is_self = false;
    write_avatar("avatar_", [0, 0, 255]);
    baseline.members[0].avatar_cache_hint = Some(format!(r"{server}\clients\avatar_"));
    remote.avatar_cache_hint = Some(hint.clone());
    baseline.members.push(remote.clone());
    for frame in [
        frames.begin(&[11]),
        frames.frame(11, 1, ConnectionData::Snapshot(baseline)),
        frames.end(),
    ] {
        plugin.send_v2(frame).await;
    }
    let group = || h.store.ts3_connection_baseline(11).unwrap();
    let avatar = || {
        group()?
            .snapshot
            .members
            .into_iter()
            .find(|member| !member.is_self)?
            .avatar_hash
    };
    let own = || {
        group()?
            .snapshot
            .members
            .into_iter()
            .find(|m| m.is_self)?
            .avatar_hash
    };
    h.wait(|| avatar().is_some() && own().is_some()).await;
    assert_ne!(own(), avatar());
    let first = avatar().unwrap();
    assert!(first.starts_with("av-"));

    let avatar_update = |client_id, hint| {
        ConnectionData::Delta(DeltaPayload {
            kind: DeltaKind::MemberUpdate,
            client_id,
            timestamp_ms: 1_100,
            talk_status: None,
            properties: Some(MemberPatch {
                avatar_cache_hint: Some(hint),
                ..MemberPatch::default()
            }),
            member: None,
            reason: None,
        })
    };
    let update = |hint| avatar_update(2, hint);
    plugin
        .send_v2(frames.frame(11, 1, update(Some(hint.clone()))))
        .await;
    h.wait(|| avatar().is_none()).await;
    // Both the flag and download callback may precede replacement of the same file.
    plugin
        .send_v2(frames.frame(11, 1, update(Some(hint.clone()))))
        .await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        avatar().is_none(),
        "the previous file must not be published as the new avatar"
    );
    write_avatar(file.as_str(), [10, 100, 5]);
    h.wait(|| avatar().is_some_and(|version| version != first))
        .await;
    let second = avatar().unwrap();
    let zero_suffix_hint = format!(r"{server}\clients\avatar_");
    let old_self = own().unwrap();
    write_avatar("avatar_", [0, 255, 0]);
    plugin
        .send_v2(frames.frame(11, 1, avatar_update(1, Some(zero_suffix_hint.clone()))))
        .await;
    h.wait(|| own().is_some_and(|v| v != old_self)).await;
    assert_eq!(avatar().as_ref(), Some(&second));
    plugin
        .send_v2(frames.frame(11, 1, avatar_update(1, None)))
        .await;
    h.wait(|| own().is_none()).await;
    assert_eq!(avatar().as_ref(), Some(&second));
    let snapshot = group().unwrap();
    let scope = crate::avatar::AvatarScope {
        connection: snapshot.key,
        session: snapshot.snapshot.session_id.0,
        member: snapshot
            .snapshot
            .members
            .into_iter()
            .find(|member| !member.is_self)
            .unwrap()
            .id,
    };
    assert!(avatars.has_version(&scope, &second));
    assert!(avatars
        .refresh(
            Arc::clone(&h.store),
            scope.clone(),
            zero_suffix_hint.clone()
        )
        .is_none());
    plugin
        .send_v2(frames.frame(11, 1, update(Some(zero_suffix_hint))))
        .await;
    h.wait(|| avatar().is_none()).await;
    assert!(!avatars.has_version(&scope, &second));
    plugin
        .send_v2(frames.frame(11, 1, update(Some(hint.clone()))))
        .await;
    h.wait(|| avatar().is_some_and(|version| version != second))
        .await;
    plugin.send_v2(frames.frame(11, 1, update(None))).await;
    h.wait(|| avatar().is_none()).await;

    let movement = |kind, member| {
        ConnectionData::Delta(DeltaPayload {
            kind,
            client_id: 2,
            timestamp_ms: 1_200,
            talk_status: None,
            properties: None,
            member,
            reason: None,
        })
    };
    remote.avatar_cache_hint = None;
    for data in [
        update(Some(hint.clone())),
        movement(DeltaKind::MemberLeft, None),
        movement(DeltaKind::MemberJoined, Some(remote.clone())),
    ] {
        plugin.send_v2(frames.frame(11, 1, data)).await;
    }
    plugin
        .send(plugin.control(Message::Ping(Ping { ts_ms: 6 })))
        .await;
    assert!(matches!(
        plugin.read().await,
        Some(BridgeFrame::V2(V2Message::Control(Message::Pong(_))))
    ));
    assert!(avatar().is_none());
    assert_eq!(group().unwrap().snapshot.members.len(), 2);

    let old = group().unwrap().snapshot.session_id;
    plugin
        .send_v2(frames.frame(11, 1, update(Some(hint))))
        .await;
    let mut next = payload(11, 1);
    next.channel_id = 10;
    next.members.push(remote);
    let ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Connection(mut frame))) =
        frames.frame(11, 1, ConnectionData::Snapshot(next))
    else {
        unreachable!()
    };
    frame.header.voice_session_id = 2;
    plugin
        .send(BridgeFrame::V2(V2Message::Connection(frame)))
        .await;
    h.wait(|| group().is_some_and(|group| group.snapshot.session_id != old))
        .await;
    assert!(avatar().is_none());
    h.server.shutdown().await;
}

#[tokio::test]
async fn v2_rejects_bad_capabilities_proof_and_wire_version_without_downgrading() {
    let h = Harness::new();
    let mut bad = Peer::connect(&h.server, Version::V2).await;
    let hello = bad.control(Message::Hello(Hello {
        plugin_version: "1.0.0".into(),
        ts3_api_version: 26,
        client_nonce: "0123456789abcdef0123456789abcdef".into(),
        ts_ms: 0,
    }));
    bad.raw(
        &v2::encode_line(&hello)
            .unwrap()
            .replace("multi_connection", "unknown"),
    )
    .await;
    assert!(matches!(
        bad.read().await,
        Some(BridgeFrame::V2(V2Message::UnsupportedCapabilities(_)))
    ));
    assert!(bad.read().await.is_none());

    let mut bad_proof = Peer::connect(&h.server, Version::V2).await;
    bad_proof.challenge().await;
    bad_proof
        .send(bad_proof.control(Message::Auth(Auth {
            client_proof: "0".repeat(64),
        })))
        .await;
    assert!(matches!(
        bad_proof.read().await,
        Some(BridgeFrame::V2(V2Message::Control(Message::AuthErr(
            wire::AuthErr {
                code: AuthErrorCode::ProofMismatch,
                ..
            }
        ))))
    ));
    assert!(bad_proof.read().await.is_none());

    let mut mixed = Peer::connect(&h.server, Version::V2).await;
    let (client, server) = mixed.challenge().await;
    mixed
        .send(BridgeFrame::V1(Message::Auth(Auth {
            client_proof: wire::client_proof(&SECRET, &client, &server),
        })))
        .await;
    assert!(mixed.read().await.is_none());
    let status = h.store.source_status().unwrap();
    assert!(!status.ts3.plugin_authenticated);
    assert_eq!(status.ts3.bridge_protocol_version, None);
    h.server.shutdown().await;
}

#[test]
fn malformed_fragment_body_drains_locally_and_does_not_consume_another_attempt() {
    let (mut session, mut frames, now) = install_pair();
    let first = frames.frame(
        1,
        2,
        ConnectionData::SnapshotChunk {
            chunk_index: 0,
            total_chunks: 2,
            data: "{".into(),
        },
    );
    let ReceivedFrame::Frame(first) = first else {
        unreachable!()
    };
    let line = v2::encode(&first)
        .unwrap()
        .replace(r#""data":"{""#, r#""data":false"#);
    let malformed = v2::decode_received(line.as_bytes(), Some(Version::V2)).unwrap();
    assert!(matches!(
        malformed,
        ReceivedFrame::InvalidConnectionData {
            chunk_position: Some((0, 2)),
            ..
        }
    ));
    let local = session.receive(malformed, now);
    assert!(!local.close);
    assert_eq!(
        scopes(&local),
        vec![ResyncScope::Connection {
            connection_id: 1,
            reason: ScopedReason::InvalidSnapshot,
        }]
    );
    let drain = session.receive(
        frames.frame(
            1,
            2,
            ConnectionData::SnapshotChunk {
                chunk_index: 1,
                total_chunks: 2,
                data: "}".into(),
            },
        ),
        now,
    );
    assert!(!drain.close && scopes(&drain).is_empty());
    let healthy = session.receive(frames.frame(2, 1, delta()), now);
    assert!(matches!(
        healthy.events.as_slice(),
        [BridgeEvent::V2Delta {
            connection_id: 2,
            ..
        }]
    ));
    assert_eq!(session.deadline(), Some(now + Duration::from_secs(5)));
}

#[test]
fn first_batch_is_bounded_and_stale_batch_fragments_cannot_complete_a_manifest() {
    let start = Instant::now();
    let mut never_started = V2Session::new(SESSION.into());
    never_started.start(start);
    assert!(
        never_started
            .receive(
                v2(V2Message::Control(Message::Ping(Ping { ts_ms: 0 }))),
                start + Duration::from_secs(30)
            )
            .close
    );

    let mut skipped_first = V2Session::new(SESSION.into());
    skipped_first.start(start);
    let mut wrong = Frames::new(SESSION);
    wrong.batch_id = 1;
    assert!(skipped_first.receive(wrong.begin(&[]), start).close);

    let (mut session, mut frames, now) = install_pair();
    assert!(!session.receive(frames.begin(&[1, 2]), now).close);
    for index in 0..2 {
        assert!(
            !session
                .receive(
                    frames.frame(
                        1,
                        1,
                        ConnectionData::SnapshotChunk {
                            chunk_index: index,
                            total_chunks: 2,
                            data: String::new(),
                        }
                    ),
                    now
                )
                .close
        );
    }
    assert!(!session.receive(frames.ready(2, 2), now).close);
    assert!(session.receive(frames.end(), now).close);
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires the MSVC Release worker harness and actual plugin DLL"]
async fn actual_cpp_dll_uses_the_rust_v2_slot() {
    use std::{
        io::Write,
        path::Path,
        process::{Child, Command, Stdio},
    };

    struct Worker(Child);
    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let release = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ts3-plugin/build/Release");
    for count in [1, 2, 3, 5] {
        let h = Harness::new();
        h.add_ts6_pair();
        let started = Instant::now();
        let mut worker = Worker(
            Command::new(release.join("ts_overlay_bridge_worker_tests.exe"))
                .arg("--rust-interop")
                .arg(release.join("ts_overlay_bridge_win64.dll"))
                .arg(h.server.port().to_string())
                .arg(count.to_string())
                .stdin(Stdio::piped())
                .spawn()
                .expect("build ts3-plugin Release before the interop test"),
        );
        h.ready(count).await;
        let initial = started.elapsed();
        let status = h.store.source_status().unwrap();
        assert_eq!(
            status.ts3.bridge_protocol_version,
            Some(BridgeProtocolVersion::V2)
        );
        assert_eq!(status.ts6.ready_connection_count, 2);
        let groups: Vec<_> = h
            .store
            .voice_connections()
            .unwrap()
            .connections
            .into_iter()
            .filter(|entry| entry.key.source == ConnectionSource::Ts3)
            .map(|entry| h.store.connection_baseline(&entry.key).unwrap().unwrap())
            .collect();
        assert_eq!(groups.len(), usize::try_from(count).unwrap());
        assert!(groups
            .iter()
            .all(|group| group.snapshot.members.len() == 350));
        let distinct_ids: std::collections::BTreeSet<_> = groups
            .iter()
            .map(|group| &group.snapshot.members[0].id)
            .collect();
        assert_eq!(distinct_ids.len(), groups.len());

        let started = Instant::now();
        h.server.request_full_sync();
        let old_collection_revision = h.store.collection_snapshot().unwrap().collection_revision;
        h.wait(|| {
            groups.iter().all(|old| {
                h.store
                    .connection_baseline(&old.key)
                    .unwrap()
                    .is_some_and(|group| group.snapshot.revision > old.snapshot.revision)
            })
        })
        .await;
        let full = started.elapsed();
        assert_eq!(
            h.store.collection_snapshot().unwrap().collection_revision,
            old_collection_revision
        );
        for old in groups {
            let group = h.store.connection_baseline(&old.key).unwrap().unwrap();
            assert_eq!(group.snapshot.members.len(), 350);
        }
        writeln!(worker.0.stdin.take().unwrap(), "stop").unwrap();
        timeout(Duration::from_secs(2), async {
            loop {
                if let Some(status) = worker.0.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        h.ready(0).await;
        timeout(Duration::from_secs(2), h.server.shutdown())
            .await
            .unwrap();
        println!(
            "{count} Handler(s), 350 members each: first batch {initial:?}, full sync {full:?}"
        );
    }
}

#[test]
fn tombstones_bound_a_transport_and_discard_late_fragments() {
    let now = Instant::now();
    let mut session = V2Session::new(SESSION.into());
    session.start(now);
    let mut frames = Frames::new(SESSION);
    assert!(!session.receive(frames.begin(&[]), now).close);
    assert!(!session.receive(frames.end(), now).close);
    for id in 1..=1024 {
        assert!(
            !session
                .receive(frames.frame(id, 0, ConnectionData::Removed), now)
                .close
        );
        if id == 1 {
            let late = frames.frame(
                id,
                1,
                ConnectionData::SnapshotChunk {
                    chunk_index: 0,
                    total_chunks: 2,
                    data: "discarded".into(),
                },
            );
            assert!(session.receive(late, now).events.is_empty());
        }
    }
    assert!(session.receive(frames.ready(1025, 1), now).close);
}
