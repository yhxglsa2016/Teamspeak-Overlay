use crate::{
    domain::{ActivityKind, DataSourceKind, DataSourceMode, TalkStatus as VoiceTalk},
    security::Ts6ApiKeyStore,
    sources::{
        coordinator::SourceCoordinator,
        mock::{MockEngine, MockPreset},
        status::PreferredSource,
        ts3::{protocol as wire, runtime::Ts3Runtime},
        ts6::{auth::Ts6AuthConfig, runtime::Ts6Runtime},
    },
    voice::{VoiceEvent, VoiceStateStore},
};

async fn until(mut ready: impl FnMut() -> bool) {
    timeout(Duration::from_secs(4), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("等待语音运行态更新超时");
}

fn sample_member(client_id: u64) -> wire::SnapshotMember {
    wire::SnapshotMember {
        client_id,
        nickname: format!("成员 {client_id}"),
        is_self: client_id == 1,
        talk_status: wire::TalkStatus::Silent,
        input_muted: false,
        output_muted: false,
        input_hardware_disabled: false,
        away: false,
        is_recording: false,
        priority_speaker: false,
        talk_started_at_ms: None,
        last_talk_ended_at_ms: None,
    }
}

fn sample_snapshot(connection_id: u64) -> wire::SnapshotPayload {
    wire::SnapshotPayload {
        connection_id,
        self_client_id: 1,
        sync_state: wire::SyncState::Ready,
        revision: 1,
        server_name: Some("TS3 测试服".into()),
        channel_id: 19,
        channel_name: Some("频道".into()),
        updated_at_ms: 1,
        members: vec![sample_member(1), sample_member(2)],
    }
}

struct PluginPeer {
    stream: TcpStream,
    bridge_id: String,
    seq: u64,
}

impl PluginPeer {
    async fn authenticate(mut stream: TcpStream, runtime: &BridgeRuntime) -> Self {
        let ini = read_ini(runtime.ini_path()).unwrap();
        let secret = unprotect_bridge_secret(&ini.token_dpapi).unwrap();
        let bridge_id = authenticate_stream(&mut stream, &secret).await;
        Self {
            stream,
            bridge_id,
            seq: 0,
        }
    }

    fn header(&mut self, voice_session_id: u64) -> wire::DataFrameHeader {
        self.seq += 1;
        wire::DataFrameHeader {
            bridge_session_id: self.bridge_id.clone(),
            voice_session_id,
            seq: self.seq,
        }
    }

    async fn snapshot(&mut self, voice: u64, connection: u64) {
        let frame = Message::Snapshot(wire::SnapshotFrame {
            header: self.header(voice),
            payload: sample_snapshot(connection),
        });
        write_message(&mut self.stream, &frame).await;
    }

    async fn chunk(&mut self, voice: u64, index: u32, data: &str) {
        let frame = Message::SnapshotChunk(wire::SnapshotChunk {
            header: self.header(voice),
            chunk_index: index,
            total_chunks: 2,
            data: data.into(),
        });
        write_message(&mut self.stream, &frame).await;
    }

    async fn delta(&mut self, voice: u64, kind: wire::DeltaKind, client_id: u64) {
        let frame = Message::Delta(wire::DeltaFrame {
            header: self.header(voice),
            payload: wire::DeltaPayload {
                kind,
                client_id,
                timestamp_ms: 2,
                talk_status: (kind == wire::DeltaKind::Talk)
                    .then_some(wire::TalkStatus::Whispering),
                properties: (kind == wire::DeltaKind::MemberUpdate).then_some(wire::MemberPatch {
                    input_muted: Some(true),
                    talk_started_at_ms: Some(None),
                    ..wire::MemberPatch::default()
                }),
                member: (kind == wire::DeltaKind::MemberJoined).then(|| sample_member(client_id)),
                reason: (kind == wire::DeltaKind::MemberLeft).then(|| "move".into()),
            },
        });
        write_message(&mut self.stream, &frame).await;
    }

    async fn flush(&mut self) {
        write_message(&mut self.stream, &Message::Ping(wire::Ping { ts_ms: 17 })).await;
        assert_eq!(
            read_message(&mut self.stream).await,
            Message::Pong(wire::Pong { ts_ms: 17 })
        );
    }
}

fn start_bridge(
    directory: &Path,
    config: &AppConfig,
    coordinator: &Arc<SourceCoordinator>,
) -> BridgeRuntime {
    let driver = Mutex::new(Ts3Runtime::new(Arc::clone(coordinator)));
    BridgeRuntime::initialize_in(directory, config, move |event| {
        driver.lock().unwrap().consume(event);
    })
    .unwrap()
}

#[tokio::test]
async fn bridge_to_store_snapshots_deltas_activity_disconnect_and_c02() {
    let directory = TestDirectory::new().unwrap();
    let first = free_port_excluding(&[5899]).unwrap();
    let second = free_port_excluding(&[5899, first]).unwrap();
    let config = setup_store(directory.path(), first).unwrap();
    let activity = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&activity);
    let coordinator = Arc::new(SourceCoordinator::new(Arc::new(VoiceStateStore::new(
        move |event| {
            if let VoiceEvent::Activity(event) = event {
                output
                    .lock()
                    .unwrap()
                    .push((event.kind, event.member_id.clone()));
            }
        },
    ))));
    let runtime = start_bridge(directory.path(), &config.get().unwrap(), &coordinator);
    let status = || coordinator.source_status().unwrap().ts3;
    let snapshot = || coordinator.snapshot().unwrap();
    assert_eq!(status().port, Some(first));
    assert!(status().server_listening && !status().plugin_connected);
    let stream = connect_port(first).await;
    until(|| status().plugin_connected && !status().plugin_authenticated).await;
    let mut peer = PluginPeer::authenticate(stream, &runtime).await;
    until(|| status().plugin_authenticated).await;
    assert_eq!(status().plugin_version.as_deref(), Some("1.0.0"));
    assert!(!status().ready && !status().in_server);

    peer.snapshot(1, 7).await;
    until(|| snapshot().members.len() == 2).await;
    let first_session = snapshot().session_id;
    assert!(status().ready && status().in_server);
    assert_eq!(snapshot().members[0].id, "ts3:7:1");
    peer.delta(1, wire::DeltaKind::MemberJoined, 3).await;
    peer.delta(1, wire::DeltaKind::Talk, 3).await;
    until(|| {
        snapshot()
            .members
            .iter()
            .any(|member| member.id == "ts3:7:3" && member.talk_status == VoiceTalk::Whispering)
    })
    .await;
    peer.delta(1, wire::DeltaKind::MemberUpdate, 3).await;
    until(|| {
        snapshot().members.iter().any(|member| {
            member.id == "ts3:7:3" && member.input_muted && member.talk_started_at_ms.is_none()
        })
    })
    .await;
    peer.delta(1, wire::DeltaKind::MemberLeft, 3).await;
    until(|| activity.lock().unwrap().len() == 2).await;
    assert_eq!(
        *activity.lock().unwrap(),
        [
            (ActivityKind::Join, "ts3:7:3".into()),
            (ActivityKind::Leave, "ts3:7:3".into()),
        ]
    );

    let payload = wire::encode_snapshot_payload(&sample_snapshot(8));
    let split = payload.find("频道").unwrap();
    peer.chunk(2, 0, &payload[..split]).await;
    until(|| status().syncing).await;
    assert!(!status().ready);
    assert!(snapshot().members.is_empty());
    peer.chunk(2, 1, &payload[split..]).await;
    until(|| {
        snapshot()
            .members
            .first()
            .is_some_and(|member| member.id == "ts3:8:1")
    })
    .await;
    assert!(snapshot().session_id > first_session);
    peer.delta(1, wire::DeltaKind::MemberJoined, 5).await;
    peer.snapshot(1, 7).await;
    peer.delta(2, wire::DeltaKind::MemberUpdate, 2).await;
    until(|| snapshot().members[1].input_muted).await;
    assert_eq!(snapshot().members.len(), 2);
    assert_eq!(activity.lock().unwrap().len(), 2);

    // 两条通用 IPC 写入路径共用这些 ConfigStore 入口。旧值和联合补丁均不能绕过事务。
    let mut bypass = config.get().unwrap();
    bypass.data_source.ts3_bridge_port = second;
    assert!(matches!(
        config.update(bypass),
        Err(ConfigError::BridgePortRequiresTransaction)
    ));
    let patch = super::super::AppConfigPatch::from_wire(serde_json::json!({
        "dataSource": { "ts3BridgePort": second, "mode": "ts6" }
    }))
    .unwrap();
    assert!(matches!(
        config.apply_patch(patch),
        Err(ConfigError::BridgePortRequiresTransaction)
    ));
    assert_eq!(
        config.get().unwrap().data_source,
        config_with_bridge_port(first).data_source
    );

    runtime.switch_port(&config, second).await.unwrap();
    assert_eq!(status().port, Some(second));
    assert!(!status().plugin_connected && !status().ready);
    assert!(snapshot().members.is_empty());
    assert_eq!(read_ini(runtime.ini_path()).unwrap().port(), second);
    assert_port_closed(first).await;
    let mut replacement = PluginPeer::authenticate(connect_port(second).await, &runtime).await;
    replacement.snapshot(1, 9).await;
    until(|| {
        snapshot()
            .members
            .first()
            .is_some_and(|member| member.id == "ts3:9:1")
    })
    .await;
    drop(peer);
    assert_eq!(snapshot().members[0].id, "ts3:9:1");
    drop(replacement);
    until(|| !status().plugin_connected && snapshot().members.is_empty()).await;
    assert_eq!(status().plugin_version, None);
    runtime.shutdown().await;
    assert_port_closed(second).await;
}

#[tokio::test]
async fn a01_ts6_websocket_ts3_tcp_and_mock_share_one_store() {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio_tungstenite::{accept_async, tungstenite::Message as WsMessage};

    let directory = TestDirectory::new().unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let ts6_port = listener.local_addr().unwrap().port();
    let ts3_port = free_port_excluding(&[ts6_port]).unwrap();
    let clock = Arc::new(AtomicU64::new(1000));
    let now = Arc::clone(&clock);
    let activity = Arc::new(AtomicU64::new(0));
    let records = Arc::clone(&activity);
    let store = Arc::new(VoiceStateStore::new(move |event| {
        if matches!(event, VoiceEvent::Activity(_)) {
            records.fetch_add(1, Ordering::Relaxed);
        }
    }));
    let coordinator = Arc::new(
        SourceCoordinator::with_options(store, DataSourceMode::Auto, PreferredSource::Ts3)
            .with_clock(Arc::new(move || now.load(Ordering::Relaxed))),
    );
    let mut config = config_with_bridge_port(ts3_port);
    config.data_source.ts6_port = ts6_port;
    let bridge = start_bridge(directory.path(), &config, &coordinator);
    let ts6 = Ts6Runtime::spawn(
        Arc::clone(&coordinator),
        Ts6AuthConfig {
            port: ts6_port,
            ..Ts6AuthConfig::default()
        },
        Ts6ApiKeyStore::in_directory(directory.path()),
    )
    .unwrap();
    let (stream, _) = timeout(Duration::from_secs(4), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut ts6_peer = accept_async(stream).await.unwrap();
    assert!(timeout(Duration::from_secs(4), ts6_peer.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .is_text());
    ts6_peer.send(WsMessage::Text(json!({
        "type": "auth", "status": { "code": 0, "message": "ok" },
        "payload": {
            "currentConnectionId": 1,
            "connections": [{
                "id": 1, "clientId": 1, "status": 4, "properties": { "name": "TS6" },
                "channelInfos": { "rootChannels": [{ "id": "19", "parentId": "0", "properties": { "name": "测试频道" } }] },
                "clientInfos": [{ "id": 1, "channelId": "19", "properties": { "nickname": "TS6 自身", "inputHardware": true } }]
            }]
        }
    }).to_string().into())).await.unwrap();
    let snapshot = || coordinator.snapshot().unwrap();
    until(|| {
        snapshot()
            .members
            .first()
            .is_some_and(|member| member.id == "ts6:1:1")
    })
    .await;

    let mut ts3 = PluginPeer::authenticate(connect_port(ts3_port).await, &bridge).await;
    ts3.snapshot(1, 1).await;
    until(|| coordinator.source_status().unwrap().ts3.ready).await;
    assert_eq!(snapshot().source, DataSourceKind::Ts6);
    clock.store(10_999, Ordering::Relaxed);
    coordinator.arbitrate_if_due(10_999).unwrap();
    assert_eq!(snapshot().source, DataSourceKind::Ts6);
    clock.store(11_000, Ordering::Relaxed);
    coordinator.arbitrate_if_due(11_000).unwrap();
    assert_eq!(snapshot().source, DataSourceKind::Ts3);
    assert_eq!(snapshot().members[0].id, "ts3:1:1");

    clock.store(11_100, Ordering::Relaxed);
    ts6_peer.send(WsMessage::Text(json!({
        "type": "talkStatusChanged", "payload": { "connectionId": 1, "clientId": 1, "status": 1, "isWhisper": false }
    }).to_string().into())).await.unwrap();
    until(|| {
        snapshot().members.first().is_some_and(|member| {
            member.id == "ts6:1:1" && member.talk_status == VoiceTalk::Talking
        })
    })
    .await;

    clock.store(11_200, Ordering::Relaxed);
    ts3.delta(1, wire::DeltaKind::Talk, 1).await;
    until(|| {
        snapshot().members.first().is_some_and(|member| {
            member.id == "ts3:1:1" && member.talk_status == VoiceTalk::Whispering
        })
    })
    .await;
    coordinator
        .set_default_preferred(PreferredSource::Ts6)
        .unwrap();
    clock.store(41_200, Ordering::Relaxed);
    coordinator.arbitrate_if_due(41_200).unwrap();
    assert_eq!(snapshot().source, DataSourceKind::Ts3);
    clock.store(41_201, Ordering::Relaxed);
    coordinator.arbitrate_if_due(41_201).unwrap();
    until(|| {
        snapshot()
            .members
            .first()
            .is_some_and(|member| member.id == "ts6:1:1")
    })
    .await;

    let mock = MockEngine::with_coordinator(Arc::clone(&coordinator));
    for _ in 0..2 {
        mock.start_preset(MockPreset::Preset5).unwrap();
        assert!(snapshot()
            .members
            .iter()
            .all(|member| member.id.starts_with("mock:")));
        coordinator.set_mode(DataSourceMode::Ts3).unwrap();
        ts3.delta(1, wire::DeltaKind::MemberUpdate, 2).await;
        ts3.flush().await;
        mock.stop().unwrap();
        until(|| {
            snapshot()
                .members
                .iter()
                .any(|member| member.id == "ts3:1:2" && member.input_muted)
        })
        .await;
        assert_eq!(snapshot().members.len(), 2);
    }
    drop(ts3);
    until(|| snapshot().source == DataSourceKind::None).await;
    assert!(snapshot().members.is_empty());
    assert!(coordinator.source_status().unwrap().ts6.ready);
    assert_eq!(activity.load(Ordering::Relaxed), 0);
    bridge.shutdown().await;
    ts6.shutdown().await;
}
