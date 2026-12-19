use std::collections::{BTreeMap, HashSet, VecDeque};

use serde::Serialize;

use crate::domain::{
    ActivityKind, ChannelMember, ConnectionKey, ConnectionSource, DataSourceMode, DecimalU64,
    MicEvidence, SourceStatus, SyncState, VoiceCollectionDeltaEvent, VoiceCollectionDeltaKind,
    VoiceCollectionEvent, VoiceCollectionGroup, VoiceCollectionGroupSnapshot,
    VoiceCollectionLayout, VoiceCollectionRemovalBarrier, VoiceCollectionSnapshot,
    VoiceCollectionVersion, VoiceConnectionStatus, VoiceConnectionsSnapshot, VoiceDeltaKind,
    VoiceGroupCursor, VoiceGroupRecoveryRequest, VoiceGroupRecoveryResponse,
    RECONNECTING_PLACEHOLDER_TTL_MS,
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
            *syncing = false;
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
        updated: Option<&ConnectionKey>,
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
            if added || updated == Some(key) || feed_changed {
                let entry = self.entries.get_mut(key).expect("validated projection");
                entry.anchor_activity();
                if added {
                    added_groups.push(entry.group.clone());
                } else if updated == Some(key) {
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

impl VoiceStateStore {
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
        validate_members(&input.members)?;
        let mut state = self.lock()?;
        let book = &mut state.connections;
        let key = ConnectionKey {
            source,
            connection_id: book.next_connection_id,
        };
        let next_id = increment(book.next_connection_id)?;
        let session = increment(book.last_session)?;
        let entry = Connection::from_input(key.clone(), session, DecimalU64(1), input);
        let group = entry.group.clone();
        book.entries.insert(key, entry);
        book.next_connection_id = next_id;
        book.last_session = session;
        self.publish_connection_status(&mut state);
        Ok(group)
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
        let current = &entry.group.snapshot;
        let new_session = current.channel_id != input.channel_id
            || entry.in_server != input.in_server
            || (current.sync_state != SyncState::Invalidated
                && input.sync_state == SyncState::Invalidated);
        let (session, revision) = if new_session {
            (increment(book.last_session)?, DecimalU64(1))
        } else {
            (expected.session_id, increment(expected.revision)?)
        };
        let mut next = Connection::from_input(key.clone(), session, revision, input);
        next.hidden = entry.hidden;
        let cursor = next.group.cursor();
        book.entries.insert(key.clone(), next);
        if new_session {
            book.last_session = session;
        }
        if book.admissions.contains_key(key) {
            (self.publish_collection)(CollectionVoiceEvent::Snapshot {
                event: &VoiceGroupSnapshotEvent {
                    version: book.version,
                    group: &book.entries[key].group,
                },
                has_valid_data: book.has_valid_data().unwrap_or_default(),
            });
        }
        self.publish_connection_status(&mut state);
        Ok(Some(cursor))
    }

    /// Arbiter supplies ordered keys and height priority. A projection change
    /// never resets connection baselines.
    pub fn set_collection_projection(
        &self,
        mut next: CollectionProjection,
    ) -> Result<bool, StoreError> {
        let mut state = self.lock()?;
        let book = &state.connections;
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
        let deadline = timestamp_ms
            .checked_add(RECONNECTING_PLACEHOLDER_TTL_MS)
            .ok_or(StoreError::CounterExhausted)?;
        let mut placeholder = Connection::from_input(
            key.clone(),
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
        book.last_session = session;
        book.entries.insert(key.clone(), placeholder);
        self.publish_projection(&mut state, next, version, Some(key));
        self.publish_connection_status(&mut state);
        Ok(true)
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
        if book.admissions.contains_key(key) {
            (self.publish_collection)(CollectionVoiceEvent::Delta {
                event: &event,
                has_valid_data: book.has_valid_data().unwrap_or_default(),
            });
        }
        let activity = activity.filter(|event| book.accepts_activity(event));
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
