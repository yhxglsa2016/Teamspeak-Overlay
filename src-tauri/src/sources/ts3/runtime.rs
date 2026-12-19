//! 将已校验的 Bridge 事件转换为统一语音模型。

use std::{collections::HashSet, sync::Arc};

use crate::{
    domain::{
        ChannelMember, DataSourceKind, DecimalId, PatchField, SyncState, TalkStatus, Ts3Status,
        VoiceDeltaEvent, VoiceDeltaKind, VoiceMemberPatch, VoiceSnapshot,
    },
    sources::{arbiter::ResyncReason, coordinator::SourceCoordinator},
    voice::StoreError,
};

use super::{protocol as wire, BridgeEvent};

pub(crate) struct Ts3Runtime {
    coordinator: Arc<SourceCoordinator>,
    status: Ts3Status,
    handshakes: usize,
    bridge_session: Option<String>,
    voice_session: Option<(u64, u64, u64)>,
}

impl Ts3Runtime {
    pub(crate) fn new(coordinator: Arc<SourceCoordinator>) -> Self {
        Self {
            coordinator,
            status: Ts3Status::default(),
            handshakes: 0,
            bridge_session: None,
            voice_session: None,
        }
    }

    pub(crate) fn consume(&mut self, event: BridgeEvent) {
        if let Err(error) = self.apply(event) {
            tracing::warn!(%error, "同步 TS3 数据源失败");
        }
    }

    fn apply(&mut self, event: BridgeEvent) -> Result<(), StoreError> {
        match event {
            BridgeEvent::Listening { port } => {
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
                self.bridge_session = Some(bridge_session_id);
                self.voice_session = None;
                self.status.plugin_authenticated = true;
                self.status.plugin_version = Some(plugin_version);
                self.status.in_server = false;
                self.status.syncing = false;
                self.status.ready = false;
            }
            BridgeEvent::Synchronizing { bridge_session_id }
                if self.is_current(&bridge_session_id) =>
            {
                self.status.syncing = true;
                self.status.ready = false;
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
                self.bridge_session = None;
                self.voice_session = None;
                self.status.plugin_authenticated = false;
                self.status.plugin_version = None;
                self.status.in_server = false;
                self.status.syncing = false;
                self.status.ready = false;
            }
            _ => return Ok(()),
        }
        self.status.plugin_connected = self.status.plugin_authenticated || self.handshakes > 0;
        self.coordinator.update_ts3_status(self.status.clone())?;
        Ok(())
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
                    return Ok(());
                }
                VoiceDeltaKind::MemberJoined
            }
            wire::DeltaKind::MemberLeft => VoiceDeltaKind::MemberLeft,
        };
        self.coordinator.accept_ts3_delta(
            VoiceDeltaEvent {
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
            },
            payload.reason,
        )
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
