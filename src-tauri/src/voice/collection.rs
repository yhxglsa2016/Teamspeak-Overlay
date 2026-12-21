use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use serde::Serialize;

use crate::domain::{
    ActivityKind, ChannelMember, ConnectionKey, ConnectionSource, DataSourceMode, DecimalId,
    DecimalU64, MicEvidence, MultiServerLayout, SourceStatus, SyncState, Ts3Status,
    VoiceCollectionDeltaEvent, VoiceCollectionDeltaKind, VoiceCollectionEvent,
    VoiceCollectionGroup, VoiceCollectionGroupSnapshot, VoiceCollectionLayout,
    VoiceCollectionRemovalBarrier, VoiceCollectionSnapshot, VoiceCollectionVersion,
    VoiceConnectionStatus, VoiceConnectionsSnapshot, VoiceDeltaKind, VoiceGroupCursor,
    VoiceGroupRecoveryRequest, VoiceGroupRecoveryResponse, VoiceSnapshot,
    RECONNECTING_PLACEHOLDER_TTL_MS,
};

use crate::sources::{
    arbiter::collection::{Candidate, CollectionArbiter, ProjectionChange},
    status::{is_actual_talk, PreferredSource},
};

use super::{
    apply_member_change, validate_members, MemberChange, State, StoreError, VoiceStateStore,
};

const MAX_REMOVAL_BARRIERS: usize = 256;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectionProjection {
    pub mode: DataSourceMode,
    pub mock_enabled: bool,
    pub keys: Vec<ConnectionKey>,
    pub layout: VoiceCollectionLayout,
}

/// Complete adapter input. Store assigns the source, identity and all versions.
#[derive(Clone, Debug, Default)]
pub struct ConnectionSnapshotInput {
    pub in_server: bool,
    pub server_name: Option<String>,
    pub self_client_id: Option<DecimalU64>,
    pub channel_id: Option<DecimalU64>,
    pub channel_name: Option<String>,
    pub sync_state: SyncState,
    pub members: Vec<ChannelMember>,
    pub mic_evidence: MicEvidence,
    pub timestamp_ms: u64,
}

pub(crate) enum Ts3ConnectionUpdate {
    Snapshot {
        voice_session: Option<u64>,
        input: ConnectionSnapshotInput,
    },
    Remove,
}

#[derive(Debug)]
pub enum ConnectionChange {
    Member(MemberChange),
    MicEvidence(MicEvidence),
}

#[derive(Clone, Copy, Debug)]
pub enum ActivityDelivery {
    Immediate,
    Deferred,
    Silent,
}

#[derive(Debug)]
pub struct ConnectionDeltaCommit {
    pub cursor: VoiceGroupCursor,
    /// Produced only for deferred delivery of a visible membership change.
    pub activity: Option<RoutedVoiceActivity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroupSnapshotReply {
    #[serde(flatten)]
    pub version: VoiceCollectionVersion,
    pub group: Option<VoiceCollectionGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroupSnapshotEvent<'a> {
    #[serde(flatten)]
    pub version: VoiceCollectionVersion,
    pub group: &'a VoiceCollectionGroup,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutedVoiceActivity {
    #[serde(flatten)]
    version: VoiceCollectionVersion,
    key: ConnectionKey,
    #[serde(flatten)]
    cursor: VoiceGroupCursor,
    event_id: String,
    source: ConnectionSource,
    server_label: Option<String>,
    kind: ActivityKind,
    member_id: String,
    nickname: String,
    reason: String,
    timestamp_ms: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum CollectionVoiceEvent<'a> {
    Collection {
        event: &'a VoiceCollectionEvent,
        has_valid_data: bool,
    },
    Snapshot {
        event: &'a VoiceGroupSnapshotEvent<'a>,
        has_valid_data: bool,
    },
    Delta {
        event: &'a VoiceCollectionDeltaEvent,
        has_valid_data: bool,
    },
    Activity(&'a RoutedVoiceActivity),
    ConnectionsChanged,
}

pub(super) type PublishCollection = dyn for<'a> Fn(CollectionVoiceEvent<'a>) + Send + Sync;

struct Connection {
    group: VoiceCollectionGroup,
    in_server: bool,
    hidden: bool,
    placeholder_deadline_ms: Option<u64>,
    last_self_talk_ms: Option<u64>,
    // Scoped to the group's installed (session, revision). Starts at the
    // published baseline sequence, then also serves as the activity dedup cursor.
    activity_watermark: DecimalU64,
}

impl Connection {
    fn from_input(
        key: ConnectionKey,
        session_id: DecimalU64,
        revision: DecimalU64,
        input: ConnectionSnapshotInput,
    ) -> Self {
        let ready = input.sync_state == SyncState::Ready;
        let last_self_talk_ms = ready
            .then(|| self_talk_start(&input.members, input.timestamp_ms))
            .flatten();
        Self {
            group: VoiceCollectionGroup {
                snapshot: VoiceCollectionGroupSnapshot {
                    session_id,
                    source: key.source,
                    connection_id: key.connection_id,
                    revision,
                    self_client_id: input.self_client_id,
                    sync_state: input.sync_state,
                    server_name: input.server_name,
                    channel_id: input.channel_id,
                    channel_name: input.channel_name,
                    members: if ready { input.members } else { Vec::new() },
                    updated_at_ms: input.timestamp_ms,
                },
                key,
                sequence: DecimalU64(0),
                mic_evidence: if ready {
                    input.mic_evidence
                } else {
                    MicEvidence::None
                },
                reconnecting: false,
            },
            in_server: input.in_server,
            hidden: false,
            placeholder_deadline_ms: None,
            last_self_talk_ms,
            activity_watermark: DecimalU64(0),
        }
    }

    fn is_ready(&self) -> bool {
        self.in_server && self.group.snapshot.channel_id.is_some() && self.group.is_ready()
    }

    fn anchor_activity(&mut self) {
        self.activity_watermark = self.activity_watermark.max(self.group.sequence);
    }
}

fn replacement(
    entry: &Connection,
    last_session: DecimalU64,
    input: ConnectionSnapshotInput,
    force_session: bool,
) -> Result<Connection, StoreError> {
    let current = &entry.group.snapshot;
    let new_session = force_session
        || current.channel_id != input.channel_id
        || entry.in_server != input.in_server
        || (current.sync_state != SyncState::Invalidated
            && input.sync_state == SyncState::Invalidated);
    let (session, revision) = if new_session {
        (increment(last_session)?, DecimalU64(1))
    } else {
        (current.session_id, increment(current.revision)?)
    };
    let next_timestamp = input.timestamp_ms;
    let mut next = Connection::from_input(entry.group.key.clone(), session, revision, input);
    next.hidden = entry.hidden;
    if !new_session && next.is_ready() {
        next.last_self_talk_ms = entry.last_self_talk_ms;
        record_self_talk(
            &mut next,
            self_talking(&entry.group.snapshot.members).map(|member| member.talk_started_at_ms),
            next_timestamp,
        );
    }
    Ok(next)
}

fn legacy_ts3_mic(
    source: ConnectionSource,
    sync: SyncState,
    members: &[ChannelMember],
) -> MicEvidence {
    if source == ConnectionSource::Ts3
        && sync == SyncState::Ready
        && members.iter().any(|member| {
            member.is_self && member.talk_status == crate::domain::TalkStatus::Talking
        })
    {
        MicEvidence::High
    } else {
        MicEvidence::None
    }
}

fn self_talking(members: &[ChannelMember]) -> Option<&ChannelMember> {
    members
        .iter()
        .find(|member| member.is_self && is_actual_talk(member.talk_status))
}

fn self_talk_start(members: &[ChannelMember], timestamp: u64) -> Option<u64> {
    self_talking(members).map(|member| member.talk_started_at_ms.unwrap_or(timestamp))
}

fn record_self_talk(entry: &mut Connection, previous_start: Option<Option<u64>>, now: u64) {
    if let Some(member) = self_talking(&entry.group.snapshot.members) {
        if previous_start.is_none_or(|previous| member.talk_started_at_ms > previous) {
            let start = member.talk_started_at_ms.unwrap_or(now);
            entry.last_self_talk_ms =
                Some(entry.last_self_talk_ms.map_or(start, |old| old.max(start)));
        }
    }
}

pub(crate) type CollectionClock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct ManagedProjection {
    layout: VoiceCollectionLayout,
    preferred: PreferredSource,
    clock: CollectionClock,
    mode: DataSourceMode,
    mock_enabled: bool,
    arbiter: CollectionArbiter,
    last_evaluated_ms: u64,
}

pub(super) struct Connections {
    entries: BTreeMap<ConnectionKey, Connection>,
    next_connection_id: DecimalU64,
    last_session: DecimalU64,
    projection: Option<CollectionProjection>,
    version: VoiceCollectionVersion,
    admissions: BTreeMap<ConnectionKey, DecimalU64>,
    removals: VecDeque<VoiceCollectionRemovalBarrier>,
    // Prefix covered by evicted barriers. Old recovery rounds must reload the
    // current authoritative collection instead of proceeding without a barrier.
    recovery_floor: DecimalU64,
    published_connections: VoiceConnectionsSnapshot,
    managed: Option<ManagedProjection>,
    staged_mock: Option<(MultiServerLayout, Vec<Connection>)>,
    mock_layout: Option<MultiServerLayout>,
    ts3_keys: BTreeMap<u64, (ConnectionKey, Option<u64>)>,
    ts3_batch_syncing: bool,
    legacy_keys: BTreeMap<ConnectionSource, (Option<DecimalId>, ConnectionKey)>,
}

impl Default for Connections {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_connection_id: DecimalU64(1),
            last_session: DecimalU64(0),
            projection: None,
            version: VoiceCollectionVersion {
                view_epoch: DecimalU64(1),
                collection_revision: DecimalU64(0),
            },
            admissions: BTreeMap::new(),
            removals: VecDeque::new(),
            recovery_floor: DecimalU64(0),
            published_connections: VoiceConnectionsSnapshot::default(),
            managed: None,
            staged_mock: None,
            mock_layout: None,
            ts3_keys: BTreeMap::new(),
            ts3_batch_syncing: false,
            legacy_keys: BTreeMap::new(),
        }
    }
}

impl Connections {
    fn selected_keys(&self) -> &[ConnectionKey] {
        self.projection.as_ref().map_or(&[], |view| &view.keys)
    }

    fn selected(&self) -> impl Iterator<Item = &Connection> {
        self.selected_keys().iter().map(|key| &self.entries[key])
    }

    pub(super) fn has_valid_data(&self) -> Option<bool> {
        self.projection.as_ref().map(|_| {
            self.selected().any(|connection| {
                connection.is_ready() || connection.group.is_reconnecting_placeholder()
            })
        })
    }

    pub(super) fn project_source_status(&self, status: &mut SourceStatus) {
        if let Some(view) = &self.projection {
            status.mode = view.mode;
            status.mock_enabled = view.mock_enabled;
        } else if self.last_session == DecimalU64(0) {
            return;
        }
        status.active_sources = self
            .selected()
            .filter(|connection| connection.is_ready())
            .map(|connection| connection.group.key.source.as_data_source_kind())
            .collect();
        status.normalize_active_sources();

        for (source, in_server, ready, ready_count, syncing) in [
            (
                ConnectionSource::Ts6,
                &mut status.ts6.in_server,
                &mut status.ts6.ready,
                &mut status.ts6.ready_connection_count,
                &mut status.ts6.syncing,
            ),
            (
                ConnectionSource::Ts3,
                &mut status.ts3.in_server,
                &mut status.ts3.ready,
                &mut status.ts3.ready_connection_count,
                &mut status.ts3.syncing,
            ),
        ] {
            *in_server = false;
            *ready_count = 0;
            *syncing = source == ConnectionSource::Ts3 && self.ts3_batch_syncing;
            for entry in self
                .entries
                .values()
                .filter(|entry| entry.group.key.source == source && !entry.group.reconnecting)
            {
                *in_server |= entry.in_server;
                *ready_count += u64::from(entry.is_ready());
                *syncing |=
                    entry.in_server && entry.group.snapshot.sync_state == SyncState::Syncing;
            }
            *ready = *ready_count > 0;
        }
    }

    fn connection_status(&self) -> VoiceConnectionsSnapshot {
        let mut result = VoiceConnectionsSnapshot {
            connections: self
                .entries
                .values()
                .map(|entry| {
                    let group = &entry.group;
                    VoiceConnectionStatus {
                        key: group.key.clone(),
                        server_name: group.snapshot.server_name.clone(),
                        in_server: entry.in_server,
                        sync_state: group.snapshot.sync_state,
                        selected: self.admissions.contains_key(&group.key),
                        hidden: entry.hidden,
                        reconnecting: group.reconnecting,
                    }
                })
                .collect(),
        };
        result.sort_by_connection_id();
        result
    }

    fn projection_version(
        &self,
        next: &CollectionProjection,
        placeholder: bool,
    ) -> Result<Option<VoiceCollectionVersion>, StoreError> {
        let default = CollectionProjection::default();
        let prev = self.projection.as_ref().unwrap_or(&default);
        let version = self.version;
        if prev.mode != next.mode
            || prev.mock_enabled != next.mock_enabled
            || prev.layout.multi_server.enabled != next.layout.multi_server.enabled
        {
            return Ok(Some(VoiceCollectionVersion {
                view_epoch: increment(version.view_epoch)?,
                collection_revision: DecimalU64(0),
            }));
        }
        if placeholder || prev != next {
            return Ok(Some(VoiceCollectionVersion {
                collection_revision: increment(version.collection_revision)?,
                ..version
            }));
        }
        Ok(self.projection.is_none().then_some(version))
    }

    fn remove_from_projection(&self, keys: &[ConnectionKey]) -> Option<CollectionProjection> {
        let mut projection = self.projection.clone()?;
        projection.keys.retain(|key| !keys.contains(key));
        projection
            .layout
            .height_priority_keys
            .retain(|key| !keys.contains(key));
        Some(projection)
    }

    fn removal_plan(
        &self,
        keys: &[ConnectionKey],
    ) -> Result<Option<(CollectionProjection, VoiceCollectionVersion)>, StoreError> {
        let Some(next) = self.remove_from_projection(keys) else {
            return Ok(None);
        };
        Ok(self
            .projection_version(&next, false)?
            .map(|version| (next, version)))
    }

    fn record_removal(&mut self, key: ConnectionKey) {
        if self.removals.len() == MAX_REMOVAL_BARRIERS {
            let covered = self.removals.pop_front().expect("full removal history");
            self.recovery_floor = covered.removal_collection_revision;
        }
        self.removals.push_back(VoiceCollectionRemovalBarrier {
            view_epoch: self.version.view_epoch,
            key,
            removal_collection_revision: self.version.collection_revision,
        });
    }

    fn apply_projection(
        &mut self,
        next: CollectionProjection,
        version: VoiceCollectionVersion,
        updated: &[ConnectionKey],
    ) -> VoiceCollectionEvent {
        let epoch_changed = version.view_epoch != self.version.view_epoch;
        if epoch_changed {
            self.removals.clear();
            self.recovery_floor = DecimalU64(0);
        }
        let feed_changed = self.projection.as_ref().is_some_and(|prev| {
            prev.layout.activity_feed_enabled != next.layout.activity_feed_enabled
        });
        self.version = version;
        let removed: Vec<_> = self
            .admissions
            .keys()
            .filter(|key| !next.keys.contains(key))
            .cloned()
            .collect();
        for key in removed {
            self.admissions.remove(&key);
            if self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.group.reconnecting)
            {
                self.entries.remove(&key);
            }
            if !epoch_changed {
                self.record_removal(key);
            }
        }
        if epoch_changed {
            self.admissions.clear();
        }

        let mut added_groups = Vec::new();
        let mut updated_groups = Vec::new();
        for key in &next.keys {
            let added = !self.admissions.contains_key(key);
            if added {
                self.admissions
                    .insert(key.clone(), version.collection_revision);
            }
            let replaced = updated.contains(key);
            if added || replaced || feed_changed {
                let entry = self.entries.get_mut(key).expect("validated projection");
                entry.anchor_activity();
                if added {
                    added_groups.push(entry.group.clone());
                } else if replaced {
                    updated_groups.push(entry.group.clone());
                }
            }
        }
        let event = VoiceCollectionEvent {
            view_epoch: version.view_epoch,
            collection_revision: version.collection_revision,
            keys: next.keys.clone(),
            added_groups,
            updated_groups,
            layout: next.layout.clone(),
        };
        self.projection = Some(next);
        event
    }
}

fn rekey_legacy_member(id: &mut String, wire_id: DecimalId, key: &ConnectionKey) {
    let source = match key.source {
        ConnectionSource::Ts6 => "ts6",
        ConnectionSource::Ts3 => "ts3",
        ConnectionSource::Mock => "mock",
    };
    let wire_prefix = format!("{source}:{}:", wire_id.0);
    if let Some(client_id) = id.strip_prefix(&wire_prefix) {
        *id = format!("{source}:{}:{client_id}", key.connection_id);
    }
}

fn make_placeholder(
    entry: &Connection,
    session: DecimalU64,
    timestamp_ms: u64,
    now: u64,
) -> Result<Connection, StoreError> {
    let deadline = now
        .checked_add(RECONNECTING_PLACEHOLDER_TTL_MS)
        .ok_or(StoreError::CounterExhausted)?;
    let mut placeholder = Connection::from_input(
        entry.group.key.clone(),
        session,
        DecimalU64(1),
        ConnectionSnapshotInput {
            sync_state: SyncState::Invalidated,
            server_name: entry.group.snapshot.server_name.clone(),
            timestamp_ms,
            ..ConnectionSnapshotInput::default()
        },
    );
    placeholder.group.reconnecting = true;
    placeholder.placeholder_deadline_ms = Some(deadline);
    Ok(placeholder)
}

impl VoiceStateStore {
    pub(crate) fn configure_collection(
        &self,
        status: SourceStatus,
        layout: &VoiceCollectionLayout,
        preferred: PreferredSource,
        clock: &CollectionClock,
        now: u64,
    ) -> Result<SourceStatus, StoreError> {
        if !layout.scale.is_finite() {
            return Err(StoreError::InvalidProjection);
        }
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let staged_mock = status
            .mock_enabled
            .then(|| book.staged_mock.take())
            .flatten();
        let mock_replaced = staged_mock.is_some();
        if let Some((layout, entries)) = staged_mock {
            book.entries
                .retain(|key, _| key.source != ConnectionSource::Mock);
            book.legacy_keys.remove(&ConnectionSource::Mock);
            book.mock_layout = Some(layout);
            for entry in entries {
                book.entries.insert(entry.group.key.clone(), entry);
            }
        } else if !status.mock_enabled {
            book.mock_layout = None;
        }
        let policy = book.managed.get_or_insert_with(|| ManagedProjection {
            layout: VoiceCollectionLayout::default(),
            preferred,
            clock: Arc::clone(clock),
            mode: status.mode,
            mock_enabled: false,
            arbiter: CollectionArbiter::default(),
            last_evaluated_ms: now,
        });
        let mock_stopped = policy.mock_enabled && !status.mock_enabled;
        let explicit = mock_replaced
            || policy.mode != status.mode
            || policy.mock_enabled != status.mock_enabled
            || policy.layout.multi_server != layout.multi_server;
        policy.mode = status.mode;
        policy.mock_enabled = status.mock_enabled;
        policy.preferred = preferred;
        policy.layout.clone_from(layout);
        let change = if explicit {
            ProjectionChange::Explicit
        } else {
            ProjectionChange::Passive
        };
        self.reproject(&mut state, change, None, Some(now))?;
        if mock_stopped {
            state
                .connections
                .entries
                .retain(|key, _| key.source != ConnectionSource::Mock);
            state
                .connections
                .legacy_keys
                .remove(&ConnectionSource::Mock);
        }
        self.commit_source_status(&mut state, status);
        self.publish_connection_status(&mut state);
        Ok(state.source_status.clone())
    }

    /// Reserve fresh Mock lifetimes for the next coordinator reconciliation.
    /// Until that reconciliation, readers continue to see the previous view.
    pub(crate) fn stage_mock_connections(
        &self,
        layout: MultiServerLayout,
        inputs: Vec<ConnectionSnapshotInput>,
    ) -> Result<Vec<VoiceCollectionGroup>, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        if !book
            .managed
            .as_ref()
            .is_some_and(|policy| policy.layout.multi_server.enabled)
        {
            return Err(StoreError::InvalidProjection);
        }
        let mut id = book.next_connection_id;
        let mut session = book.last_session;
        let mut entries = Vec::with_capacity(inputs.len());
        for mut input in inputs {
            let key = ConnectionKey {
                source: ConnectionSource::Mock,
                connection_id: id,
            };
            id = increment(id)?;
            session = increment(session)?;
            for member in &mut input.members {
                rekey_legacy_member(&mut member.id, DecimalId(1), &key);
            }
            validate_members(&input.members)?;
            entries.push(Connection::from_input(key, session, DecimalU64(1), input));
        }
        let groups = entries.iter().map(|entry| entry.group.clone()).collect();
        book.next_connection_id = id;
        book.last_session = session;
        book.staged_mock = Some((layout, entries));
        Ok(groups)
    }

    // Compatibility input from the current-connection-only runtimes. The
    // producer's local ID stays in this mapping and never becomes an IPC key.
    pub(crate) fn sync_legacy_voice_baseline(
        &self,
        source: ConnectionSource,
        snapshot: Option<VoiceSnapshot>,
        now: u64,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        if book.managed.is_none() {
            return Ok(());
        }
        let previous = book.legacy_keys.get(&source).cloned();
        let Some(mut snapshot) = snapshot else {
            if let Some((_, key)) = previous {
                self.disconnect_locked(&mut state, &key, now)?;
                state.connections.legacy_keys.remove(&source);
            }
            return Ok(());
        };
        validate_members(&snapshot.members)?;
        let wire_id = snapshot.connection_id;
        let previous_key = previous.as_ref().map(|(_, key)| key);
        let same_key = previous
            .as_ref()
            .filter(|(id, key)| (*id == wire_id || id.is_none()) && book.entries.contains_key(key))
            .map(|(_, key)| key);
        let next_id = if same_key.is_none() {
            increment(book.next_connection_id)?
        } else {
            book.next_connection_id
        };
        let key = same_key.cloned().unwrap_or(ConnectionKey {
            source,
            connection_id: book.next_connection_id,
        });
        if let Some(wire_id) = wire_id {
            for member in &mut snapshot.members {
                rekey_legacy_member(&mut member.id, wire_id, &key);
            }
        }
        let old = book.entries.get(&key);
        let previous_admission = book.admissions.get(&key).copied();
        let channel = snapshot.channel_id.map(|id| DecimalU64(id.0));
        let in_server = wire_id.is_some();
        let (session, revision) = match old {
            Some(old) if old.group.snapshot.channel_id == channel && old.in_server == in_server => {
                (
                    old.group.snapshot.session_id,
                    increment(old.group.snapshot.revision)?,
                )
            }
            _ => (increment(book.last_session)?, DecimalU64(1)),
        };
        let timestamp_ms = snapshot.updated_at_ms;
        let mic_evidence = legacy_ts3_mic(source, snapshot.sync_state, &snapshot.members);
        let mut entry = Connection::from_input(
            key.clone(),
            session,
            revision,
            ConnectionSnapshotInput {
                in_server,
                server_name: snapshot.server_name,
                self_client_id: snapshot.self_client_id.map(|id| DecimalU64(id.0)),
                channel_id: channel,
                channel_name: snapshot.channel_name,
                sync_state: snapshot.sync_state,
                members: snapshot.members,
                timestamp_ms,
                mic_evidence,
            },
        );
        if let Some(old) = old {
            entry.hidden = old.hidden;
            if old.group.snapshot.session_id == session && entry.is_ready() {
                entry.last_self_talk_ms = old.last_self_talk_ms;
                record_self_talk(
                    &mut entry,
                    self_talking(&old.group.snapshot.members)
                        .map(|member| member.talk_started_at_ms),
                    timestamp_ms,
                );
            }
        }
        if let Some(previous_key) = previous_key.filter(|previous_key| **previous_key != key) {
            book.entries.remove(previous_key);
        }
        book.next_connection_id = next_id;
        book.last_session = book.last_session.max(session);
        book.entries.insert(key.clone(), entry);
        book.legacy_keys.insert(source, (wire_id, key.clone()));
        book.managed
            .as_mut()
            .expect("managed projection")
            .arbiter
            .set_current(key.clone());
        self.reproject(&mut state, ProjectionChange::Passive, None, Some(now))?;
        self.publish_replaced_group(&state, &key, previous_admission);
        self.publish_connection_status(&mut state);
        Ok(())
    }

    pub(crate) fn mark_legacy_voice_syncing(
        &self,
        source: ConnectionSource,
        now: u64,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let Some(entry) = book
            .legacy_keys
            .get(&source)
            .and_then(|(_, key)| book.entries.get_mut(key))
        else {
            return Ok(());
        };
        if entry.group.snapshot.sync_state == SyncState::Syncing {
            return Ok(());
        }
        entry.group.snapshot.revision = increment(entry.group.snapshot.revision)?;
        entry.group.snapshot.sync_state = SyncState::Syncing;
        entry.group.snapshot.members.clear();
        entry.group.sequence = DecimalU64(0);
        entry.activity_watermark = DecimalU64(0);
        entry.group.mic_evidence = MicEvidence::None;
        self.reproject(&mut state, ProjectionChange::Passive, None, Some(now))?;
        self.publish_connection_status(&mut state);
        Ok(())
    }

    pub(crate) fn apply_legacy_voice_change(
        &self,
        source: ConnectionSource,
        mut change: MemberChange,
        now: u64,
    ) -> Result<(), StoreError> {
        let baseline = {
            let state = self.lock()?;
            let book = &state.connections;
            book.legacy_keys.get(&source).and_then(|(wire_id, key)| {
                book.entries
                    .get(key)
                    .map(|entry| (*wire_id, key.clone(), entry.group.cursor()))
            })
        };
        if let Some((wire_id, key, cursor)) = baseline {
            if let Some(wire_id) = wire_id {
                let id = match &mut change {
                    MemberChange::Upsert { member, .. } => &mut member.id,
                    MemberChange::Update { member_id, .. }
                    | MemberChange::Remove { member_id, .. } => member_id,
                };
                rekey_legacy_member(id, wire_id, &key);
            }
            let committed = self.apply_connection_delta(
                &key,
                cursor,
                ConnectionChange::Member(change),
                now,
                ActivityDelivery::Immediate,
            )?;
            if source == ConnectionSource::Ts3 {
                if let (Some(committed), Some(group)) = (committed, self.connection_baseline(&key)?)
                {
                    self.apply_connection_delta(
                        &key,
                        committed.cursor,
                        ConnectionChange::MicEvidence(legacy_ts3_mic(
                            source,
                            group.snapshot.sync_state,
                            &group.snapshot.members,
                        )),
                        now,
                        ActivityDelivery::Silent,
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn clear_mock_connections(&self) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        let keys: Vec<_> = state
            .connections
            .entries
            .keys()
            .filter(|key| key.source == ConnectionSource::Mock)
            .cloned()
            .collect();
        state.connections.mock_layout = None;
        state.connections.staged_mock = None;
        self.remove_connections(&mut state, &keys)?;
        state
            .connections
            .legacy_keys
            .remove(&ConnectionSource::Mock);
        Ok(())
    }

    pub(crate) fn collection_deadlines(&self) -> tokio::sync::watch::Receiver<Option<u64>> {
        self.collection_deadline.subscribe()
    }

    pub(crate) fn arbitrate_collection_if_due(&self, now: u64) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        if self
            .collection_deadline
            .borrow()
            .is_some_and(|deadline| deadline <= now)
        {
            self.reproject(&mut state, ProjectionChange::Passive, None, Some(now))?;
            self.publish_connection_status(&mut state);
        }
        Ok(())
    }

    /// A current-connection hint changes eligibility within the winning source in single mode.
    pub fn set_current_voice_connection(&self, key: &ConnectionKey) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        if !book.entries.contains_key(key) {
            return Ok(false);
        }
        let Some(policy) = &mut book.managed else {
            return Ok(false);
        };
        policy.arbiter.set_current(key.clone());
        self.reproject(&mut state, ProjectionChange::Passive, None, None)?;
        self.publish_connection_status(&mut state);
        Ok(true)
    }

    pub(crate) fn clear_current_voice_connection(
        &self,
        source: ConnectionSource,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        if let Some(policy) = &mut state.connections.managed {
            policy.arbiter.clear_current(source);
            self.reproject(&mut state, ProjectionChange::Passive, None, None)?;
            self.publish_connection_status(&mut state);
        }
        Ok(())
    }

    fn reproject(
        &self,
        state: &mut State,
        change: ProjectionChange,
        updated: Option<&ConnectionKey>,
        now: Option<u64>,
    ) -> Result<(), StoreError> {
        self.reproject_many(
            state,
            change,
            updated.map_or(&[], std::slice::from_ref),
            now,
        )
    }

    fn reproject_many(
        &self,
        state: &mut State,
        change: ProjectionChange,
        updated: &[ConnectionKey],
        now: Option<u64>,
    ) -> Result<(), StoreError> {
        let book = &mut state.connections;
        let Some(policy) = &mut book.managed else {
            return Ok(());
        };
        let now = now
            .unwrap_or_else(|| (policy.clock)())
            .max(policy.last_evaluated_ms);
        policy.last_evaluated_ms = now;
        let candidates: Vec<_> = book
            .entries
            .values()
            .map(|entry| Candidate {
                key: &entry.group.key,
                mic: entry.group.mic_evidence,
                last_talk: entry.last_self_talk_ms,
                ready: entry.is_ready(),
                hidden: entry.hidden,
                placeholder_until: entry.placeholder_deadline_ms,
            })
            .collect();
        let mut layout = policy.layout.clone();
        if let Some(mock_layout) = book
            .mock_layout
            .as_ref()
            .filter(|_| policy.mock_enabled && layout.multi_server.enabled)
        {
            layout.multi_server.clone_from(mock_layout);
        }
        layout.height_priority_keys.clear();
        layout.overflow_server_count = 0;
        let projection = policy.arbiter.select(
            book.projection.as_ref(),
            CollectionProjection {
                mode: policy.mode,
                mock_enabled: policy.mock_enabled,
                keys: Vec::new(),
                layout,
            },
            policy.preferred,
            &candidates,
            now,
            change,
        );
        let deadline = policy.arbiter.deadline();
        let selected_update = updated.iter().any(|key| projection.keys.contains(key));
        if let Some(version) = book.projection_version(&projection, selected_update)? {
            self.publish_projection_many(state, projection, version, updated);
        }
        self.collection_deadline.send_if_modified(|old| {
            let changed = *old != deadline;
            *old = deadline;
            changed
        });
        Ok(())
    }

    pub fn collection_snapshot(&self) -> Result<VoiceCollectionSnapshot, StoreError> {
        let state = self.lock()?;
        let book = &state.connections;
        Ok(VoiceCollectionSnapshot {
            view_epoch: book.version.view_epoch,
            collection_revision: book.version.collection_revision,
            groups: book.selected().map(|entry| entry.group.clone()).collect(),
            layout: book
                .projection
                .as_ref()
                .map(|view| view.layout.clone())
                .unwrap_or_default(),
        })
    }

    pub fn group_snapshot(
        &self,
        key: &ConnectionKey,
    ) -> Result<VoiceGroupSnapshotReply, StoreError> {
        let state = self.lock()?;
        let book = &state.connections;
        Ok(VoiceGroupSnapshotReply {
            version: book.version,
            group: book
                .admissions
                .contains_key(key)
                .then(|| book.entries[key].group.clone()),
        })
    }

    /// Read one group's authoritative baseline. The consumer checks the echoed
    /// token and compares the response against any baseline installed in flight.
    pub fn recover_voice_group(
        &self,
        request: &VoiceGroupRecoveryRequest,
    ) -> Result<VoiceGroupRecoveryResponse, StoreError> {
        let state = self.lock()?;
        let book = &state.connections;
        let version = book.version;
        if request.view_epoch != version.view_epoch
            || request.collection_revision > version.collection_revision
            || request.collection_revision < book.recovery_floor
            || request.admission > request.collection_revision
        {
            return Err(StoreError::StaleRecovery);
        }
        let group = if let Some(admission) = book.admissions.get(&request.key) {
            let group = &book.entries[&request.key].group;
            if *admission != request.admission || group.cursor() < request.known_cursor {
                return Err(StoreError::StaleRecovery);
            }
            Some(group.clone())
        } else {
            if !book.removals.iter().rev().any(|barrier| {
                barrier.key == request.key
                    && barrier.removal_collection_revision > request.collection_revision
            }) {
                return Err(StoreError::StaleRecovery);
            }
            None
        };
        Ok(VoiceGroupRecoveryResponse {
            token: request.token,
            view_epoch: version.view_epoch,
            collection_revision: version.collection_revision,
            key: request.key.clone(),
            admission: request.admission,
            group,
        })
    }

    pub fn voice_connections(&self) -> Result<VoiceConnectionsSnapshot, StoreError> {
        Ok(self.lock()?.connections.published_connections.clone())
    }

    /// Creates an adapter-owned connection lifetime. IDs are never reused.
    pub fn open_connection(
        &self,
        source: ConnectionSource,
        input: ConnectionSnapshotInput,
    ) -> Result<VoiceCollectionGroup, StoreError> {
        let mut input = input;
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let key = ConnectionKey {
            source,
            connection_id: book.next_connection_id,
        };
        if source == ConnectionSource::Mock {
            for member in &mut input.members {
                rekey_legacy_member(&mut member.id, DecimalId(1), &key);
            }
        }
        validate_members(&input.members)?;
        let next_id = increment(book.next_connection_id)?;
        let session = increment(book.last_session)?;
        let entry = Connection::from_input(key.clone(), session, DecimalU64(1), input);
        let group = entry.group.clone();
        book.entries.insert(key, entry);
        book.next_connection_id = next_id;
        book.last_session = session;
        self.reproject(&mut state, ProjectionChange::Passive, None, None)?;
        self.publish_connection_status(&mut state);
        Ok(group)
    }

    /// Prepare all replacement entries before publishing a single TS3 projection.
    pub(crate) fn apply_ts3_connections(
        &self,
        status: Ts3Status,
        changes: Vec<(u64, Ts3ConnectionUpdate)>,
        focus: Option<Option<u64>>,
        disconnect: bool,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let now = book
            .managed
            .as_ref()
            .map_or(0, |policy| (policy.clock)().max(policy.last_evaluated_ms));
        let mut keys = book.ts3_keys.clone();
        let mut next_id = book.next_connection_id;
        let mut last_session = book.last_session;
        let mut plan = Vec::with_capacity(changes.len().max(keys.len()));
        let mut updated = Vec::new();
        if disconnect {
            for (_, (key, _)) in std::mem::take(&mut keys) {
                let placeholder = match book.entries.get(&key) {
                    Some(entry)
                        if book
                            .managed
                            .as_ref()
                            .is_some_and(|policy| policy.layout.multi_server.enabled)
                            && entry.is_ready()
                            && book.admissions.contains_key(&key) =>
                    {
                        last_session = increment(last_session)?;
                        updated.push(key.clone());
                        Some(make_placeholder(entry, last_session, now, now)?)
                    }
                    _ => None,
                };
                plan.push((key, placeholder));
            }
        }
        for (id, change) in changes {
            match change {
                Ts3ConnectionUpdate::Remove => {
                    if let Some((key, _)) = keys.remove(&id) {
                        plan.push((key, None));
                    }
                }
                Ts3ConnectionUpdate::Snapshot {
                    voice_session,
                    mut input,
                } => {
                    let (key, previous_voice) = match keys.get(&id) {
                        Some((key, voice)) => (key.clone(), *voice),
                        None => {
                            let key = ConnectionKey {
                                source: ConnectionSource::Ts3,
                                connection_id: next_id,
                            };
                            next_id = increment(next_id)?;
                            (key, None)
                        }
                    };
                    for member in &mut input.members {
                        rekey_legacy_member(&mut member.id, DecimalId(id), &key);
                    }
                    validate_members(&input.members)?;
                    let next = if let Some(entry) = book.entries.get(&key) {
                        replacement(
                            entry,
                            last_session,
                            input,
                            voice_session.is_some() && previous_voice != voice_session,
                        )?
                    } else {
                        Connection::from_input(
                            key.clone(),
                            increment(last_session)?,
                            DecimalU64(1),
                            input,
                        )
                    };
                    last_session = last_session.max(next.group.snapshot.session_id);
                    updated.push(key.clone());
                    keys.insert(id, (key.clone(), voice_session.or(previous_voice)));
                    plan.push((key, Some(next)));
                }
            }
        }

        for (key, entry) in plan {
            if let Some(entry) = entry {
                book.entries.insert(key, entry);
            } else {
                book.entries.remove(&key);
            }
        }
        book.ts3_keys = keys;
        book.next_connection_id = next_id;
        book.last_session = last_session;
        book.ts3_batch_syncing = status.syncing;
        if let Some((focus, policy)) = focus.zip(book.managed.as_mut()) {
            if let Some((key, _)) = focus.and_then(|id| book.ts3_keys.get(&id)) {
                policy.arbiter.set_current(key.clone());
            } else {
                policy.arbiter.clear_current(ConnectionSource::Ts3);
            }
        }
        let change = if disconnect && !updated.is_empty() {
            ProjectionChange::Placeholder
        } else {
            ProjectionChange::Passive
        };
        if disconnect {
            self.reproject_many(&mut state, change, &updated, Some(now))?;
        } else {
            let previous_admissions: Vec<_> = updated
                .iter()
                .map(|key| state.connections.admissions.get(key).copied())
                .collect();
            self.reproject(&mut state, change, None, Some(now))?;
            // The collection contract reserves updatedGroups for placeholders.
            // Ready replacements are installed together above, then announced
            // through the existing per-group snapshot events.
            for (key, previous) in updated.iter().zip(previous_admissions) {
                self.publish_replaced_group(&state, key, previous);
            }
        }
        let mut next_status = state.source_status.clone();
        next_status.ts3 = status;
        self.commit_source_status(&mut state, next_status);
        self.publish_connection_status(&mut state);
        Ok(())
    }

    pub(crate) fn ts3_connection_baseline(
        &self,
        id: u64,
    ) -> Result<Option<VoiceCollectionGroup>, StoreError> {
        let state = self.lock()?;
        let book = &state.connections;
        Ok(book
            .ts3_keys
            .get(&id)
            .and_then(|(key, _)| book.entries.get(key))
            .map(|entry| entry.group.clone()))
    }

    /// Returns adapter state even while the connection is outside the view.
    pub fn connection_baseline(
        &self,
        key: &ConnectionKey,
    ) -> Result<Option<VoiceCollectionGroup>, StoreError> {
        Ok(self
            .lock()?
            .connections
            .entries
            .get(key)
            .map(|entry| entry.group.clone()))
    }

    /// Compare-and-replace prevents a delayed producer snapshot from overwriting
    /// any intervening baseline or member changes for this connection.
    pub fn replace_connection_snapshot(
        &self,
        key: &ConnectionKey,
        expected: VoiceGroupCursor,
        input: ConnectionSnapshotInput,
    ) -> Result<Option<VoiceGroupCursor>, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let Some(entry) = book
            .entries
            .get(key)
            .filter(|entry| !entry.group.reconnecting && entry.group.cursor() == expected)
        else {
            return Ok(None);
        };
        validate_members(&input.members)?;
        let next = replacement(entry, book.last_session, input, false)?;
        let session = next.group.snapshot.session_id;
        let previous_admission = book.admissions.get(key).copied();
        let cursor = next.group.cursor();
        book.entries.insert(key.clone(), next);
        book.last_session = book.last_session.max(session);
        self.reproject(&mut state, ProjectionChange::Passive, None, None)?;
        self.publish_replaced_group(&state, key, previous_admission);
        self.publish_connection_status(&mut state);
        Ok(Some(cursor))
    }

    fn publish_replaced_group(
        &self,
        state: &State,
        key: &ConnectionKey,
        previous_admission: Option<DecimalU64>,
    ) {
        let book = &state.connections;
        if previous_admission.is_some() && book.admissions.get(key).copied() == previous_admission {
            (self.publish_collection)(CollectionVoiceEvent::Snapshot {
                event: &VoiceGroupSnapshotEvent {
                    version: book.version,
                    group: &book.entries[key].group,
                },
                has_valid_data: book.has_valid_data().unwrap_or_default(),
            });
        }
    }

    /// Arbiter supplies ordered keys and height priority. A projection change
    /// never resets connection baselines.
    pub fn set_collection_projection(
        &self,
        mut next: CollectionProjection,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &state.connections;
        if book.managed.is_some() {
            return Err(StoreError::InvalidProjection);
        }
        let keys: HashSet<_> = next.keys.iter().collect();
        let priority: HashSet<_> = next.layout.height_priority_keys.iter().collect();
        let valid_layout = if next.layout.multi_server.enabled {
            priority == keys
                && priority.len() == next.layout.height_priority_keys.len()
                && next.keys.len() <= usize::from(next.layout.multi_server.max_visible_servers)
        } else {
            priority.is_empty() && next.layout.overflow_server_count == 0 && keys.len() <= 1
        };
        if !valid_layout
            || !next.layout.scale.is_finite()
            || keys.len() != next.keys.len()
            || next.keys.iter().any(|key| {
                !book.entries.get(key).is_some_and(|entry| {
                    !entry.hidden && (entry.is_ready() || book.admissions.contains_key(key))
                })
            })
        {
            return Err(StoreError::InvalidProjection);
        }
        next.layout
            .height_priority_keys
            .sort_by_key(|key| book.entries[key].group.reconnecting);
        let Some(version) = book.projection_version(&next, false)? else {
            return Ok(false);
        };
        if version.view_epoch != book.version.view_epoch
            && next
                .keys
                .iter()
                .any(|key| book.entries[key].group.reconnecting)
        {
            return Err(StoreError::InvalidProjection);
        }
        self.publish_projection(&mut state, next, version, None);
        self.publish_connection_status(&mut state);
        Ok(true)
    }

    /// Update eligibility only. The Arbiter decides which eligible group fills
    /// the vacated slot. Hiding a placeholder closes its disconnected lifetime.
    pub fn set_connection_hidden(
        &self,
        key: &ConnectionKey,
        hidden: bool,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        if let Some(policy) = &book.managed {
            let now = (policy.clock)().max(policy.last_evaluated_ms);
            let Some(entry) = book.entries.get_mut(key).filter(|entry| {
                entry
                    .placeholder_deadline_ms
                    .is_none_or(|deadline| deadline > now)
            }) else {
                return Ok(false);
            };
            if entry.hidden != hidden {
                entry.hidden = hidden;
                self.reproject(&mut state, ProjectionChange::Explicit, None, Some(now))?;
                self.publish_connection_status(&mut state);
            }
            return Ok(true);
        }
        let Some(entry) = book.entries.get(key) else {
            return Ok(false);
        };
        if entry.hidden == hidden {
            return Ok(true);
        }
        if hidden && entry.group.reconnecting {
            return self.remove_connections(&mut state, std::slice::from_ref(key));
        }
        let projection = if hidden {
            book.removal_plan(std::slice::from_ref(key))?
        } else {
            None
        };
        book.entries
            .get_mut(key)
            .expect("current connection")
            .hidden = hidden;
        if let Some((next, version)) = projection {
            self.publish_projection(&mut state, next, version, None);
        }
        self.publish_connection_status(&mut state);
        Ok(true)
    }

    /// Atomically publish the invalidated baseline and its lower layout
    /// priority. The Arbiter owns eligibility and schedules the deadline.
    pub fn retain_reconnecting_placeholder(
        &self,
        key: &ConnectionKey,
        expected: VoiceGroupCursor,
        timestamp_ms: u64,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let Some(entry) = book.entries.get(key).filter(|entry| {
            entry.is_ready()
                && entry.group.cursor() == expected
                && book.admissions.contains_key(key)
        }) else {
            return Ok(false);
        };
        if book.managed.is_some() {
            return self.disconnect_locked(&mut state, key, timestamp_ms);
        }
        let mut next = book.projection.clone().expect("selected connection");
        let priority = &mut next.layout.height_priority_keys;
        if let Some(index) = priority.iter().position(|candidate| candidate == key) {
            priority.remove(index);
            let first_placeholder = priority
                .iter()
                .position(|other| book.entries[other].group.reconnecting)
                .unwrap_or(priority.len());
            priority.insert(first_placeholder, key.clone());
        }
        let version = book
            .projection_version(&next, true)?
            .expect("placeholder changes structure");
        let session = increment(book.last_session)?;
        let placeholder = make_placeholder(entry, session, timestamp_ms, timestamp_ms)?;
        book.last_session = session;
        book.entries.insert(key.clone(), placeholder);
        self.publish_projection(&mut state, next, version, Some(key));
        self.publish_connection_status(&mut state);
        Ok(true)
    }

    /// Remove an offline lifetime, retaining the original slot only if it is
    /// currently admitted and the managed policy permits a placeholder.
    pub fn disconnect_voice_connection(
        &self,
        key: &ConnectionKey,
        expected: VoiceGroupCursor,
        timestamp_ms: u64,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        if !book
            .entries
            .get(key)
            .is_some_and(|entry| !entry.group.reconnecting && entry.group.cursor() == expected)
        {
            return Ok(false);
        }
        self.disconnect_locked(&mut state, key, timestamp_ms)
    }

    fn disconnect_locked(
        &self,
        state: &mut State,
        key: &ConnectionKey,
        timestamp_ms: u64,
    ) -> Result<bool, StoreError> {
        let book = &mut state.connections;
        if let Some((policy, entry)) = book.managed.as_ref().zip(book.entries.get(key)) {
            if policy.layout.multi_server.enabled
                && entry.is_ready()
                && book.admissions.contains_key(key)
            {
                let now = (policy.clock)().max(policy.last_evaluated_ms);
                let placeholder =
                    make_placeholder(entry, increment(book.last_session)?, timestamp_ms, now)?;
                book.last_session = placeholder.group.snapshot.session_id;
                book.entries.insert(key.clone(), placeholder);
                self.reproject(state, ProjectionChange::Placeholder, Some(key), Some(now))?;
                self.publish_connection_status(state);
                return Ok(true);
            }
        }
        self.remove_connections(state, std::slice::from_ref(key))
    }

    pub fn next_placeholder_deadline_ms(&self) -> Result<Option<u64>, StoreError> {
        Ok(self
            .lock()?
            .connections
            .entries
            .values()
            .filter_map(|entry| entry.placeholder_deadline_ms)
            .min())
    }

    pub fn expire_connection_placeholders(&self, timestamp_ms: u64) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        if state.connections.managed.is_some() {
            let previous = state.connections.version;
            self.reproject(
                &mut state,
                ProjectionChange::Passive,
                None,
                Some(timestamp_ms),
            )?;
            self.publish_connection_status(&mut state);
            return Ok(state.connections.version != previous);
        }
        let keys: Vec<_> = state
            .connections
            .entries
            .values()
            .filter(|entry| {
                entry
                    .placeholder_deadline_ms
                    .is_some_and(|deadline| deadline <= timestamp_ms)
            })
            .map(|entry| entry.group.key.clone())
            .collect();
        self.remove_connections(&mut state, &keys)
    }

    pub fn remove_connection(&self, key: &ConnectionKey) -> Result<bool, StoreError> {
        self.remove_connections(&mut *self.lock()?, std::slice::from_ref(key))
    }

    fn remove_connections(
        &self,
        state: &mut State,
        keys: &[ConnectionKey],
    ) -> Result<bool, StoreError> {
        let book = &mut state.connections;
        if !keys.iter().any(|key| book.entries.contains_key(key)) {
            return Ok(false);
        }
        if book.managed.is_some() {
            for key in keys {
                book.entries.remove(key);
            }
            self.reproject(state, ProjectionChange::Passive, None, None)?;
            self.publish_connection_status(state);
            return Ok(true);
        }
        let plan = book.removal_plan(keys)?;
        for key in keys {
            book.entries.remove(key);
        }
        if let Some((next, version)) = plan {
            self.publish_projection(state, next, version, None);
        }
        self.publish_connection_status(state);
        Ok(true)
    }

    fn publish_projection(
        &self,
        state: &mut State,
        next: CollectionProjection,
        version: VoiceCollectionVersion,
        updated: Option<&ConnectionKey>,
    ) {
        self.publish_projection_many(
            state,
            next,
            version,
            updated.map_or(&[], std::slice::from_ref),
        );
    }

    fn publish_projection_many(
        &self,
        state: &mut State,
        next: CollectionProjection,
        version: VoiceCollectionVersion,
        updated: &[ConnectionKey],
    ) {
        let event = state.connections.apply_projection(next, version, updated);
        (self.publish_collection)(CollectionVoiceEvent::Collection {
            event: &event,
            has_valid_data: state.has_valid_data(),
        });
    }

    fn publish_connection_status(&self, state: &mut State) {
        self.commit_source_status(state, state.source_status.clone());
        let snapshot = state.connections.connection_status();
        if snapshot != state.connections.published_connections {
            state.connections.published_connections = snapshot;
            (self.publish_collection)(CollectionVoiceEvent::ConnectionsChanged);
        }
    }

    pub fn apply_connection_delta(
        &self,
        key: &ConnectionKey,
        expected: VoiceGroupCursor,
        change: ConnectionChange,
        timestamp_ms: u64,
        activity_delivery: ActivityDelivery,
    ) -> Result<Option<ConnectionDeltaCommit>, StoreError> {
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let previous_admission = book.admissions.get(key).copied();
        let Some(entry) = book
            .entries
            .get_mut(key)
            .filter(|entry| entry.is_ready() && entry.group.cursor() == expected)
        else {
            return Ok(None);
        };
        let sequence = increment(expected.sequence)?;
        let mut event = VoiceCollectionDeltaEvent {
            view_epoch: book.version.view_epoch,
            collection_revision: book.version.collection_revision,
            key: key.clone(),
            session_id: expected.session_id,
            revision: expected.revision,
            sequence,
            kind: VoiceCollectionDeltaKind::GroupUpdated,
            source: None,
            server_label: None,
            member_id: None,
            patch: None,
            member: None,
            mic_evidence: None,
            timestamp_ms,
        };
        let previous_talk =
            self_talking(&entry.group.snapshot.members).map(|member| member.talk_started_at_ms);
        let group = &mut entry.group;
        let mut activity = None;
        match change {
            ConnectionChange::Member(change) => {
                let Some(applied) = apply_member_change(&mut group.snapshot.members, change) else {
                    return Ok(None);
                };
                event.kind = match applied.kind {
                    VoiceDeltaKind::TalkChanged => VoiceCollectionDeltaKind::TalkChanged,
                    VoiceDeltaKind::MemberUpdated => VoiceCollectionDeltaKind::MemberUpdated,
                    VoiceDeltaKind::MemberJoined => VoiceCollectionDeltaKind::MemberJoined,
                    VoiceDeltaKind::MemberLeft => VoiceCollectionDeltaKind::MemberLeft,
                };
                if let Some((kind, nickname, reason)) = applied.activity {
                    activity = Some(RoutedVoiceActivity {
                        version: book.version,
                        key: key.clone(),
                        cursor: VoiceGroupCursor {
                            sequence,
                            ..expected
                        },
                        event_id: format!(
                            "{}:{}:{}",
                            expected.session_id.0, expected.revision.0, sequence.0
                        ),
                        source: key.source,
                        server_label: group.snapshot.server_name.clone(),
                        kind,
                        member_id: applied.member_id.clone(),
                        nickname,
                        reason,
                        timestamp_ms,
                    });
                }
                event.member_id = Some(applied.member_id);
                event.member = applied.member;
                event.patch = applied.patch;
            }
            ConnectionChange::MicEvidence(evidence) => {
                if group.mic_evidence == evidence {
                    return Ok(None);
                }
                group.mic_evidence = evidence;
                event.mic_evidence = Some(evidence);
            }
        }
        group.sequence = sequence;
        group.snapshot.updated_at_ms = timestamp_ms;
        let cursor = group.cursor();
        record_self_talk(entry, previous_talk, timestamp_ms);
        self.reproject(&mut state, ProjectionChange::Passive, None, None)?;
        let book = &mut state.connections;
        let retained =
            previous_admission.is_some() && book.admissions.get(key).copied() == previous_admission;
        event.view_epoch = book.version.view_epoch;
        event.collection_revision = book.version.collection_revision;
        if retained {
            (self.publish_collection)(CollectionVoiceEvent::Delta {
                event: &event,
                has_valid_data: book.has_valid_data().unwrap_or_default(),
            });
        }
        let activity = activity.filter(|_| retained).and_then(|mut event| {
            event.version = book.version;
            book.accepts_activity(&event).then_some(event)
        });
        let activity = match activity_delivery {
            ActivityDelivery::Deferred => activity,
            ActivityDelivery::Immediate => {
                if let Some(activity) = activity {
                    self.dispatch_connection_activity(book, &activity);
                }
                None
            }
            ActivityDelivery::Silent => None,
        };
        Ok(Some(ConnectionDeltaCommit { cursor, activity }))
    }

    pub fn publish_connection_activity(
        &self,
        activity: RoutedVoiceActivity,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        Ok(self.dispatch_connection_activity(&mut state.connections, &activity))
    }

    fn dispatch_connection_activity(
        &self,
        book: &mut Connections,
        activity: &RoutedVoiceActivity,
    ) -> bool {
        if !book.accepts_activity(activity) {
            return false;
        }
        book.entries
            .get_mut(&activity.key)
            .expect("current activity group")
            .activity_watermark = activity.cursor.sequence;
        (self.publish_collection)(CollectionVoiceEvent::Activity(activity));
        true
    }
}

impl Connections {
    fn accepts_activity(&self, event: &RoutedVoiceActivity) -> bool {
        let Some(admission) = self.admissions.get(&event.key) else {
            return false;
        };
        let entry = &self.entries[&event.key];
        let cursor = entry.group.cursor();
        event.version.view_epoch == self.version.view_epoch
            && event.version.collection_revision >= *admission
            && event.cursor.session_id == cursor.session_id
            && event.cursor.revision == cursor.revision
            && event.cursor.sequence <= cursor.sequence
            && event.cursor.sequence > entry.activity_watermark
            && entry.is_ready()
            && self
                .projection
                .as_ref()
                .is_some_and(|view| view.layout.activity_feed_enabled)
    }
}

fn increment(value: DecimalU64) -> Result<DecimalU64, StoreError> {
    value
        .0
        .checked_add(1)
        .map(DecimalU64)
        .ok_or(StoreError::CounterExhausted)
}

#[cfg(test)]
mod tests;
