use std::collections::BTreeMap;

use serde_json::Value;

use crate::domain::{
    ChannelMember, DataSourceKind, DecimalId, MicEvidence, SyncState, TalkStatus, VoiceSnapshot,
};

use super::protocol::{
    parse_frame, parse_json, AuthConnectionStatusField, AuthResponse, ClientMoved,
    ClientPropertiesUpdated, ClientSelfPropertyUpdated, ConnectStatusChanged, ConnectionSnapshot,
    ConnectionStatus, ParsedFrame, PropertyUpdate, ProtocolError, ProtocolEvent, SelfPropertyFlag,
    TalkStatusChanged,
};

pub const REASON_CHANNEL_JOIN: &str = "ts6_join";
pub const REASON_CHANNEL_LEAVE: &str = "ts6_leave";
pub const REASON_CHANNEL_UPDATE: &str = "ts6_update";

/// Display-side state of the currently selected TS6 connection. The adapter
/// maps this onto `VoiceSnapshot` by pairing it with the store's session id and
/// revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ts6SessionView {
    pub connection_id: Option<DecimalId>,
    pub self_client_id: Option<DecimalId>,
    pub sync_state: SyncState,
    pub server_name: Option<String>,
    pub channel_id: Option<DecimalId>,
    pub channel_name: Option<String>,
    pub members: Vec<ChannelMember>,
    pub updated_at_ms: u64,
}

impl Ts6SessionView {
    pub fn into_snapshot(self, session_id: DecimalId, revision: u64) -> VoiceSnapshot {
        VoiceSnapshot {
            session_id,
            source: DataSourceKind::Ts6,
            connection_id: self.connection_id,
            self_client_id: self.self_client_id,
            sync_state: self.sync_state,
            revision,
            server_name: self.server_name,
            channel_id: self.channel_id,
            channel_name: self.channel_name,
            members: self.members,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

/// Actions the adapter applies to `VoiceStateStore`. Member changes are only
/// emitted while the current connection is `Ready`; resets and full snapshots
/// stay silent during synchronization and self channel switches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOutput {
    Reset(Ts6SessionView),
    Snapshot(Ts6SessionView),
    MemberJoined {
        member: ChannelMember,
        reason: String,
    },
    MemberUpdated {
        member: ChannelMember,
        reason: String,
    },
    MemberLeft {
        member_id: String,
        reason: String,
    },
}

#[derive(Default)]
pub(crate) struct FrameOutput {
    pub legacy: Vec<SessionOutput>,
    pub change: Option<(u64, ConnectionOutput)>,
    pub reauthenticated: bool,
    pub replaced: bool,
}

pub(crate) enum ConnectionOutput {
    Baseline,
    Delta(SessionOutput),
}

#[derive(PartialEq, Eq)]
struct ConnectionHeader {
    phase: Phase,
    self_client_id: Option<u64>,
    server_name: Option<String>,
    channel: Option<u64>,
    channel_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Synchronizing,
    Ready,
}

#[derive(Clone, Debug)]
struct ChannelState {
    name: Option<String>,
    subscribed: Option<bool>,
    listed: bool,
}

#[derive(Clone, Debug)]
struct ClientState {
    avatar: Option<std::sync::Arc<crate::avatar::Ts6Avatar>>,
    id: u64,
    channel_id: Option<u64>,
    nickname: String,
    input_muted: bool,
    // Evidence is cleared on channel changes while row properties stay compatible.
    mic_input_muted: Option<bool>,
    confirmed_talk: bool,
    // Only an explicit `isWhisper: true` start sets this latch; an ordinary
    // talking update or missing/false `isWhisper` never infers whisper.
    confirmed_whisper: bool,
    hardware_evidence: Option<bool>,
    deactivated_evidence: Option<bool>,
    disabled_evidence: Option<bool>,
    output_muted: bool,
    input_hardware: Option<bool>,
    input_deactivated: Option<bool>,
    away: bool,
    is_recording: bool,
    priority_speaker: bool,
    talk_status: TalkStatus,
    talk_started_at_ms: Option<u64>,
    last_talk_ended_at_ms: Option<u64>,
}

impl ClientState {
    fn new(id: u64, channel_id: Option<u64>) -> Self {
        Self {
            id,
            channel_id,
            avatar: None,
            nickname: String::new(),
            input_muted: false,
            mic_input_muted: None,
            confirmed_talk: false,
            confirmed_whisper: false,
            hardware_evidence: None,
            deactivated_evidence: None,
            disabled_evidence: None,
            output_muted: false,
            input_hardware: None,
            input_deactivated: None,
            away: false,
            is_recording: false,
            priority_speaker: false,
            talk_status: TalkStatus::Silent,
            talk_started_at_ms: None,
            last_talk_ended_at_ms: None,
        }
    }

    fn input_hardware_disabled(&self) -> bool {
        self.input_hardware == Some(false) || self.input_deactivated == Some(true)
    }

    fn input_blocked(&self) -> bool {
        self.hardware_evidence == Some(false)
            || self.deactivated_evidence == Some(true)
            || self.disabled_evidence == Some(true)
            || self.mic_input_muted == Some(true)
    }

    fn clear_mic_evidence(&mut self) {
        self.hardware_evidence = None;
        self.deactivated_evidence = None;
        self.disabled_evidence = None;
        self.mic_input_muted = None;
        self.confirmed_talk = false;
        self.confirmed_whisper = false;
    }

    fn revoke_conflicting_talk(&mut self) {
        if self.input_blocked() {
            self.confirmed_talk = false;
        }
    }

    fn apply_common_properties(&mut self, patch: &PropertyUpdate) {
        if let Some(value) = patch.avatar {
            crate::avatar::Ts6Avatar::update(&mut self.avatar, value);
        }
        if let Some(nickname) = &patch.nickname {
            self.nickname = nickname.clone();
        }
        if let Some(value) = patch.away {
            self.away = value;
        }
        if let Some(value) = patch.input_muted {
            self.input_muted = value;
            self.mic_input_muted = Some(value);
        }
        if let Some(value) = patch.output_muted {
            self.output_muted = value;
        }
        if let Some(value) = patch.input_hardware {
            self.input_hardware = Some(value);
            self.hardware_evidence = Some(value);
        }
        if let Some(value) = patch.input_deactivated {
            self.input_deactivated = Some(value);
            self.deactivated_evidence = Some(value);
        }
        if let Some(value) = patch.input_hardware_disabled {
            self.input_hardware = Some(!value);
            self.input_deactivated = Some(false);
            self.disabled_evidence = Some(value);
        }
        if let Some(value) = patch.is_recording {
            self.is_recording = value;
        }
        if let Some(value) = patch.priority_speaker {
            self.priority_speaker = value;
        }
        let invalid = &patch.invalid_mic_fields;
        if invalid.input_hardware {
            self.hardware_evidence = None;
        }
        if invalid.input_deactivated {
            self.deactivated_evidence = None;
        }
        if invalid.input_hardware_disabled {
            self.disabled_evidence = None;
        }
        if invalid.input_muted {
            self.mic_input_muted = None;
        }
        if invalid.flag_talking {
            self.confirmed_talk = false;
        }
        self.revoke_conflicting_talk();
    }

    fn apply_snapshot_properties(&mut self, patch: &PropertyUpdate) {
        self.apply_common_properties(patch);
        self.confirmed_whisper = false;
        if let Some(talking) = patch.flag_talking {
            if !talking {
                self.confirmed_talk = false;
            }
            self.talk_status = if talking {
                TalkStatus::Talking
            } else {
                TalkStatus::Silent
            };
            self.talk_started_at_ms = None;
            self.last_talk_ended_at_ms = None;
        }
    }

    fn apply_property_update(&mut self, patch: &PropertyUpdate, now_ms: u64) {
        self.apply_common_properties(patch);
        if let Some(talking) = patch.flag_talking {
            if !talking {
                self.confirmed_talk = false;
            }
            self.set_talking(talking, now_ms);
        }
    }

    fn set_talking(&mut self, talking: bool, now_ms: u64) {
        if talking {
            let target = if self.confirmed_whisper {
                TalkStatus::Whispering
            } else {
                TalkStatus::Talking
            };
            self.set_talk_status(target, now_ms);
        } else {
            self.confirmed_whisper = false;
            self.set_talk_status(TalkStatus::Silent, now_ms);
        }
    }

    fn set_talk_status(&mut self, status: TalkStatus, now_ms: u64) {
        if self.talk_status == status {
            return;
        }
        let was_silent = self.talk_status == TalkStatus::Silent;
        self.talk_status = status;
        if status == TalkStatus::Silent {
            self.talk_started_at_ms = None;
            self.last_talk_ended_at_ms = Some(now_ms);
        } else if was_silent {
            self.talk_started_at_ms = Some(now_ms);
        }
    }

    fn reset_talk_state(&mut self) {
        self.confirmed_talk = false;
        self.confirmed_whisper = false;
        self.talk_status = TalkStatus::Silent;
        self.talk_started_at_ms = None;
        self.last_talk_ended_at_ms = None;
    }
}

#[derive(Clone, Debug)]
struct ConnectionState {
    id: u64,
    status: Option<ConnectionStatus>,
    server_ready: bool,
    ready_status_with_self: bool,
    self_client_id: Option<u64>,
    server_name: Option<String>,
    channels: BTreeMap<u64, ChannelState>,
    channels_received: bool,
    channels_subscribed: bool,
    clients: BTreeMap<u64, ClientState>,
    phase: Phase,
}

impl ConnectionState {
    fn new(id: u64) -> Self {
        Self {
            id,
            status: Some(ConnectionStatus::Connecting),
            server_ready: false,
            ready_status_with_self: false,
            self_client_id: None,
            server_name: None,
            channels: BTreeMap::new(),
            channels_received: false,
            channels_subscribed: false,
            clients: BTreeMap::new(),
            phase: Phase::Synchronizing,
        }
    }

    fn from_snapshot(
        snapshot: ConnectionSnapshot,
        allow_redacted_status_fallback: bool,
        allow_missing_status_fallback: bool,
    ) -> Self {
        let ConnectionSnapshot {
            id,
            client_id,
            status,
            server_name,
            channels,
            clients,
        } = snapshot;
        let has_payload = client_id.is_some() || !clients.is_empty() || !channels.is_empty();
        let active_snapshot = match status {
            AuthConnectionStatusField::Known(ConnectionStatus::Ready) => true,
            AuthConnectionStatusField::Redacted => allow_redacted_status_fallback && has_payload,
            AuthConnectionStatusField::Missing => allow_missing_status_fallback && has_payload,
            AuthConnectionStatusField::Known(_) | AuthConnectionStatusField::Unknown => false,
        };
        let mut state = Self {
            id,
            status: status.known(),
            server_ready: active_snapshot,
            ready_status_with_self: false,
            self_client_id: client_id,
            server_name,
            channels: channels
                .into_iter()
                .map(|channel| {
                    (
                        channel.id,
                        ChannelState {
                            name: channel.name,
                            subscribed: channel.subscribed,
                            listed: true,
                        },
                    )
                })
                .collect(),
            channels_received: true,
            channels_subscribed: true,
            clients: BTreeMap::new(),
            phase: Phase::Synchronizing,
        };
        for client_snapshot in clients {
            let mut client = ClientState::new(client_snapshot.id, client_snapshot.channel_id);
            client.apply_snapshot_properties(&client_snapshot.properties);
            state.clients.insert(client.id, client);
        }
        state.phase = state.compute_phase();
        state
    }

    fn compute_phase(&self) -> Phase {
        if !self.server_ready || !self.channels_received {
            return Phase::Synchronizing;
        }
        let Some(channel_id) = self.self_channel_id() else {
            return Phase::Synchronizing;
        };
        if self.channels_subscribed
            || (self.ready_status_with_self
                && self
                    .channels
                    .get(&channel_id)
                    .is_some_and(|channel| channel.listed))
        {
            Phase::Ready
        } else {
            Phase::Synchronizing
        }
    }

    fn in_server(&self) -> bool {
        self.server_ready
            || matches!(
                self.status,
                Some(
                    ConnectionStatus::Connected
                        | ConnectionStatus::Establishing
                        | ConnectionStatus::Ready
                )
            )
    }

    fn self_client(&self) -> Option<&ClientState> {
        self.clients.get(&self.self_client_id?)
    }

    fn self_channel_id(&self) -> Option<u64> {
        let self_client_id = self.self_client_id?;
        self.clients.get(&self_client_id)?.channel_id
    }

    fn channel_name(&self, channel_id: Option<u64>) -> Option<String> {
        channel_id
            .and_then(|id| self.channels.get(&id))
            .and_then(|channel| channel.name.clone())
    }

    fn member_from_client(&self, client: &ClientState) -> ChannelMember {
        ChannelMember {
            id: member_id(self.id, client.id),
            nickname: client.nickname.clone(),
            is_self: Some(client.id) == self.self_client_id,
            talk_status: client.talk_status,
            input_muted: client.input_muted,
            output_muted: client.output_muted,
            input_hardware_disabled: client.input_hardware_disabled(),
            away: client.away,
            is_recording: client.is_recording,
            priority_speaker: client.priority_speaker,
            talk_started_at_ms: client.talk_started_at_ms,
            last_talk_ended_at_ms: client.last_talk_ended_at_ms,
            avatar_hash: client.avatar.as_ref().map(|a| a.version.clone()),
            avatar_url: None,
        }
    }

    fn members_in_current_channel(&self) -> Vec<ChannelMember> {
        let Some(channel_id) = self.self_channel_id() else {
            return Vec::new();
        };
        self.clients
            .values()
            .filter(|client| client.channel_id == Some(channel_id))
            .map(|client| self.member_from_client(client))
            .collect()
    }
}

fn member_id(connection_id: u64, client_id: u64) -> String {
    format!("ts6:{connection_id}:{client_id}")
}

fn select_current_connection(
    requested: u64,
    connections: &BTreeMap<u64, ConnectionState>,
    connection_order: &[u64],
) -> Option<u64> {
    if requested != 0 {
        if let Some(connection) = connections.get(&requested) {
            if connection.status != Some(ConnectionStatus::Disconnected) {
                return Some(requested);
            }
        }
    }
    if let Some(id) = connection_order.iter().copied().find(|id| {
        connections
            .get(id)
            .is_some_and(|connection| connection.status == Some(ConnectionStatus::Ready))
    }) {
        return Some(id);
    }
    if let Some(id) = connection_order
        .iter()
        .copied()
        .find(|id| connections.get(id).is_some_and(|c| c.server_ready))
    {
        return Some(id);
    }
    if requested != 0 && connections.contains_key(&requested) {
        return Some(requested);
    }
    connection_order.iter().copied().find(|id| {
        connections.get(id).is_some_and(|connection| {
            connection
                .status
                .is_some_and(|status| status != ConnectionStatus::Disconnected)
        })
    })
}

/// Protocol-driven state per TS6 connection. Runtime output includes both the
/// connection-local change and the legacy current-connection projection.
#[derive(Debug, Default)]
pub struct Ts6Session {
    connections: BTreeMap<u64, ConnectionState>,
    current_connection_id: Option<u64>,
    connection_order: Vec<u64>,
    allow_redacted_status_fallback: bool,
    allow_missing_status_fallback: bool,
    protocol_incompatible: bool,
}

impl Ts6Session {
    /// Real runtime constructor: only `status === 4` (`Known(Ready)`) may be
    /// treated as an active connection during path A auth handling.
    pub fn new() -> Self {
        Self::default()
    }

    /// Offline archive fixture replay constructor: permits `[REDACTED]`
    /// connection status with snapshot payload to act as an active candidate.
    /// Missing and unknown status values remain rejected even in this mode.
    pub fn new_for_redacted_fixture_replay() -> Self {
        Self {
            allow_redacted_status_fallback: true,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_synthetic_fixture_replay() -> Self {
        Self {
            allow_redacted_status_fallback: true,
            allow_missing_status_fallback: true,
            ..Self::default()
        }
    }

    pub fn is_protocol_incompatible(&self) -> bool {
        self.protocol_incompatible
    }

    pub fn handle_json(&mut self, now_ms: u64, payload: &str) -> Vec<SessionOutput> {
        self.handle_connection_json(now_ms, payload).legacy
    }

    pub(crate) fn handle_connection_json(&mut self, now_ms: u64, payload: &str) -> FrameOutput {
        match parse_json(payload) {
            Ok(ParsedFrame::Event(event)) => self.apply_connection_event(now_ms, event),
            Ok(ParsedFrame::Ignored(_)) => FrameOutput::default(),
            Err(ProtocolError::IncompatiblePayload) => {
                self.protocol_incompatible = true;
                tracing::warn!("检测到 TS6 协议关键结构不兼容");
                FrameOutput::default()
            }
            Err(error) => {
                tracing::debug!(%error, "忽略无法解析的 TS6 协议帧");
                FrameOutput::default()
            }
        }
    }

    pub fn handle_frame(
        &mut self,
        now_ms: u64,
        frame: &Value,
    ) -> Result<Vec<SessionOutput>, ProtocolError> {
        let parsed = match parse_frame(frame) {
            Ok(parsed) => parsed,
            Err(error) => {
                if error == ProtocolError::IncompatiblePayload {
                    self.protocol_incompatible = true;
                }
                return Err(error);
            }
        };
        Ok(self.apply_parsed(now_ms, parsed))
    }

    fn apply_connection_event(&mut self, now_ms: u64, event: ProtocolEvent) -> FrameOutput {
        use ProtocolEvent::*;
        let (id, client_id) = match &event {
            Auth(_) | CurrentConnectionChanged { .. } => (None, None),
            ConnectStatusChanged(event) => (Some(event.connection_id), None),
            ClientMoved(event) => (Some(event.connection_id), Some(event.client_id)),
            ClientPropertiesUpdated(event) => (Some(event.connection_id), Some(event.client_id)),
            ClientSelfPropertyUpdated(event) => (
                Some(event.connection_id),
                self.connections
                    .get(&event.connection_id)
                    .and_then(|c| c.self_client_id),
            ),
            TalkStatusChanged(event) => (Some(event.connection_id), Some(event.client_id)),
            Channels { connection_id, .. }
            | ChannelsSubscribed { connection_id }
            | ChannelPropertiesUpdated { connection_id, .. }
            | ServerPropertiesUpdated { connection_id, .. } => (Some(*connection_id), None),
        };
        let reauthenticated = matches!(&event, Auth(auth) if auth.status_code == 0);
        let replaced = matches!(&event, ConnectStatusChanged(event) if event.status == ConnectionStatus::Connecting);
        let before = id.and_then(|id| self.connection_header(id));
        let before_member = id
            .zip(client_id)
            .and_then(|(id, client)| self.visible_member(id, client));
        let legacy = self.apply_event(now_ms, event);
        let change = id.and_then(|id| {
            let after = self.connection_header(id);
            if replaced || before != after {
                return Some((id, ConnectionOutput::Baseline));
            }
            let after_member = client_id.and_then(|client| self.visible_member(id, client));
            if before_member == after_member {
                return None;
            }
            let output = match (before_member, after_member) {
                (None, Some(member)) => SessionOutput::MemberJoined {
                    member,
                    reason: REASON_CHANNEL_JOIN.into(),
                },
                (Some(member), None) => SessionOutput::MemberLeft {
                    member_id: member.id,
                    reason: REASON_CHANNEL_LEAVE.into(),
                },
                (_, Some(member)) => SessionOutput::MemberUpdated {
                    member,
                    reason: REASON_CHANNEL_UPDATE.into(),
                },
                (None, None) => return None,
            };
            Some((id, ConnectionOutput::Delta(output)))
        });
        FrameOutput {
            legacy,
            change,
            reauthenticated,
            replaced,
        }
    }

    fn connection_header(&self, id: u64) -> Option<ConnectionHeader> {
        let connection = self
            .connections
            .get(&id)
            .filter(|connection| connection.in_server())?;
        let channel = connection.self_channel_id();
        Some(ConnectionHeader {
            phase: connection.phase,
            self_client_id: connection.self_client_id,
            server_name: connection.server_name.clone(),
            channel,
            channel_name: connection.channel_name(channel),
        })
    }

    fn visible_member(&self, id: u64, client_id: u64) -> Option<ChannelMember> {
        let connection = self
            .connections
            .get(&id)
            .filter(|connection| connection.phase == Phase::Ready)?;
        let client = connection.clients.get(&client_id)?;
        (client.channel_id == connection.self_channel_id())
            .then(|| connection.member_from_client(client))
    }

    pub fn apply_event(&mut self, now_ms: u64, event: ProtocolEvent) -> Vec<SessionOutput> {
        match event {
            ProtocolEvent::Auth(auth) => self.apply_auth(now_ms, auth),
            ProtocolEvent::ConnectStatusChanged(event) => self.apply_connect_status(now_ms, event),
            ProtocolEvent::CurrentConnectionChanged { connection_id } => {
                self.apply_current_connection_changed(now_ms, connection_id)
            }
            ProtocolEvent::ServerPropertiesUpdated {
                connection_id,
                name,
            } => self.apply_server_properties_updated(now_ms, connection_id, name),
            ProtocolEvent::Channels {
                connection_id,
                channels,
            } => self.apply_channels(now_ms, connection_id, channels),
            ProtocolEvent::ChannelPropertiesUpdated {
                connection_id,
                channel_id,
                name,
                subscribed,
            } => self.apply_channel_properties_updated(
                now_ms,
                connection_id,
                channel_id,
                name,
                subscribed,
            ),
            ProtocolEvent::ClientMoved(event) => self.apply_client_moved(now_ms, event),
            ProtocolEvent::ChannelsSubscribed { connection_id } => {
                self.apply_channels_subscribed(now_ms, connection_id)
            }
            ProtocolEvent::ClientPropertiesUpdated(event) => {
                self.apply_client_properties_updated(now_ms, event)
            }
            ProtocolEvent::ClientSelfPropertyUpdated(event) => {
                self.apply_client_self_property_updated(now_ms, event)
            }
            ProtocolEvent::TalkStatusChanged(event) => {
                self.apply_talk_status_changed(now_ms, event)
            }
        }
    }

    /// Invalidate everything when the transport disconnects; emits an empty
    /// synchronizing reset so stale members and activity are cleared.
    pub fn disconnect(&mut self, now_ms: u64) -> Vec<SessionOutput> {
        let had_state = !self.connections.is_empty() || self.current_connection_id.is_some();
        self.connections.clear();
        self.connection_order.clear();
        self.current_connection_id = None;
        self.protocol_incompatible = false;
        if had_state {
            vec![SessionOutput::Reset(self.build_view(now_ms))]
        } else {
            Vec::new()
        }
    }

    pub fn current_connection_id(&self) -> Option<u64> {
        self.current_connection_id
    }

    pub fn self_client_id(&self) -> Option<u64> {
        let connection_id = self.current_connection_id?;
        self.connections.get(&connection_id)?.self_client_id
    }

    pub fn current_channel_id(&self) -> Option<u64> {
        let connection_id = self.current_connection_id?;
        self.connections.get(&connection_id)?.self_channel_id()
    }

    pub fn is_ready(&self) -> bool {
        let Some(connection_id) = self.current_connection_id else {
            return false;
        };
        self.connections
            .get(&connection_id)
            .map(|connection| connection.compute_phase() == Phase::Ready)
            .unwrap_or(false)
    }

    pub fn sync_state(&self) -> SyncState {
        if self.is_ready() {
            SyncState::Ready
        } else {
            SyncState::Syncing
        }
    }

    pub fn view(&self, now_ms: u64) -> Ts6SessionView {
        self.build_view(now_ms)
    }

    fn apply_parsed(&mut self, now_ms: u64, parsed: ParsedFrame) -> Vec<SessionOutput> {
        match parsed {
            ParsedFrame::Event(event) => self.apply_event(now_ms, event),
            ParsedFrame::Ignored(_) => Vec::new(),
        }
    }

    fn build_view(&self, now_ms: u64) -> Ts6SessionView {
        self.connection_view(self.current_connection_id, now_ms)
    }

    pub(crate) fn connection_view(&self, id: Option<u64>, now_ms: u64) -> Ts6SessionView {
        let Some(connection) = id.and_then(|id| self.connections.get(&id)) else {
            return Ts6SessionView {
                connection_id: None,
                self_client_id: None,
                sync_state: SyncState::Syncing,
                server_name: None,
                channel_id: None,
                channel_name: None,
                members: Vec::new(),
                updated_at_ms: now_ms,
            };
        };
        let phase = connection.compute_phase();
        let sync_state = if phase == Phase::Ready {
            SyncState::Ready
        } else {
            SyncState::Syncing
        };
        let channel_id = connection.self_channel_id();
        let members = if phase == Phase::Ready {
            connection.members_in_current_channel()
        } else {
            Vec::new()
        };
        Ts6SessionView {
            connection_id: Some(DecimalId(connection.id)),
            self_client_id: connection.self_client_id.map(DecimalId),
            sync_state,
            server_name: connection.server_name.clone(),
            channel_id: channel_id.map(DecimalId),
            channel_name: connection.channel_name(channel_id),
            members,
            updated_at_ms: now_ms,
        }
    }

    pub(crate) fn connection_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.connection_order
            .iter()
            .copied()
            .filter(|id| self.connection_in_server(*id))
    }

    pub(crate) fn connection_in_server(&self, id: u64) -> bool {
        self.connections
            .get(&id)
            .is_some_and(ConnectionState::in_server)
    }

    pub(crate) fn has_subscription_baseline(&self, id: u64) -> bool {
        self.connections
            .get(&id)
            .is_some_and(|connection| connection.channels_subscribed)
    }

    pub(crate) fn ready_count(&self) -> u64 {
        self.connections
            .values()
            .filter(|connection| connection.phase == Phase::Ready)
            .count() as u64
    }

    pub(crate) fn any_syncing(&self) -> bool {
        self.connections
            .values()
            .any(|connection| connection.in_server() && connection.phase != Phase::Ready)
    }

    pub(crate) fn mic_evidence(&self, id: u64) -> MicEvidence {
        let Some(connection) = self
            .connections
            .get(&id)
            .filter(|connection| connection.phase == Phase::Ready)
        else {
            return MicEvidence::None;
        };
        let Some(client) = connection.self_client() else {
            return MicEvidence::None;
        };
        if client.input_blocked() {
            return MicEvidence::None;
        }
        if client.confirmed_talk {
            return MicEvidence::High;
        }
        if client.hardware_evidence == Some(true)
            && client.deactivated_evidence == Some(false)
            && client.mic_input_muted == Some(false)
            && self
                .connections
                .values()
                .filter(|other| other.id != id && other.in_server())
                .all(|other| {
                    other.self_client().is_some_and(|client| {
                        client.input_blocked() && client.talk_status == TalkStatus::Silent
                    })
                })
        {
            MicEvidence::Medium
        } else {
            MicEvidence::None
        }
    }

    fn apply_auth(&mut self, now_ms: u64, auth: AuthResponse) -> Vec<SessionOutput> {
        if auth.status_code != 0 {
            tracing::debug!(status_code = auth.status_code, "忽略非成功的 TS6 认证响应");
            return Vec::new();
        }
        self.protocol_incompatible = false;
        let allow_redacted = self.allow_redacted_status_fallback;
        let allow_missing = self.allow_missing_status_fallback;
        let mut connections = BTreeMap::new();
        let mut connection_order = Vec::with_capacity(auth.connections.len());
        for snapshot in auth.connections {
            let id = snapshot.id;
            let connection =
                ConnectionState::from_snapshot(snapshot, allow_redacted, allow_missing);
            connection_order.push(id);
            connections.insert(id, connection);
        }
        self.current_connection_id =
            select_current_connection(auth.current_connection_id, &connections, &connection_order);
        self.connections = connections;
        self.connection_order = connection_order;
        vec![SessionOutput::Reset(self.build_view(now_ms))]
    }

    fn apply_connect_status(
        &mut self,
        now_ms: u64,
        event: ConnectStatusChanged,
    ) -> Vec<SessionOutput> {
        let id = event.connection_id;
        if event.status == ConnectionStatus::Disconnected {
            let was_current = self.current_connection_id == Some(id);
            self.connections.remove(&id);
            self.connection_order
                .retain(|connected_id| *connected_id != id);
            if was_current {
                self.current_connection_id = self.pick_fallback_connection();
                return vec![SessionOutput::Reset(self.build_view(now_ms))];
            }
            return Vec::new();
        }

        let was_existing = self.connections.contains_key(&id);
        if !was_existing || event.status == ConnectionStatus::Connecting {
            self.connection_order
                .retain(|connected_id| *connected_id != id);
            self.connection_order.push(id);
        }
        let was_current = self.current_connection_id == Some(id);
        let mut outputs = Vec::new();
        if event.status == ConnectionStatus::Connecting || !was_existing {
            self.connections.insert(id, ConnectionState::new(id));
        }
        if let Some(connection) = self.connections.get_mut(&id) {
            connection.status = Some(event.status);
            connection.server_ready = event.status == ConnectionStatus::Ready;
            if !connection.server_ready {
                connection.ready_status_with_self = false;
            } else if let Some(self_client_id) = event.self_client_id {
                connection.ready_status_with_self = self_client_id != 0;
            }
            if let Some(self_client_id) = event.self_client_id {
                connection.self_client_id = Some(self_client_id);
            }
            if let Some(server_name) = event.server_name {
                connection.server_name = Some(server_name);
            }
        }
        if event.status == ConnectionStatus::Connecting && was_current {
            if let Some(connection) = self.connections.get_mut(&id) {
                connection.phase = connection.compute_phase();
            }
            outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
            return outputs;
        }
        if self.current_connection_id.is_none() {
            self.current_connection_id = Some(id);
            if let Some(connection) = self.connections.get_mut(&id) {
                connection.phase = connection.compute_phase();
            }
            outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
            return outputs;
        }
        self.reconcile_connection(now_ms, id, &mut outputs);
        outputs
    }

    fn pick_fallback_connection(&self) -> Option<u64> {
        self.connections
            .values()
            .find(|connection| connection.compute_phase() == Phase::Ready)
            .map(|connection| connection.id)
            .or_else(|| {
                self.connections
                    .values()
                    .find(|connection| connection.status != Some(ConnectionStatus::Disconnected))
                    .map(|connection| connection.id)
            })
    }

    fn apply_current_connection_changed(
        &mut self,
        now_ms: u64,
        connection_id: Option<u64>,
    ) -> Vec<SessionOutput> {
        match connection_id {
            None => {
                if self.current_connection_id.is_some() {
                    self.current_connection_id = None;
                    vec![SessionOutput::Reset(self.build_view(now_ms))]
                } else {
                    Vec::new()
                }
            }
            Some(id) => {
                if !self.connections.contains_key(&id) || self.current_connection_id == Some(id) {
                    return Vec::new();
                }
                self.current_connection_id = Some(id);
                if let Some(connection) = self.connections.get_mut(&id) {
                    let phase = connection.compute_phase();
                    connection.phase = phase;
                }
                vec![SessionOutput::Reset(self.build_view(now_ms))]
            }
        }
    }

    fn reconcile_connection(
        &mut self,
        now_ms: u64,
        connection_id: u64,
        outputs: &mut Vec<SessionOutput>,
    ) {
        let new_phase = {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return;
            };
            let new_phase = connection.compute_phase();
            if new_phase == connection.phase {
                return;
            }
            if new_phase != Phase::Ready {
                // Leaving Ready tears down the old voice session: stop state,
                // confirmed whisper latches and microphone evidence must not
                // survive into a later rebuild.
                for client in connection.clients.values_mut() {
                    client.reset_talk_state();
                }
                if let Some(client) = connection
                    .self_client_id
                    .and_then(|id| connection.clients.get_mut(&id))
                {
                    client.clear_mic_evidence();
                }
            }
            connection.phase = new_phase;
            new_phase
        };
        if new_phase == Phase::Ready {
            if self.current_connection_id == Some(connection_id) {
                outputs.push(SessionOutput::Snapshot(self.build_view(now_ms)));
            } else {
                self.current_connection_id = Some(connection_id);
                outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
                tracing::debug!(connection_id, "TS6 连接完成同步，切换当前连接");
            }
        } else if self.current_connection_id == Some(connection_id) {
            outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
        }
    }

    fn apply_server_properties_updated(
        &mut self,
        now_ms: u64,
        connection_id: u64,
        name: Option<String>,
    ) -> Vec<SessionOutput> {
        let Some(name) = name else {
            return Vec::new();
        };
        let Some(connection) = self.connections.get_mut(&connection_id) else {
            return Vec::new();
        };
        if connection.server_name.as_deref() == Some(name.as_str()) {
            return Vec::new();
        }
        connection.server_name = Some(name);
        let ready = connection.phase == Phase::Ready;
        if ready && self.current_connection_id == Some(connection_id) {
            vec![SessionOutput::Snapshot(self.build_view(now_ms))]
        } else {
            Vec::new()
        }
    }

    fn apply_channels(
        &mut self,
        now_ms: u64,
        connection_id: u64,
        channels: Vec<super::protocol::ChannelInfo>,
    ) -> Vec<SessionOutput> {
        let old_name = {
            let Some(connection) = self.connections.get(&connection_id) else {
                return Vec::new();
            };
            let channel_id = connection.self_channel_id();
            connection.channel_name(channel_id)
        };
        {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return Vec::new();
            };
            connection.channels = channels
                .into_iter()
                .map(|channel| {
                    (
                        channel.id,
                        ChannelState {
                            name: channel.name,
                            subscribed: channel.subscribed,
                            listed: true,
                        },
                    )
                })
                .collect();
            connection.channels_received = true;
        }
        let new_name = {
            let Some(connection) = self.connections.get(&connection_id) else {
                return Vec::new();
            };
            let channel_id = connection.self_channel_id();
            connection.channel_name(channel_id)
        };
        let mut outputs = Vec::new();
        self.reconcile_connection(now_ms, connection_id, &mut outputs);
        if outputs.is_empty() && old_name != new_name {
            let ready_current = self.current_connection_id == Some(connection_id)
                && self
                    .connections
                    .get(&connection_id)
                    .map(|connection| connection.phase == Phase::Ready)
                    .unwrap_or(false);
            if ready_current {
                outputs.push(SessionOutput::Snapshot(self.build_view(now_ms)));
            }
        }
        outputs
    }

    fn apply_channel_properties_updated(
        &mut self,
        now_ms: u64,
        connection_id: u64,
        channel_id: u64,
        name: Option<String>,
        subscribed: Option<bool>,
    ) -> Vec<SessionOutput> {
        if channel_id == 0 {
            return Vec::new();
        }
        let old_name = self
            .connections
            .get(&connection_id)
            .and_then(|connection| connection.channel_name(Some(channel_id)));
        let Some(connection) = self.connections.get_mut(&connection_id) else {
            return Vec::new();
        };
        let channel = connection
            .channels
            .entry(channel_id)
            .or_insert(ChannelState {
                name: None,
                subscribed: None,
                listed: false,
            });
        if let Some(name) = name {
            channel.name = Some(name);
        }
        if let Some(subscribed) = subscribed {
            channel.subscribed = Some(subscribed);
        }
        let new_name = connection.channel_name(Some(channel_id));
        let current_channel = connection.self_channel_id() == Some(channel_id);
        let ready = connection.phase == Phase::Ready;
        if ready
            && self.current_connection_id == Some(connection_id)
            && current_channel
            && old_name != new_name
        {
            vec![SessionOutput::Snapshot(self.build_view(now_ms))]
        } else {
            Vec::new()
        }
    }

    fn apply_channels_subscribed(&mut self, now_ms: u64, connection_id: u64) -> Vec<SessionOutput> {
        let Some(connection) = self.connections.get_mut(&connection_id) else {
            return Vec::new();
        };
        connection.channels_subscribed = true;
        let mut outputs = Vec::new();
        self.reconcile_connection(now_ms, connection_id, &mut outputs);
        outputs
    }

    fn apply_client_moved(&mut self, now_ms: u64, event: ClientMoved) -> Vec<SessionOutput> {
        let connection_id = event.connection_id;
        if !self.connections.contains_key(&connection_id) {
            return Vec::new();
        }
        let is_current = self.current_connection_id == Some(connection_id);
        let self_client_id = self
            .connections
            .get(&connection_id)
            .and_then(|connection| connection.self_client_id);
        let mut outputs = Vec::new();

        if Some(event.client_id) == self_client_id {
            let channel_changed;
            let phase_change;
            let mut member_before = None;
            let mut member_after = None;
            {
                let Some(connection) = self.connections.get_mut(&connection_id) else {
                    return Vec::new();
                };
                let old_phase = connection.phase;
                let existed = connection.clients.contains_key(&event.client_id);
                let previous_channel = connection
                    .clients
                    .get(&event.client_id)
                    .and_then(|client| client.channel_id);
                let in_current_before = existed
                    && previous_channel.is_some()
                    && previous_channel == connection.self_channel_id();
                if in_current_before {
                    member_before = connection
                        .clients
                        .get(&event.client_id)
                        .map(|client| connection.member_from_client(client));
                }
                channel_changed = !existed || previous_channel != event.new_channel_id;
                if channel_changed {
                    for client in connection.clients.values_mut() {
                        client.reset_talk_state();
                    }
                }
                if existed {
                    if let Some(client) = connection.clients.get_mut(&event.client_id) {
                        client.channel_id = event.new_channel_id;
                        if channel_changed && previous_channel.is_some() {
                            client.clear_mic_evidence();
                        }
                        if let Some(properties) = &event.properties {
                            client.apply_property_update(properties, now_ms);
                        }
                    }
                } else {
                    let mut client = ClientState::new(event.client_id, event.new_channel_id);
                    if let Some(properties) = &event.properties {
                        client.apply_property_update(properties, now_ms);
                    }
                    connection.clients.insert(event.client_id, client);
                }
                let new_phase = connection.compute_phase();
                connection.phase = new_phase;
                phase_change = Some((old_phase, new_phase));
                let in_current_after = event.new_channel_id.is_some()
                    && event.new_channel_id == connection.self_channel_id();
                if in_current_after {
                    member_after = connection
                        .clients
                        .get(&event.client_id)
                        .map(|client| connection.member_from_client(client));
                }
            }
            if let Some((old_phase, new_phase)) = phase_change {
                if is_current {
                    if old_phase == Phase::Ready && new_phase == Phase::Ready {
                        if channel_changed {
                            outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
                        } else if let (Some(before), Some(after)) = (member_before, member_after) {
                            if before != after {
                                outputs.push(SessionOutput::MemberUpdated {
                                    member: after,
                                    reason: REASON_CHANNEL_UPDATE.to_string(),
                                });
                            }
                        }
                    } else if old_phase == Phase::Synchronizing && new_phase == Phase::Ready {
                        outputs.push(SessionOutput::Snapshot(self.build_view(now_ms)));
                    } else if old_phase == Phase::Ready && new_phase == Phase::Synchronizing {
                        outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
                    }
                } else if new_phase == Phase::Ready
                    && (old_phase != Phase::Ready || channel_changed)
                {
                    self.current_connection_id = Some(connection_id);
                    outputs.push(SessionOutput::Reset(self.build_view(now_ms)));
                }
            }
            return outputs;
        }

        {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return Vec::new();
            };
            let existed = connection.clients.contains_key(&event.client_id);
            if !existed && event.properties.is_none() {
                return outputs;
            }
            let previous_channel = connection
                .clients
                .get(&event.client_id)
                .and_then(|client| client.channel_id);
            let self_channel = connection.self_channel_id();
            let ready = connection.phase == Phase::Ready;
            let before_member =
                if ready && self_channel.is_some() && previous_channel == self_channel {
                    connection
                        .clients
                        .get(&event.client_id)
                        .map(|client| connection.member_from_client(client))
                } else {
                    None
                };
            let was_in = self_channel.is_some() && previous_channel == self_channel;
            if event.new_channel_id.is_none() {
                connection.clients.remove(&event.client_id);
            } else if existed {
                if let Some(client) = connection.clients.get_mut(&event.client_id) {
                    if previous_channel != event.new_channel_id {
                        client.reset_talk_state();
                        client.channel_id = event.new_channel_id;
                    }
                    if let Some(properties) = &event.properties {
                        client.apply_property_update(properties, now_ms);
                    }
                }
            } else {
                let mut client = ClientState::new(event.client_id, event.new_channel_id);
                if let Some(properties) = &event.properties {
                    client.apply_property_update(properties, now_ms);
                }
                connection.clients.insert(event.client_id, client);
            }
            let now_in = self_channel.is_some() && event.new_channel_id == self_channel;
            let after_member = if now_in {
                connection
                    .clients
                    .get(&event.client_id)
                    .map(|client| connection.member_from_client(client))
            } else {
                None
            };
            if is_current && ready {
                if was_in != now_in && !connection.channels_subscribed {
                    // The legacy projection has no silent roster delta. The
                    // connection projection still publishes the change as a delta.
                    return vec![SessionOutput::Snapshot(self.build_view(now_ms))];
                }
                match (was_in, now_in) {
                    (false, true) => {
                        if let Some(member) = after_member {
                            outputs.push(SessionOutput::MemberJoined {
                                member,
                                reason: REASON_CHANNEL_JOIN.to_string(),
                            });
                        }
                    }
                    (true, false) => {
                        outputs.push(SessionOutput::MemberLeft {
                            member_id: member_id(connection_id, event.client_id),
                            reason: REASON_CHANNEL_LEAVE.to_string(),
                        });
                    }
                    (true, true) => {
                        if let (Some(before), Some(after)) = (before_member, after_member) {
                            if before != after {
                                outputs.push(SessionOutput::MemberUpdated {
                                    member: after,
                                    reason: REASON_CHANNEL_UPDATE.to_string(),
                                });
                            }
                        }
                    }
                    (false, false) => {}
                }
            }
        }
        outputs
    }

    fn apply_client_properties_updated(
        &mut self,
        now_ms: u64,
        event: ClientPropertiesUpdated,
    ) -> Vec<SessionOutput> {
        let connection_id = event.connection_id;
        let is_current = self.current_connection_id == Some(connection_id);
        let (should_activate_connection, updated_member) = {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return Vec::new();
            };
            if !connection.clients.contains_key(&event.client_id) {
                return Vec::new();
            }
            let is_self = connection.self_client_id == Some(event.client_id);
            let self_channel = connection.self_channel_id();
            let in_current = self_channel.is_some()
                && connection
                    .clients
                    .get(&event.client_id)
                    .and_then(|client| client.channel_id)
                    == self_channel;
            let ready = connection.phase == Phase::Ready;
            let before = if in_current {
                connection
                    .clients
                    .get(&event.client_id)
                    .map(|client| connection.member_from_client(client))
            } else {
                None
            };
            let (was_hw_disabled, was_talking) = connection
                .clients
                .get(&event.client_id)
                .map(|client| {
                    (
                        client.input_hardware_disabled(),
                        client.talk_status != TalkStatus::Silent,
                    )
                })
                .unwrap_or((false, false));
            if let Some(client) = connection.clients.get_mut(&event.client_id) {
                client.apply_property_update(&event.properties, now_ms);
            }
            let (now_hw_disabled, now_talking) = connection
                .clients
                .get(&event.client_id)
                .map(|client| {
                    (
                        client.input_hardware_disabled(),
                        client.talk_status != TalkStatus::Silent,
                    )
                })
                .unwrap_or((false, false));
            let after = if in_current {
                connection
                    .clients
                    .get(&event.client_id)
                    .map(|client| connection.member_from_client(client))
            } else {
                None
            };
            let activated = !is_current
                && ready
                && is_self
                && ((was_hw_disabled && !now_hw_disabled) || (!was_talking && now_talking));
            let member = if is_current && ready && before != after {
                after
            } else {
                None
            };
            (activated, member)
        };
        if should_activate_connection {
            self.current_connection_id = Some(connection_id);
            return vec![SessionOutput::Reset(self.build_view(now_ms))];
        }
        if let Some(member) = updated_member {
            return vec![SessionOutput::MemberUpdated {
                member,
                reason: REASON_CHANNEL_UPDATE.to_string(),
            }];
        }
        Vec::new()
    }

    fn apply_client_self_property_updated(
        &mut self,
        now_ms: u64,
        event: ClientSelfPropertyUpdated,
    ) -> Vec<SessionOutput> {
        let connection_id = event.connection_id;
        let is_current = self.current_connection_id == Some(connection_id);
        let (should_activate_connection, updated_member) = {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return Vec::new();
            };
            let Some(self_client_id) = connection.self_client_id else {
                return Vec::new();
            };
            let self_channel = connection.self_channel_id();
            let in_current = self_channel.is_some()
                && connection
                    .clients
                    .get(&self_client_id)
                    .and_then(|client| client.channel_id)
                    == self_channel;
            let ready = connection.phase == Phase::Ready;
            let before = if in_current {
                connection
                    .clients
                    .get(&self_client_id)
                    .map(|client| connection.member_from_client(client))
            } else {
                None
            };
            let Some(client) = connection.clients.get_mut(&self_client_id) else {
                return Vec::new();
            };
            let was_hw_disabled = client.input_hardware_disabled();
            let was_talking = client.talk_status != TalkStatus::Silent;
            if let SelfPropertyFlag::Avatar(value) = event.flag {
                crate::avatar::Ts6Avatar::update(&mut client.avatar, value);
            } else if let Some(value) = event.new_value {
                match event.flag {
                    SelfPropertyFlag::FlagTalking => {
                        client.set_talking(value, now_ms);
                        if !value {
                            client.confirmed_talk = false;
                        }
                    }
                    SelfPropertyFlag::InputMuted => {
                        client.input_muted = value;
                        client.mic_input_muted = Some(value);
                    }
                    SelfPropertyFlag::OutputMuted => client.output_muted = value,
                    SelfPropertyFlag::Away => client.away = value,
                    SelfPropertyFlag::InputDeactivated => {
                        client.input_deactivated = Some(value);
                        client.deactivated_evidence = Some(value);
                    }
                    SelfPropertyFlag::InputHardware => {
                        client.input_hardware = Some(value);
                        client.hardware_evidence = Some(value);
                    }
                    SelfPropertyFlag::InputHardwareDisabled => {
                        client.input_hardware = Some(!value);
                        client.input_deactivated = Some(false);
                        client.disabled_evidence = Some(value);
                    }
                    SelfPropertyFlag::Avatar(_) | SelfPropertyFlag::OutputHardware => {}
                    SelfPropertyFlag::IsRecording => client.is_recording = value,
                    SelfPropertyFlag::PrioritySpeaker => {
                        client.priority_speaker = value;
                    }
                }
            } else {
                match event.flag {
                    SelfPropertyFlag::InputMuted => client.mic_input_muted = None,
                    SelfPropertyFlag::InputDeactivated => client.deactivated_evidence = None,
                    SelfPropertyFlag::InputHardware => client.hardware_evidence = None,
                    SelfPropertyFlag::InputHardwareDisabled => client.disabled_evidence = None,
                    SelfPropertyFlag::FlagTalking => client.confirmed_talk = false,
                    _ => {}
                }
            }
            client.revoke_conflicting_talk();
            let now_hw_disabled = client.input_hardware_disabled();
            let now_talking = client.talk_status != TalkStatus::Silent;
            let after = if in_current {
                connection
                    .clients
                    .get(&self_client_id)
                    .map(|client| connection.member_from_client(client))
            } else {
                None
            };
            let activated = !is_current
                && ready
                && ((was_hw_disabled && !now_hw_disabled) || (!was_talking && now_talking));
            let member = if is_current && ready && before != after {
                after
            } else {
                None
            };
            (activated, member)
        };
        if should_activate_connection {
            self.current_connection_id = Some(connection_id);
            return vec![SessionOutput::Reset(self.build_view(now_ms))];
        }
        if let Some(member) = updated_member {
            return vec![SessionOutput::MemberUpdated {
                member,
                reason: REASON_CHANNEL_UPDATE.to_string(),
            }];
        }
        Vec::new()
    }

    fn apply_talk_status_changed(
        &mut self,
        now_ms: u64,
        event: TalkStatusChanged,
    ) -> Vec<SessionOutput> {
        let connection_id = event.connection_id;
        let is_current = self.current_connection_id == Some(connection_id);
        let (should_activate_connection, updated_member) = {
            let Some(connection) = self.connections.get_mut(&connection_id) else {
                return Vec::new();
            };
            let Some(self_channel) = connection.self_channel_id() else {
                return Vec::new();
            };
            let in_current = connection
                .clients
                .get(&event.client_id)
                .and_then(|client| client.channel_id)
                == Some(self_channel);
            if !in_current {
                return Vec::new();
            }
            let is_self = connection.self_client_id == Some(event.client_id);
            let ready = connection.phase == Phase::Ready;
            let before = connection
                .clients
                .get(&event.client_id)
                .map(|client| connection.member_from_client(client));
            let mut target = if event.status == 0 {
                TalkStatus::Silent
            } else if event.is_whisper {
                TalkStatus::Whispering
            } else {
                TalkStatus::Talking
            };
            if let Some(client) = connection.clients.get_mut(&event.client_id) {
                if event.status == 0 {
                    client.confirmed_whisper = false;
                } else if event.is_whisper {
                    client.confirmed_whisper = true;
                } else if client.confirmed_whisper {
                    // A same-member ordinary talking update belongs to the
                    // same speech while no stop arrived; keep the confirmed
                    // whisper instead of downgrading it to plain talking.
                    target = TalkStatus::Whispering;
                }
                client.set_talk_status(target, now_ms);
                client.confirmed_talk =
                    ready && target != TalkStatus::Silent && !client.input_blocked();
            }
            let after = connection
                .clients
                .get(&event.client_id)
                .map(|client| connection.member_from_client(client));
            let activated = !is_current && ready && is_self && target != TalkStatus::Silent;
            let member = if is_current && ready && before != after {
                after
            } else {
                None
            };
            (activated, member)
        };
        if should_activate_connection {
            self.current_connection_id = Some(connection_id);
            return vec![SessionOutput::Reset(self.build_view(now_ms))];
        }
        if let Some(member) = updated_member {
            return vec![SessionOutput::MemberUpdated {
                member,
                reason: REASON_CHANNEL_UPDATE.to_string(),
            }];
        }
        Vec::new()
    }
}
