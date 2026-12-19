use serde_json::{json, Value};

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

fn key(source: ConnectionSource, id: u64) -> ConnectionKey {
    ConnectionKey::new(source, id).unwrap()
}

fn sample_snapshot(
    session: u64,
    revision: u64,
    source: ConnectionSource,
    connection_id: u64,
) -> VoiceCollectionGroupSnapshot {
    VoiceCollectionGroupSnapshot {
        session_id: DecimalU64(session),
        source,
        connection_id: DecimalU64(connection_id),
        self_client_id: Some(DecimalU64(42)),
        sync_state: SyncState::Ready,
        revision: DecimalU64(revision),
        server_name: Some("Main".into()),
        channel_id: Some(DecimalU64(100)),
        channel_name: Some("Lobby".into()),
        members: vec![member("ts6:2:42", true)],
        updated_at_ms: 1_000,
    }
}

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
fn canonical_u64_and_connection_key_enforce_decimal_strings() {
    assert_eq!(DecimalU64::ZERO.to_string(), "0");
    assert_eq!(DecimalU64::parse("0"), Some(DecimalU64(0)));
    assert_eq!(DecimalU64::parse("10"), Some(DecimalU64(10)));
    assert_eq!(
        DecimalU64::parse("18446744073709551615"),
        Some(DecimalU64(u64::MAX))
    );
    for invalid in [
        "",
        "00",
        "01",
        "+1",
        "-1",
        "1.0",
        " 1",
        "1 ",
        "18446744073709551616",
        "999999999999999999999",
    ] {
        assert!(DecimalU64::parse(invalid).is_none(), "accepted {invalid:?}");
    }
    assert_eq!(
        serde_json::to_value(DecimalU64(9_007_199_254_740_993)).unwrap(),
        json!("9007199254740993")
    );
    for invalid in [
        json!(1_u64),
        json!("01"),
        json!("+1"),
        json!("1.0"),
        json!("18446744073709551616"),
    ] {
        assert!(serde_json::from_value::<DecimalU64>(invalid).is_err());
    }

    let connection = key(ConnectionSource::Ts3, 9_007_199_254_740_993);
    let wire = serde_json::to_value(&connection).unwrap();
    assert_eq!(
        wire,
        json!({"source": "ts3", "connectionId": "9007199254740993"})
    );
    assert_eq!(
        serde_json::from_value::<ConnectionKey>(wire).unwrap(),
        connection
    );
    assert_eq!(ConnectionKey::new(ConnectionSource::Mock, 0), None);
    for invalid in [
        json!({"source": "none", "connectionId": "1"}),
        json!({"source": "ts6", "connectionId": "0"}),
        json!({"source": "ts6", "connectionId": "01"}),
        json!({"source": "ts6", "connectionId": 1}),
    ] {
        assert!(serde_json::from_value::<ConnectionKey>(invalid).is_err());
    }
    assert_eq!(
        ConnectionSource::from_data_source_kind(DataSourceKind::None),
        None
    );
    assert_eq!(
        ConnectionSource::Ts6.as_data_source_kind(),
        DataSourceKind::Ts6
    );
}

#[test]
fn source_status_wire_shape_and_auth_states_match_frontend() {
    assert_eq!(
        serde_json::to_value(SourceStatus::default()).unwrap(),
        json!({
            "mode": "auto", "activeSource": "none", "activeSources": [], "mockEnabled": false,
            "ts6": {
                "authState": "disconnected", "inServer": false, "ready": false,
                "readyConnectionCount": 0, "syncing": false, "lastError": null
            },
            "ts3": {
                "port": null, "serverListening": false, "pluginConnected": false,
                "pluginAuthenticated": false, "inServer": false, "syncing": false,
                "ready": false, "readyConnectionCount": 0, "pluginVersion": null,
                "bridgeProtocolVersion": null, "lastError": null
            }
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

#[test]
fn source_status_accepts_legacy_shape_and_projects_active_sources() {
    let legacy = json!({
        "mode": "auto", "activeSource": "ts6", "mockEnabled": false,
        "ts6": {"authState": "ready", "inServer": true, "ready": true, "lastError": null},
        "ts3": {
            "port": 23579, "serverListening": true, "pluginConnected": true,
            "pluginAuthenticated": true, "inServer": false, "syncing": false,
            "ready": false, "pluginVersion": "1.0.0", "lastError": null
        }
    });
    let decoded: SourceStatus = serde_json::from_value(legacy).unwrap();
    assert!(decoded.active_sources.is_empty());
    assert_eq!(decoded.ts6.ready_connection_count, 0);
    assert!(!decoded.ts6.syncing);
    assert_eq!(decoded.ts3.bridge_protocol_version, None);

    let status = SourceStatus {
        mode: DataSourceMode::Auto,
        mock_enabled: true,
        ..SourceStatus::default()
    }
    .with_active_sources([
        DataSourceKind::Mock,
        DataSourceKind::Ts3,
        DataSourceKind::None,
        DataSourceKind::Ts6,
        DataSourceKind::Ts3,
        DataSourceKind::Mock,
    ]);
    assert_eq!(
        status.active_sources,
        vec![
            DataSourceKind::Ts6,
            DataSourceKind::Ts3,
            DataSourceKind::Mock
        ]
    );
    assert_eq!(status.active_source, DataSourceKind::Ts6);
    assert_eq!(
        project_legacy_active_source(&[DataSourceKind::Ts3, DataSourceKind::Mock]),
        DataSourceKind::Ts3
    );
    assert_eq!(project_legacy_active_source(&[]), DataSourceKind::None);
    assert_eq!(
        canonical_active_sources([DataSourceKind::None]),
        Vec::<DataSourceKind>::new()
    );

    let mut normalized = status;
    normalized.active_sources = vec![DataSourceKind::Mock, DataSourceKind::Ts6];
    normalized.normalize_active_sources();
    assert_eq!(
        normalized.active_sources,
        vec![DataSourceKind::Ts6, DataSourceKind::Mock]
    );
    assert_eq!(normalized.active_source, DataSourceKind::Ts6);
}

#[test]
fn source_status_aggregates_mixed_sources_and_distinguishes_ts3_versions() {
    let status = SourceStatus {
        mode: DataSourceMode::Auto,
        ts6: Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: true,
            ready_connection_count: 2,
            syncing: true,
            last_error: None,
        },
        ts3: Ts3Status {
            port: Some(23579),
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: true,
            syncing: true,
            ready: true,
            ready_connection_count: 1,
            plugin_version: Some("1.4.2".into()),
            bridge_protocol_version: Some(BridgeProtocolVersion::V2),
            last_error: None,
        },
        mock_enabled: false,
        ..SourceStatus::default()
    }
    .with_active_sources([
        DataSourceKind::Ts3,
        DataSourceKind::Ts6,
        DataSourceKind::Ts3,
    ]);
    let wire = serde_json::to_value(&status).unwrap();
    assert_eq!(wire["activeSources"], json!(["ts6", "ts3"]));
    assert_eq!(wire["activeSource"], json!("ts6"));
    assert_eq!(wire["ts6"]["readyConnectionCount"], json!(2));
    assert_eq!(wire["ts6"]["ready"], json!(true));
    assert_eq!(wire["ts6"]["syncing"], json!(true));
    assert_eq!(wire["ts3"]["readyConnectionCount"], json!(1));
    assert_eq!(wire["ts3"]["ready"], json!(true));
    assert_eq!(wire["ts3"]["syncing"], json!(true));
    assert_eq!(wire["ts3"]["pluginVersion"], json!("1.4.2"));
    assert_eq!(wire["ts3"]["bridgeProtocolVersion"], json!(2));
    assert_eq!(
        serde_json::from_value::<SourceStatus>(wire).unwrap(),
        status
    );

    assert_eq!(
        serde_json::to_value(BridgeProtocolVersion::V1).unwrap(),
        json!(1)
    );
    assert_eq!(
        serde_json::from_value::<BridgeProtocolVersion>(json!(2)).unwrap(),
        BridgeProtocolVersion::V2
    );
    for invalid in [json!(0), json!(3), json!("2")] {
        assert!(serde_json::from_value::<BridgeProtocolVersion>(invalid).is_err());
    }
}

#[test]
fn five_layer_versions_round_trip_as_canonical_decimal_strings() {
    let counters = VoiceVersionCounters {
        view_epoch: DecimalU64(10),
        collection_revision: DecimalU64(20),
        session_id: DecimalU64(u64::MAX),
        revision: DecimalU64(9_007_199_254_740_993),
        sequence: DecimalU64(9_007_199_254_740_995),
    };
    let wire = serde_json::to_value(counters).unwrap();
    assert_eq!(
        wire,
        json!({
            "viewEpoch": "10",
            "collectionRevision": "20",
            "sessionId": "18446744073709551615",
            "revision": "9007199254740993",
            "sequence": "9007199254740995"
        })
    );
    assert_eq!(
        serde_json::from_value::<VoiceVersionCounters>(wire).unwrap(),
        counters
    );
    assert!(
        VoiceCollectionVersion {
            view_epoch: DecimalU64(10),
            collection_revision: DecimalU64(0),
        } > VoiceCollectionVersion {
            view_epoch: DecimalU64(9),
            collection_revision: DecimalU64(u64::MAX),
        }
    );
    assert!(
        VoiceGroupCursor {
            session_id: DecimalU64(10),
            revision: DecimalU64(0),
            sequence: DecimalU64(0),
        } > VoiceGroupCursor {
            session_id: DecimalU64(9),
            revision: DecimalU64(u64::MAX),
            sequence: DecimalU64(u64::MAX),
        }
    );
    assert_eq!(DecimalU64(10).checked_increment(), Some(DecimalU64(11)));
    assert_eq!(DecimalU64(u64::MAX).checked_increment(), None);
}

#[test]
fn collection_snapshot_wire_shape_and_placeholder_contract() {
    let ts6_key = key(ConnectionSource::Ts6, 2);
    let ts3_key = key(ConnectionSource::Ts3, 11);
    let ready_group = VoiceCollectionGroup {
        key: ts6_key.clone(),
        snapshot: sample_snapshot(7, 3, ConnectionSource::Ts6, 2),
        sequence: DecimalU64(5),
        mic_evidence: MicEvidence::High,
        reconnecting: false,
    };
    let mut placeholder_snapshot = sample_snapshot(8, 1, ConnectionSource::Ts3, 11);
    placeholder_snapshot.self_client_id = None;
    placeholder_snapshot.sync_state = SyncState::Invalidated;
    placeholder_snapshot.members.clear();
    placeholder_snapshot.server_name = None;
    placeholder_snapshot.channel_id = None;
    placeholder_snapshot.channel_name = None;
    let placeholder = VoiceCollectionGroup {
        key: ts3_key.clone(),
        snapshot: placeholder_snapshot,
        sequence: DecimalU64(0),
        mic_evidence: MicEvidence::None,
        reconnecting: true,
    };
    let collection = VoiceCollectionSnapshot {
        view_epoch: DecimalU64(4),
        collection_revision: DecimalU64(9),
        groups: vec![ready_group.clone(), placeholder.clone()],
        layout: VoiceCollectionLayout {
            multi_server: MultiServerLayout {
                enabled: true,
                max_visible_servers: 3,
                max_visible_users_per_group: 5,
                max_visible_users_total: 12,
            },
            max_visible_users: 8,
            scale: 1.0,
            activity_feed_enabled: true,
            overflow_server_count: 1,
            height_priority_keys: vec![ts6_key.clone(), ts3_key.clone()],
        },
    };
    let wire = serde_json::to_value(&collection).unwrap();
    assert_eq!(wire["viewEpoch"], json!("4"));
    assert_eq!(wire["collectionRevision"], json!("9"));
    assert_eq!(
        wire["groups"][0]["key"],
        json!({"source": "ts6", "connectionId": "2"})
    );
    assert_eq!(wire["groups"][0]["snapshot"]["sessionId"], json!("7"));
    assert_eq!(wire["groups"][0]["snapshot"]["revision"], json!("3"));
    assert_eq!(wire["groups"][0]["snapshot"]["connectionId"], json!("2"));
    assert_eq!(wire["groups"][0]["snapshot"]["selfClientId"], json!("42"));
    assert_eq!(wire["groups"][0]["sequence"], json!("5"));
    assert_eq!(wire["groups"][0]["micEvidence"], json!("high"));
    assert_eq!(wire["groups"][0]["reconnecting"], json!(false));
    assert_eq!(wire["groups"][1]["micEvidence"], json!("none"));
    assert_eq!(wire["groups"][1]["reconnecting"], json!(true));
    assert_eq!(
        wire["groups"][1]["snapshot"]["syncState"],
        json!("invalidated")
    );
    assert_eq!(wire["groups"][1]["snapshot"]["members"], json!([]));
    assert_eq!(
        wire["layout"]["multiServer"],
        json!({
            "enabled": true,
            "maxVisibleServers": 3,
            "maxVisibleUsersPerGroup": 5,
            "maxVisibleUsersTotal": 12
        })
    );
    assert_eq!(wire["layout"]["overflowServerCount"], json!(1));
    assert_eq!(
        wire["layout"]["heightPriorityKeys"],
        json!([
            {"source": "ts6", "connectionId": "2"},
            {"source": "ts3", "connectionId": "11"}
        ])
    );
    for snake in [
        "view_epoch",
        "collection_revision",
        "mic_evidence",
        "height_priority_keys",
        "overflow_server_count",
    ] {
        assert!(wire.get(snake).is_none());
        assert!(wire["layout"].get(snake).is_none());
    }
    assert_eq!(
        serde_json::from_value::<VoiceCollectionSnapshot>(wire).unwrap(),
        collection
    );

    assert_eq!(collection.version().view_epoch, DecimalU64(4));
    assert_eq!(
        collection.ordered_keys(),
        vec![ts6_key.clone(), ts3_key.clone()]
    );
    assert_eq!(collection.group_order(&ts3_key), Some(1));
    assert!(ready_group.is_ready());
    assert!(!ready_group.is_reconnecting_placeholder());
    assert!(!placeholder.is_ready());
    assert!(placeholder.is_reconnecting_placeholder());
    assert_eq!(
        ready_group.cursor(),
        VoiceGroupCursor {
            session_id: DecimalU64(7),
            revision: DecimalU64(3),
            sequence: DecimalU64(5),
        }
    );
    assert_eq!(RECONNECTING_PLACEHOLDER_TTL_MS, 2_000);

    let empty = VoiceCollectionSnapshot::default();
    let empty_wire = serde_json::to_value(&empty).unwrap();
    assert_eq!(empty_wire["groups"], json!([]));
    assert_eq!(empty_wire["layout"]["overflowServerCount"], json!(0));
    assert_eq!(empty_wire["layout"]["heightPriorityKeys"], json!([]));
}

#[test]
fn mic_evidence_missing_or_invalid_never_degrades_to_true() {
    assert_eq!(MicEvidence::default(), MicEvidence::None);
    for value in ["high", "medium", "none"] {
        let decoded: MicEvidence = serde_json::from_value(json!(value)).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), json!(value));
    }
    for invalid in [
        json!(true),
        json!(false),
        json!(1),
        json!("unknown"),
        json!(null),
    ] {
        assert!(serde_json::from_value::<MicEvidence>(invalid).is_err());
    }

    let group_without_mic = json!({
        "key": {"source": "ts6", "connectionId": "2"},
        "snapshot": {
            "sessionId": "7", "source": "ts6", "connectionId": "2", "selfClientId": null,
            "syncState": "ready", "revision": "1", "serverName": null, "channelId": null,
            "channelName": null, "members": [], "updatedAtMs": 0
        },
        "sequence": "0",
        "reconnecting": false
    });
    let decoded: VoiceCollectionGroup = serde_json::from_value(group_without_mic).unwrap();
    assert_eq!(decoded.mic_evidence, MicEvidence::None);
    assert!(decoded.is_ready());
}

#[test]
fn collection_events_delta_and_activity_route_connection_ownership() {
    let ts6_key = key(ConnectionSource::Ts6, 2);
    let placeholder = VoiceCollectionGroup {
        key: ts6_key.clone(),
        snapshot: VoiceCollectionGroupSnapshot {
            session_id: DecimalU64(9),
            source: ConnectionSource::Ts6,
            connection_id: DecimalU64(2),
            sync_state: SyncState::Invalidated,
            revision: DecimalU64(1),
            ..VoiceCollectionGroupSnapshot::default()
        },
        sequence: DecimalU64(0),
        mic_evidence: MicEvidence::None,
        reconnecting: true,
    };
    let event = VoiceCollectionEvent {
        view_epoch: DecimalU64(3),
        collection_revision: DecimalU64(7),
        keys: vec![ts6_key.clone()],
        added_groups: Vec::new(),
        updated_groups: vec![placeholder],
        layout: VoiceCollectionLayout::default(),
    };
    let wire = serde_json::to_value(&event).unwrap();
    assert_eq!(wire["viewEpoch"], json!("3"));
    assert_eq!(wire["collectionRevision"], json!("7"));
    assert_eq!(
        wire["keys"],
        json!([{"source": "ts6", "connectionId": "2"}])
    );
    assert_eq!(wire["addedGroups"], json!([]));
    assert_eq!(wire["updatedGroups"][0]["reconnecting"], json!(true));
    assert_eq!(wire["layout"]["maxVisibleUsers"], json!(8));
    assert_eq!(
        serde_json::from_value::<VoiceCollectionEvent>(wire).unwrap(),
        event
    );

    let group_updated = VoiceCollectionDeltaEvent {
        view_epoch: DecimalU64(3),
        collection_revision: DecimalU64(7),
        key: ts6_key.clone(),
        session_id: DecimalU64(9),
        revision: DecimalU64(2),
        sequence: DecimalU64(4),
        kind: VoiceCollectionDeltaKind::GroupUpdated,
        source: Some(ConnectionSource::Ts6),
        server_label: Some("主服".into()),
        member_id: None,
        patch: None,
        member: None,
        mic_evidence: Some(MicEvidence::Medium),
        timestamp_ms: 123,
    };
    let wire = serde_json::to_value(&group_updated).unwrap();
    assert_eq!(wire["viewEpoch"], json!("3"));
    assert_eq!(wire["collectionRevision"], json!("7"));
    assert_eq!(wire["key"], json!({"source": "ts6", "connectionId": "2"}));
    assert_eq!(wire["sessionId"], json!("9"));
    assert_eq!(wire["revision"], json!("2"));
    assert_eq!(wire["sequence"], json!("4"));
    assert_eq!(wire["kind"], json!("group_updated"));
    assert_eq!(wire["micEvidence"], json!("medium"));
    assert!(wire.get("memberId").is_none());
    assert!(wire.get("patch").is_none());
    assert!(wire.get("member").is_none());
    assert_eq!(
        serde_json::from_value::<VoiceCollectionDeltaEvent>(wire).unwrap(),
        group_updated
    );

    let member_delta = VoiceCollectionDeltaEvent {
        kind: VoiceCollectionDeltaKind::TalkChanged,
        member_id: Some("ts6:2:42".into()),
        patch: Some(VoiceMemberPatch {
            talk_status: Some(TalkStatus::Talking),
            ..VoiceMemberPatch::default()
        }),
        mic_evidence: None,
        ..group_updated.clone()
    };
    let wire = serde_json::to_value(&member_delta).unwrap();
    assert_eq!(wire["kind"], json!("talk_changed"));
    assert_eq!(wire["revision"], json!("2"));
    assert_eq!(wire["sequence"], json!("4"));
    assert_eq!(wire["memberId"], json!("ts6:2:42"));
    assert_eq!(wire["patch"]["talkStatus"], json!("talking"));
    assert!(wire.get("micEvidence").is_none());

    let legacy_delta = VoiceDeltaEvent {
        session_id: DecimalId(7),
        revision: 1,
        sequence: 2,
        kind: VoiceDeltaKind::TalkChanged,
        member_id: "mock:1:42".into(),
        patch: Some(VoiceMemberPatch {
            input_muted: Some(false),
            ..VoiceMemberPatch::default()
        }),
        member: None,
        timestamp_ms: 3,
        ..VoiceDeltaEvent::default()
    };
    let wire = serde_json::to_value(&legacy_delta).unwrap();
    assert_eq!(
        wire,
        json!({
            "sessionId": "7", "revision": 1, "sequence": 2, "kind": "talk_changed",
            "memberId": "mock:1:42", "timestampMs": 3,
            "patch": {"inputMuted": false}
        })
    );
    assert_eq!(
        serde_json::from_value::<VoiceDeltaEvent>(wire).unwrap(),
        legacy_delta
    );

    let routed_delta = VoiceDeltaEvent {
        view_epoch: Some(DecimalU64(3)),
        collection_revision: Some(DecimalU64(7)),
        connection_key: Some(ts6_key.clone()),
        source: Some(ConnectionSource::Ts6),
        server_label: Some("主服".into()),
        ..legacy_delta
    };
    let wire = serde_json::to_value(&routed_delta).unwrap();
    assert_eq!(wire["viewEpoch"], json!("3"));
    assert_eq!(wire["collectionRevision"], json!("7"));
    assert_eq!(
        wire["connectionKey"],
        json!({"source": "ts6", "connectionId": "2"})
    );
    assert_eq!(wire["source"], json!("ts6"));
    assert_eq!(wire["serverLabel"], json!("主服"));
    assert_eq!(
        serde_json::from_value::<VoiceDeltaEvent>(wire).unwrap(),
        routed_delta
    );

    let legacy_activity: VoiceActivityEvent = ChannelActivityEvent {
        event_id: "e1".into(),
        session_id: DecimalId(7),
        source: DataSourceKind::Ts6,
        kind: ActivityKind::Join,
        member_id: "ts6:2:42".into(),
        nickname: "Alice".into(),
        reason: "joined".into(),
        timestamp_ms: 3,
        ..ChannelActivityEvent::default()
    };
    assert_eq!(
        serde_json::to_value(&legacy_activity).unwrap(),
        json!({
            "eventId": "e1", "sessionId": "7", "source": "ts6", "kind": "join",
            "memberId": "ts6:2:42", "nickname": "Alice", "reason": "joined",
            "timestampMs": 3
        })
    );

    let routed_activity = ChannelActivityEvent {
        view_epoch: Some(DecimalU64(3)),
        collection_revision: Some(DecimalU64(7)),
        connection_key: Some(ts6_key),
        revision: Some(DecimalU64(2)),
        sequence: Some(DecimalU64(4)),
        server_label: Some("主服".into()),
        ..legacy_activity
    };
    let wire = serde_json::to_value(&routed_activity).unwrap();
    assert_eq!(wire["viewEpoch"], json!("3"));
    assert_eq!(wire["collectionRevision"], json!("7"));
    assert_eq!(
        wire["connectionKey"],
        json!({"source": "ts6", "connectionId": "2"})
    );
    assert_eq!(wire["revision"], json!("2"));
    assert_eq!(wire["sequence"], json!("4"));
    assert_eq!(wire["serverLabel"], json!("主服"));
    assert_eq!(
        serde_json::from_value::<VoiceActivityEvent>(wire).unwrap(),
        routed_activity
    );
}

#[test]
fn local_recovery_tokens_and_cursors_prevent_regression() {
    let connection = key(ConnectionSource::Ts3, 11);
    let request = VoiceGroupRecoveryRequest {
        token: DecimalU64(5),
        view_epoch: DecimalU64(3),
        collection_revision: DecimalU64(7),
        key: connection.clone(),
        admission: DecimalU64(4),
        known_cursor: VoiceGroupCursor {
            session_id: DecimalU64(10),
            revision: DecimalU64(2),
            sequence: DecimalU64(8),
        },
    };
    let mut snapshot = sample_snapshot(10, 2, ConnectionSource::Ts3, 11);
    snapshot.sync_state = SyncState::Invalidated;
    snapshot.members.clear();
    let group = VoiceCollectionGroup {
        key: connection.clone(),
        snapshot,
        sequence: DecimalU64(8),
        mic_evidence: MicEvidence::None,
        reconnecting: true,
    };
    let response = VoiceGroupRecoveryResponse {
        token: DecimalU64(5),
        view_epoch: DecimalU64(3),
        collection_revision: DecimalU64(7),
        key: connection.clone(),
        admission: DecimalU64(4),
        group: Some(group.clone()),
    };
    let wire = serde_json::to_value(&request).unwrap();
    assert_eq!(wire["token"], json!("5"));
    assert_eq!(wire["viewEpoch"], json!("3"));
    assert_eq!(wire["collectionRevision"], json!("7"));
    assert_eq!(wire["key"], json!({"source": "ts3", "connectionId": "11"}));
    assert_eq!(wire["admission"], json!("4"));
    assert_eq!(wire["knownCursor"]["sessionId"], json!("10"));
    assert_eq!(wire["knownCursor"]["revision"], json!("2"));
    assert_eq!(wire["knownCursor"]["sequence"], json!("8"));
    assert_eq!(
        serde_json::from_value::<VoiceGroupRecoveryRequest>(wire).unwrap(),
        request
    );
    assert!(request.accepts(&response));
    assert!(!request.is_superseded_by(&group));
    assert!(!response.is_regression_against(&request.known_cursor));

    let mut stale_response = response.clone();
    stale_response.token = DecimalU64(6);
    assert!(!request.accepts(&stale_response));
    stale_response.token = DecimalU64(5);
    stale_response.key = key(ConnectionSource::Ts3, 12);
    assert!(!request.accepts(&stale_response));
    stale_response.key = connection.clone();
    stale_response.admission = DecimalU64(3);
    assert!(!request.accepts(&stale_response));

    let newer_current = VoiceGroupCursor {
        session_id: DecimalU64(10),
        revision: DecimalU64(3),
        sequence: DecimalU64(0),
    };
    assert!(response.is_regression_against(&newer_current));
    let older_current = VoiceGroupCursor {
        session_id: DecimalU64(9),
        revision: DecimalU64(u64::MAX),
        sequence: DecimalU64(u64::MAX),
    };
    assert!(!response.is_regression_against(&older_current));
    let higher_session = VoiceCollectionGroup {
        key: connection.clone(),
        snapshot: sample_snapshot(11, 1, ConnectionSource::Ts3, 11),
        sequence: DecimalU64(0),
        mic_evidence: MicEvidence::None,
        reconnecting: false,
    };
    assert!(request.is_superseded_by(&higher_session));
    assert!(!request.is_superseded_by(&group));

    let removed = VoiceGroupRecoveryResponse {
        group: None,
        ..response
    };
    assert_eq!(removed.cursor(), None);
    assert!(!removed.is_regression_against(&newer_current));

    let barrier = VoiceCollectionRemovalBarrier {
        view_epoch: DecimalU64(3),
        key: connection,
        removal_collection_revision: DecimalU64(8),
    };
    let wire = serde_json::to_value(&barrier).unwrap();
    assert_eq!(
        wire,
        json!({
            "viewEpoch": "3",
            "key": {"source": "ts3", "connectionId": "11"},
            "removalCollectionRevision": "8"
        })
    );
    assert_eq!(
        serde_json::from_value::<VoiceCollectionRemovalBarrier>(wire).unwrap(),
        barrier
    );
}

#[test]
fn connection_management_projection_sorts_numerically_without_secrets() {
    let mut list = VoiceConnectionsSnapshot {
        connections: vec![
            VoiceConnectionStatus {
                key: key(ConnectionSource::Ts6, 10),
                server_name: Some("Main".into()),
                in_server: true,
                sync_state: SyncState::Ready,
                selected: true,
                hidden: false,
                reconnecting: false,
            },
            VoiceConnectionStatus {
                key: key(ConnectionSource::Ts3, 2),
                server_name: None,
                in_server: false,
                sync_state: SyncState::Syncing,
                selected: false,
                hidden: true,
                reconnecting: false,
            },
            VoiceConnectionStatus {
                key: key(ConnectionSource::Ts6, 1),
                server_name: None,
                in_server: true,
                sync_state: SyncState::Invalidated,
                selected: false,
                hidden: false,
                reconnecting: true,
            },
        ],
    };
    list.sort_by_connection_id();
    let ids: Vec<u64> = list
        .connections
        .iter()
        .map(|connection| connection.key.connection_id.0)
        .collect();
    assert_eq!(ids, vec![1, 2, 10]);

    let wire = serde_json::to_value(&list).unwrap();
    assert_eq!(wire["connections"][0]["key"]["connectionId"], json!("1"));
    assert_eq!(wire["connections"][1]["key"]["connectionId"], json!("2"));
    assert_eq!(wire["connections"][2]["key"]["connectionId"], json!("10"));
    assert_eq!(wire["connections"][0]["serverName"], Value::Null);
    assert_eq!(wire["connections"][0]["reconnecting"], json!(true));
    assert_eq!(wire["connections"][0]["syncState"], json!("invalidated"));
    assert_eq!(
        wire["connections"][1],
        json!({
            "key": {"source": "ts3", "connectionId": "2"},
            "serverName": null, "inServer": false, "syncState": "syncing",
            "selected": false, "hidden": true, "reconnecting": false
        })
    );
    let text = wire.to_string();
    for forbidden in [
        "serverUid",
        "server_uid",
        "address",
        "transportId",
        "127.0.0.1",
    ] {
        assert!(!text.contains(forbidden));
    }
    assert_eq!(
        serde_json::from_value::<VoiceConnectionsSnapshot>(wire).unwrap(),
        list
    );

    let request = SetVoiceConnectionHiddenRequest {
        key: key(ConnectionSource::Mock, 1),
        hidden: true,
    };
    assert_eq!(
        serde_json::to_value(request).unwrap(),
        json!({
            "key": {"source": "mock", "connectionId": "1"},
            "hidden": true
        })
    );
}
