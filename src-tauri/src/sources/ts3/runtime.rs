//! 将已校验的 Bridge 事件转换为统一语音模型。

use std::{collections::HashSet, sync::Arc};

use crate::{
    avatar::{AvatarScope, AvatarService},
    domain::{
        BridgeProtocolVersion, ChannelMember, DataSourceKind, DecimalId, DecimalU64, MicEvidence,
        PatchField, SyncState, TalkStatus, Ts3Status, VoiceCollectionGroup, VoiceDeltaEvent,
        VoiceDeltaKind, VoiceMemberPatch, VoiceSnapshot,
    },
    sources::{
        arbiter::{legacy_member_change, ResyncReason},
        coordinator::SourceCoordinator,
    },
    voice::{
        ActivityDelivery, ConnectionChange, ConnectionSnapshotInput, MemberChange, StoreError,
        Ts3ConnectionUpdate,
    },
};

use super::{
    protocol as wire,
    session::{V2Change, V2Update},
    BridgeEvent,
};

pub(crate) struct Ts3Runtime {
    coordinator: Arc<SourceCoordinator>,
    avatars: Arc<AvatarService>,
    status: Ts3Status,
    handshakes: usize,
    collection_mode: bool,
    bridge_session: Option<String>,
    voice_session: Option<(u64, u64, u64)>,
}

impl Ts3Runtime {
    pub(crate) fn new(coordinator: Arc<SourceCoordinator>, avatars: Arc<AvatarService>) -> Self {
        Self {
            coordinator,
            avatars,
            status: Ts3Status::default(),
            handshakes: 0,
            collection_mode: false,
            bridge_session: None,
            voice_session: None,
        }
    }

    pub(crate) fn consume(&mut self, event: BridgeEvent) {
        let publication = self.avatars.publication();
        let Ok(_guard) = publication.lock() else {
            return;
        };
        if let Err(error) = self.apply(event) {
            tracing::warn!(%error, "同步 TS3 数据源失败");
        }
    }

    fn apply(&mut self, event: BridgeEvent) -> Result<(), StoreError> {
        let mut disconnect = false;
        match event {
            BridgeEvent::Listening { port } => {
                self.avatars.invalidate_connection(None);
                disconnect = true;
                self.handshakes = 0;
                self.bridge_session = None;
                self.voice_session = None;
                self.status = Ts3Status {
                    port: Some(port),
                    server_listening: true,
                    ..Ts3Status::default()
                };
            }
            BridgeEvent::Stopped => {
                self.avatars.invalidate_connection(None);
                disconnect = true;
                self.handshakes = 0;
                self.bridge_session = None;
                self.voice_session = None;
                self.status = Ts3Status::default();
            }
            BridgeEvent::HandshakeStarted | BridgeEvent::HandshakeFinished => {
                if event == BridgeEvent::HandshakeStarted {
                    self.handshakes += 1;
                } else {
                    self.handshakes = self.handshakes.saturating_sub(1);
                }
                // 旁路握手只更新待认证计数。活跃连接的分片同步保留原仲裁缓存。
                if self.bridge_session.is_some() {
                    return Ok(());
                }
            }
            BridgeEvent::Authenticated {
                bridge_session_id,
                plugin_version,
            } => {
                self.avatars.invalidate_connection(None);
                self.collection_mode = false;
                self.bridge_session = Some(bridge_session_id);
                self.voice_session = None;
                self.status.bridge_protocol_version = Some(BridgeProtocolVersion::V1);
                self.status.ready_connection_count = 0;
                self.status.plugin_authenticated = true;
                self.status.plugin_version = Some(plugin_version);
                self.status.in_server = false;
                self.status.syncing = false;
                self.status.ready = false;
            }
            BridgeEvent::AuthenticatedV2 {
                bridge_session_id,
                plugin_version,
            } => {
                self.avatars.invalidate_connection(None);
                self.collection_mode = true;
                self.bridge_session = Some(bridge_session_id);
                self.voice_session = None;
                self.status = Ts3Status {
                    port: self.status.port,
                    server_listening: self.status.server_listening,
                    plugin_authenticated: true,
                    plugin_version: Some(plugin_version),
                    bridge_protocol_version: Some(BridgeProtocolVersion::V2),
                    syncing: true,
                    ..Ts3Status::default()
                };
            }
            BridgeEvent::V2Update {
                bridge_session_id,
                update,
            } if self.collection_mode && self.is_current(&bridge_session_id) => {
                return self.update_v2(update);
            }
            BridgeEvent::V2Delta {
                bridge_session_id,
                connection_id,
                payload,
            } if self.collection_mode && self.is_current(&bridge_session_id) => {
                return self.delta_v2(connection_id, payload);
            }
            BridgeEvent::Synchronizing { bridge_session_id }
                if self.is_current(&bridge_session_id) =>
            {
                self.status.syncing = true;
                self.status.ready = false;
                self.status.ready_connection_count = 0;
                return self.coordinator.mark_ts3_synchronizing(self.status.clone());
            }
            BridgeEvent::Snapshot {
                bridge_session_id,
                voice_session_id,
                payload,
            } if self.is_current(&bridge_session_id) => {
                return self.snapshot(voice_session_id, payload);
            }
            BridgeEvent::Delta {
                bridge_session_id,
                voice_session_id,
                payload,
            } if self.is_current(&bridge_session_id) && self.status.ready => {
                if let Some((current, connection, self_client)) = self.voice_session {
                    if current == voice_session_id {
                        return self.delta(connection, self_client, payload);
                    }
                }
                return Ok(());
            }
            BridgeEvent::Disconnected { bridge_session_id }
                if self.is_current(&bridge_session_id) =>
            {
                disconnect = true;
                self.avatars.invalidate_connection(None);
                self.bridge_session = None;
                self.voice_session = None;
                self.status.bridge_protocol_version = None;
                self.status.ready_connection_count = 0;
                self.status.plugin_authenticated = false;
                self.status.plugin_version = None;
                self.status.in_server = false;
                self.status.syncing = false;
                self.status.ready = false;
            }
            _ => return Ok(()),
        }
        self.status.plugin_connected = self.status.plugin_authenticated || self.handshakes > 0;
        if self.collection_mode {
            self.coordinator.apply_ts3_connections(
                self.status.clone(),
                Vec::new(),
                disconnect.then_some(None),
                disconnect,
            )
        } else {
            self.coordinator.update_ts3_status(self.status.clone())?;
            Ok(())
        }
    }

    fn update_v2(&mut self, update: V2Update) -> Result<(), StoreError> {
        if let Some(syncing) = update.syncing {
            self.status.syncing = syncing;
        }
        let now = self.coordinator.current_time_ms();
        let store = self.coordinator.store();
        let mut hints = Vec::new();
        let mut changes = Vec::with_capacity(update.changes.len());
        for (id, change) in update.changes {
            if !matches!(change, V2Change::Mic(_)) {
                if let Some(group) = store.ts3_connection_baseline(id)? {
                    self.avatars.invalidate_connection(Some(&group.key));
                }
            }
            let mut connection_hints = Vec::new();
            let change = match change {
                V2Change::Ready(voice_session, payload, mic) => Ts3ConnectionUpdate::Snapshot {
                    voice_session: Some(voice_session),
                    input: ConnectionSnapshotInput {
                        in_server: true,
                        self_client_id: Some(DecimalU64(payload.self_client_id)),
                        channel_id: Some(DecimalU64(payload.channel_id)),
                        server_name: payload.server_name,
                        channel_name: payload.channel_name,
                        sync_state: SyncState::Ready,
                        mic_evidence: map_mic(mic),
                        timestamp_ms: payload.updated_at_ms,
                        members: payload
                            .members
                            .into_iter()
                            .map(|mut member| {
                                if let Some(hint) = member.avatar_cache_hint.take() {
                                    connection_hints.push((member.client_id, hint));
                                }
                                map_member(id, payload.self_client_id, member)
                            })
                            .collect(),
                    },
                },
                V2Change::Unavailable(syncing) => Ts3ConnectionUpdate::Snapshot {
                    voice_session: None,
                    input: ConnectionSnapshotInput {
                        in_server: true,
                        sync_state: if syncing {
                            SyncState::Syncing
                        } else {
                            SyncState::Invalidated
                        },
                        timestamp_ms: now,
                        ..ConnectionSnapshotInput::default()
                    },
                },
                V2Change::Removed => Ts3ConnectionUpdate::Remove,
                V2Change::Mic(evidence) => {
                    self.coordinator.apply_ts3_connection_delta(
                        id,
                        |_, _| Some(ConnectionChange::MicEvidence(map_mic(evidence))),
                        now,
                    )?;
                    continue;
                }
            };
            if !connection_hints.is_empty() {
                hints.push((id, connection_hints));
            }
            changes.push((id, change));
        }
        if changes.is_empty() && update.focus.is_none() && update.syncing.is_none() {
            return Ok(());
        }
        self.coordinator.apply_ts3_connections(
            self.status.clone(),
            changes,
            update.focus,
            false,
        )?;
        for (id, connection_hints) in hints {
            if let Some(group) = store.ts3_connection_baseline(id)? {
                for (client, hint) in connection_hints {
                    self.queue_avatar(avatar_scope(&group, client), hint);
                }
            }
        }
        Ok(())
    }

    fn delta_v2(
        &self,
        connection_id: u64,
        mut payload: wire::DeltaPayload,
    ) -> Result<(), StoreError> {
        let store = self.coordinator.store();
        let Some(group) = store
            .ts3_connection_baseline(connection_id)?
            .filter(VoiceCollectionGroup::is_ready)
        else {
            return Ok(());
        };
        let Some(self_client) = group.snapshot.self_client_id else {
            return Ok(());
        };
        let client = payload.client_id;
        let hint = match payload.kind {
            wire::DeltaKind::MemberJoined => payload
                .member
                .as_mut()
                .and_then(|member| member.avatar_cache_hint.take())
                .map(Some),
            wire::DeltaKind::MemberLeft if client == self_client.0 => return Ok(()),
            wire::DeltaKind::MemberLeft => Some(None),
            _ => payload
                .properties
                .as_mut()
                .and_then(|patch| patch.avatar_cache_hint.take()),
        };
        let reported_reason = payload.reason.take();
        // The plugin emits fixed movement reasons. Bridge text stays out of activity metadata.
        let reason = match reported_reason.as_deref() {
            Some(reason @ ("moved" | "timeout" | "kick_channel" | "kick_server" | "ban")) => {
                Some(reason)
            }
            _ => None,
        };
        let time = payload.timestamp_ms;
        let Some(mut delta) = map_delta(group.key.connection_id.0, self_client.0, payload) else {
            return Ok(());
        };
        let scope = avatar_scope(&group, client);
        if hint.is_some() {
            // A replacement reserves its slot below and compares against the old bytes.
            if hint == Some(None) {
                self.avatars.invalidate(&scope);
            }
            if let Some(patch) = &mut delta.patch {
                patch.avatar_hash = PatchField::Null;
            }
        }
        if let Some(change) = legacy_member_change(&delta, reason) {
            self.coordinator.apply_ts3_connection_delta(
                connection_id,
                |_, _| Some(ConnectionChange::Member(change)),
                time,
            )?;
            if let Some(Some(hint)) = hint {
                self.queue_avatar(scope, hint);
            }
        }
        Ok(())
    }

    fn queue_avatar(&self, scope: AvatarScope, hint: String) {
        let store = self.coordinator.store();
        let Some(refresh) = self
            .avatars
            .refresh(Arc::clone(&store), scope.clone(), hint)
        else {
            self.avatars.invalidate(&scope);
            return;
        };
        let avatars = Arc::clone(&self.avatars);
        let coordinator = Arc::clone(&self.coordinator);
        tauri::async_runtime::spawn(async move {
            let Some(version) = refresh.await else { return };
            let publication = avatars.publication();
            let Ok(_guard) = publication.lock() else {
                return;
            };
            if !avatars.has_version(&scope, &version) {
                return;
            }
            if let Err(error) =
                publish_avatar(&store, scope, version, coordinator.current_time_ms())
            {
                tracing::warn!(%error, "提交 TS3 头像版本失败");
            }
        });
    }

    fn is_current(&self, bridge_session_id: &str) -> bool {
        self.bridge_session.as_deref() == Some(bridge_session_id)
    }

    fn snapshot(
        &mut self,
        voice_session_id: u64,
        payload: wire::SnapshotPayload,
    ) -> Result<(), StoreError> {
        let (connection, self_client) = (payload.connection_id, payload.self_client_id);
        let mut ids = HashSet::new();
        self.status.in_server = connection != 0 && self_client != 0;
        self.status.ready = self.status.in_server
            && payload.sync_state == wire::SyncState::Ready
            && payload.channel_id != 0
            && payload
                .members
                .iter()
                .all(|member| member.client_id != 0 && ids.insert(member.client_id))
            && ids.contains(&self_client);
        self.status.ready_connection_count = u64::from(self.status.ready);
        self.status.syncing = !self.status.ready
            && (self.status.in_server || payload.sync_state == wire::SyncState::Syncing);
        if !self.status.ready {
            self.voice_session = None;
            self.coordinator.update_ts3_status(self.status.clone())?;
            return Ok(());
        }

        let reset = self
            .voice_session
            .and_then(|(previous, previous_connection, _)| {
                if previous_connection != connection {
                    Some(ResyncReason::ServerTabChanged)
                } else if previous != voice_session_id {
                    Some(ResyncReason::SelfChannelChanged)
                } else {
                    None
                }
            });
        let members = payload
            .members
            .into_iter()
            .map(|member| map_member(connection, self_client, member))
            .collect();

        self.coordinator.accept_ts3_snapshot(
            self.status.clone(),
            VoiceSnapshot {
                source: DataSourceKind::Ts3,
                connection_id: Some(DecimalId(connection)),
                self_client_id: Some(DecimalId(self_client)),
                sync_state: SyncState::Ready,
                server_name: payload.server_name,
                channel_id: Some(DecimalId(payload.channel_id)),
                channel_name: payload.channel_name,
                members,
                updated_at_ms: payload.updated_at_ms,
                ..VoiceSnapshot::default()
            },
            reset,
        )?;
        self.voice_session = Some((voice_session_id, connection, self_client));
        Ok(())
    }

    fn delta(
        &self,
        connection: u64,
        self_client: u64,
        payload: wire::DeltaPayload,
    ) -> Result<(), StoreError> {
        let reason = payload.reason.clone();
        if let Some(delta) = map_delta(connection, self_client, payload) {
            self.coordinator.accept_ts3_delta(delta, reason)?;
        }
        Ok(())
    }
}

fn avatar_scope(group: &VoiceCollectionGroup, client: u64) -> AvatarScope {
    AvatarScope {
        connection: group.key.clone(),
        session: group.snapshot.session_id.0,
        member: format!("ts3:{}:{client}", group.key.connection_id.0),
    }
}

fn publish_avatar(
    store: &crate::voice::VoiceStateStore,
    scope: AvatarScope,
    version: String,
    now: u64,
) -> Result<(), StoreError> {
    let Some(group) = store.connection_baseline(&scope.connection)? else {
        return Ok(());
    };
    if group.snapshot.session_id.0 == scope.session {
        store.apply_connection_delta(
            &scope.connection,
            group.cursor(),
            ConnectionChange::Member(MemberChange::Update {
                member_id: scope.member,
                patch: VoiceMemberPatch {
                    avatar_hash: PatchField::Value(version),
                    ..VoiceMemberPatch::default()
                },
            }),
            now.max(group.snapshot.updated_at_ms),
            ActivityDelivery::Silent,
        )?;
    }
    Ok(())
}

fn map_delta(
    connection: u64,
    self_client: u64,
    payload: wire::DeltaPayload,
) -> Option<VoiceDeltaEvent> {
    let mut patch = payload.properties.map(map_patch);
    let kind = match payload.kind {
        wire::DeltaKind::Talk => {
            patch
                .get_or_insert_with(VoiceMemberPatch::default)
                .talk_status = payload.talk_status.map(map_talk);
            VoiceDeltaKind::TalkChanged
        }
        wire::DeltaKind::MemberUpdate => VoiceDeltaKind::MemberUpdated,
        wire::DeltaKind::MemberJoined => {
            if payload.client_id == 0
                || payload.client_id == self_client
                || !payload
                    .member
                    .as_ref()
                    .is_some_and(|member| member.client_id == payload.client_id)
            {
                return None;
            }
            VoiceDeltaKind::MemberJoined
        }
        wire::DeltaKind::MemberLeft => VoiceDeltaKind::MemberLeft,
    };
    Some(VoiceDeltaEvent {
        session_id: DecimalId::default(),
        revision: 0,
        sequence: 0,
        kind,
        member_id: format!("ts3:{connection}:{}", payload.client_id),
        patch,
        member: payload
            .member
            .map(|member| map_member(connection, self_client, member)),
        timestamp_ms: payload.timestamp_ms,
        view_epoch: None,
        collection_revision: None,
        connection_key: None,
        source: None,
        server_label: None,
    })
}

fn map_mic(evidence: wire::v2::MicEvidence) -> MicEvidence {
    match evidence {
        wire::v2::MicEvidence::High => MicEvidence::High,
        wire::v2::MicEvidence::Medium | wire::v2::MicEvidence::None => MicEvidence::None,
    }
}

fn map_member(connection: u64, self_client: u64, member: wire::SnapshotMember) -> ChannelMember {
    ChannelMember {
        id: format!("ts3:{connection}:{}", member.client_id),
        nickname: member.nickname,
        is_self: member.client_id == self_client,
        talk_status: map_talk(member.talk_status),
        input_muted: member.input_muted,
        output_muted: member.output_muted,
        input_hardware_disabled: member.input_hardware_disabled,
        away: member.away,
        is_recording: member.is_recording,
        priority_speaker: member.priority_speaker,
        talk_started_at_ms: member.talk_started_at_ms,
        last_talk_ended_at_ms: member.last_talk_ended_at_ms,
        avatar_hash: None,
        avatar_url: None,
    }
}

fn map_patch(patch: wire::MemberPatch) -> VoiceMemberPatch {
    VoiceMemberPatch {
        nickname: patch.nickname,
        talk_status: patch.talk_status.map(map_talk),
        input_muted: patch.input_muted,
        output_muted: patch.output_muted,
        input_hardware_disabled: patch.input_hardware_disabled,
        away: patch.away,
        is_recording: patch.is_recording,
        priority_speaker: patch.priority_speaker,
        talk_started_at_ms: map_nullable(patch.talk_started_at_ms),
        last_talk_ended_at_ms: map_nullable(patch.last_talk_ended_at_ms),
        ..VoiceMemberPatch::default()
    }
}

fn map_nullable<T>(field: Option<Option<T>>) -> PatchField<T> {
    match field {
        None => PatchField::Missing,
        Some(None) => PatchField::Null,
        Some(Some(value)) => PatchField::Value(value),
    }
}

fn map_talk(status: wire::TalkStatus) -> TalkStatus {
    match status {
        wire::TalkStatus::Silent => TalkStatus::Silent,
        wire::TalkStatus::Talking => TalkStatus::Talking,
        wire::TalkStatus::Whispering => TalkStatus::Whispering,
    }
}
