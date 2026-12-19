//! One authenticated TCP and the independent lifecycles of its TS3 handlers.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use tokio::time::Instant;

use super::{
    protocol::{
        v2::{
            BatchHeader, BridgeFrame, ChunkAssembler, ConnectionData, ConnectionFrame,
            ConnectionHeader, ConnectionKind, InvalidationReason, MicEvidence, ReceivedFrame,
            ResyncScope, ScopedReason, V2Message,
        },
        Message, Pong, SnapshotPayload,
    },
    session::{BridgeEvent, SessionOutcome, V2Change, V2Update},
};

const MAX_CONNECTIONS: usize = 64;
const MAX_REMOVED: usize = 1024;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const FRAGMENT_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(1);
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);

type Baseline = (u64, u64);
type SessionResult<T = ()> = Result<T, ()>;

struct InvalidBody {
    kind: ConnectionKind,
    chunk_position: Option<(u32, u32)>,
}

#[derive(Default)]
struct Connection {
    // Only an installed snapshot or explicit invalidation advances this cursor.
    baseline: Baseline,
    failed_baseline: Option<Baseline>,
    authoritative: bool,
    ready: bool,
    recovery: Option<Recovery>,
}

struct Recovery {
    failures: u8,
    reason: ScopedReason,
    phase: RecoveryPhase,
    not_before: Instant,
}

enum RecoveryPhase {
    RetryAt(Instant),
    ResponseBy(Instant),
    Fragments,
    Covered,
}

struct Batch {
    id: u64,
    deadline: Instant,
    entries: BTreeMap<u64, Option<Delivery>>,
    focus: Option<u64>,
}

struct Delivery {
    baseline: Baseline,
    result: V2Change,
    failed: bool,
}

struct Fragments {
    header: ConnectionHeader,
    total: u32,
    next: u32,
    // After expiry or a local validation error, retain only framing metadata.
    deadline: Option<Instant>,
    failed: bool,
    assembly: ChunkAssembler,
}

pub(super) struct V2Session {
    session_id: String,
    last_seq: u64,
    last_batch: u64,
    initial: bool,
    reported_syncing: bool,
    full_deadline: Option<Instant>,
    full_requested: bool,
    upgraded: BTreeMap<u64, Baseline>,
    batch: Option<Batch>,
    connections: BTreeMap<u64, Connection>,
    removed: BTreeSet<u64>,
    fragments: Option<Fragments>,
    focus: Option<u64>,
}

impl V2Session {
    pub(super) fn new(session_id: String) -> Self {
        Self {
            session_id,
            last_seq: 0,
            last_batch: 0,
            initial: true,
            reported_syncing: true,
            full_deadline: None,
            full_requested: false,
            upgraded: BTreeMap::new(),
            batch: None,
            connections: BTreeMap::new(),
            removed: BTreeSet::new(),
            fragments: None,
            focus: None,
        }
    }

    pub(super) fn start(&mut self, now: Instant) {
        self.full_deadline = Some(now + BATCH_TIMEOUT);
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.full_deadline
            .into_iter()
            .chain(self.batch.as_ref().map(|batch| batch.deadline))
            .chain(
                self.fragments
                    .as_ref()
                    .and_then(|fragments| fragments.deadline),
            )
            .chain(self.connections.values().filter_map(|connection| {
                match connection.recovery.as_ref()?.phase {
                    RecoveryPhase::RetryAt(at) | RecoveryPhase::ResponseBy(at) => Some(at),
                    _ => None,
                }
            }))
            .min()
    }

    pub(super) fn request_full_sync(&mut self, now: Instant) -> SessionOutcome {
        if self.full_deadline.is_none() {
            self.full_requested = true;
        }
        self.tick(now)
    }

    pub(super) fn tick(&mut self, now: Instant) -> SessionOutcome {
        self.process(None, now)
    }

    pub(super) fn receive(&mut self, frame: ReceivedFrame, now: Instant) -> SessionOutcome {
        self.process(Some(frame), now)
    }

    fn process(&mut self, frame: Option<ReceivedFrame>, now: Instant) -> SessionOutcome {
        let mut outcome = SessionOutcome::default();
        let result = self.advance(now, &mut outcome).and_then(|()| {
            if let Some(frame) = frame {
                self.handle(frame, now, &mut outcome)?;
                self.advance(now, &mut outcome)?;
            }
            Ok(())
        });
        if result.is_err() {
            return SessionOutcome {
                close: true,
                ..SessionOutcome::default()
            };
        }
        let syncing = self.initial
            || self.batch.is_some()
            || self.full_deadline.is_some()
            || self
                .connections
                .values()
                .any(|entry| entry.recovery.is_some());
        if syncing != self.reported_syncing {
            self.reported_syncing = syncing;
            if let Some(BridgeEvent::V2Update { update, .. }) = outcome.events.last_mut() {
                update.syncing = Some(syncing);
            } else {
                self.update(Vec::new(), None, Some(syncing), &mut outcome);
            }
        }
        outcome
    }

    fn advance(&mut self, now: Instant, outcome: &mut SessionOutcome) -> SessionResult {
        if self.full_deadline.is_some_and(|deadline| now >= deadline)
            || self
                .batch
                .as_ref()
                .is_some_and(|batch| now >= batch.deadline)
        {
            return Err(());
        }
        if let Some(fragments) = &mut self.fragments {
            if fragments.deadline.is_some_and(|deadline| now >= deadline) {
                let header = fragments.header.clone();
                fragments.deadline = None;
                fragments.failed = true;
                let _ = fragments.assembly.finish();
                self.fail_baseline(&header, ScopedReason::ChunkTimeout, false, now, outcome)?;
            }
        }

        let expired: Vec<_> = self
            .connections
            .iter()
            .filter_map(
                |(&id, connection)| match connection.recovery.as_ref()?.phase {
                    RecoveryPhase::ResponseBy(at) if now >= at => Some(id),
                    _ => None,
                },
            )
            .collect();
        for id in expired {
            let connection = self.connections.get_mut(&id).ok_or(())?;
            let recovery = connection.recovery.as_mut().ok_or(())?;
            Self::fail_attempt(recovery, now);
        }
        for (&id, connection) in &self.connections {
            if connection
                .recovery
                .as_ref()
                .is_some_and(|recovery| recovery.failures >= 3)
            {
                self.upgraded.entry(id).or_insert(connection.baseline);
            }
        }
        if (self.full_requested || !self.upgraded.is_empty())
            && self.batch.is_none()
            && self.full_deadline.is_none()
        {
            self.full_requested = false;
            self.cover_local_requests();
            self.full_deadline = Some(now + BATCH_TIMEOUT);
            self.resync(ResyncScope::All, outcome);
        }
        if self.batch.is_none() && self.full_deadline.is_none() {
            let mut requests = Vec::new();
            for (&id, connection) in &mut self.connections {
                if let Some(recovery) = &mut connection.recovery {
                    if matches!(recovery.phase, RecoveryPhase::RetryAt(at) if now >= at) {
                        recovery.not_before = now + RETRY_DELAY;
                        recovery.phase = RecoveryPhase::ResponseBy(now + RESPONSE_TIMEOUT);
                        requests.push(ResyncScope::Connection {
                            connection_id: id,
                            reason: recovery.reason,
                        });
                    }
                }
            }
            for request in requests {
                self.resync(request, outcome);
            }
        }
        Ok(())
    }

    fn fail_attempt(recovery: &mut Recovery, now: Instant) {
        recovery.failures += 1;
        recovery.not_before = now + RETRY_DELAY;
        recovery.phase = RecoveryPhase::RetryAt(recovery.not_before);
    }

    fn cover_local_requests(&mut self) {
        for connection in self.connections.values_mut() {
            if let Some(recovery) = &mut connection.recovery {
                recovery.phase = RecoveryPhase::Covered;
            }
        }
    }

    fn resync(&self, scope: ResyncScope, outcome: &mut SessionOutcome) {
        outcome.scoped_responses.push(V2Message::Resync {
            bridge_session_id: self.session_id.clone(),
            scope,
        });
    }

    fn update(
        &self,
        changes: Vec<(u64, V2Change)>,
        focus: Option<Option<u64>>,
        syncing: Option<bool>,
        outcome: &mut SessionOutcome,
    ) {
        outcome.events.push(BridgeEvent::V2Update {
            bridge_session_id: self.session_id.clone(),
            update: V2Update {
                changes,
                focus,
                syncing,
            },
        });
    }

    fn sequence(&mut self, session: &str, seq: u64) -> SessionResult {
        if session != self.session_id || self.last_seq.checked_add(1) != Some(seq) {
            tracing::debug!("TS3 Bridge v2 会话或全局线序不一致，关闭连接");
            return Err(());
        }
        self.last_seq = seq;
        Ok(())
    }

    fn handle(
        &mut self,
        frame: ReceivedFrame,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        match frame {
            ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Control(Message::Ping(ping)))) => {
                outcome
                    .responses
                    .push(Message::Pong(Pong { ts_ms: ping.ts_ms }));
                Ok(())
            }
            ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Control(Message::Pong(_)))) => Ok(()),
            ReceivedFrame::Frame(BridgeFrame::V2(V2Message::SyncBegin {
                header,
                connection_ids,
            })) => self.begin_batch(header, connection_ids, now),
            ReceivedFrame::Frame(BridgeFrame::V2(V2Message::SyncEnd(header))) => {
                self.end_batch(header, now, outcome)
            }
            ReceivedFrame::Frame(BridgeFrame::V2(V2Message::Connection(frame))) => {
                self.connection(frame.header, Ok(frame.data), now, outcome)
            }
            ReceivedFrame::InvalidConnectionData {
                header,
                kind,
                chunk_position,
                ..
            } => self.connection(
                header,
                Err(InvalidBody {
                    kind,
                    chunk_position,
                }),
                now,
                outcome,
            ),
            _ => Err(()),
        }
    }

    fn begin_batch(&mut self, header: BatchHeader, ids: Vec<u64>, now: Instant) -> SessionResult {
        self.sequence(&header.bridge_session_id, header.seq)?;
        if self.fragments.is_some()
            || self.batch.is_some()
            || header.batch_id <= self.last_batch
            || (self.initial && header.batch_id != 1)
            || ids.len() > MAX_CONNECTIONS
            || ids.iter().any(|id| self.removed.contains(id))
        {
            return Err(());
        }
        self.last_batch = header.batch_id;
        self.cover_local_requests();
        self.batch = Some(Batch {
            id: header.batch_id,
            deadline: now + BATCH_TIMEOUT,
            entries: ids.into_iter().map(|id| (id, None)).collect(),
            focus: self.focus,
        });
        Ok(())
    }

    fn end_batch(
        &mut self,
        header: BatchHeader,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        self.sequence(&header.bridge_session_id, header.seq)?;
        let batch = self.batch.take().ok_or(())?;
        if self.fragments.is_some()
            || batch.id != header.batch_id
            || batch.entries.values().any(Option::is_none)
        {
            return Err(());
        }
        if self.full_deadline.is_some()
            && self.upgraded.iter().any(|(id, floor)| {
                batch.entries.get(id).is_some_and(|entry| {
                    entry.as_ref().is_none_or(|entry| {
                        entry.failed
                            || (!matches!(entry.result, V2Change::Removed)
                                && entry.baseline <= *floor)
                    })
                })
            })
        {
            return Err(());
        }

        let absent: Vec<_> = self
            .connections
            .keys()
            .filter(|id| !batch.entries.contains_key(id))
            .copied()
            .collect();
        let known_absences = absent
            .iter()
            .filter(|id| self.connections[id].authoritative)
            .count();
        if known_absences + self.removed.len() > MAX_REMOVED {
            return Err(());
        }
        let mut changes = Vec::with_capacity(absent.len() + batch.entries.len());
        for id in absent {
            if self
                .connections
                .remove(&id)
                .is_some_and(|old| old.authoritative)
            {
                self.removed.insert(id);
                changes.push((id, V2Change::Removed));
            }
        }
        for (id, entry) in batch.entries {
            let entry = entry.ok_or(())?;
            if matches!(entry.result, V2Change::Removed) {
                continue; // Explicit removals already isolated this key.
            }
            if entry.failed {
                let connection = self.connections.entry(id).or_default();
                connection.authoritative = true;
                let recovery = connection.recovery.get_or_insert(Recovery {
                    failures: 0,
                    reason: ScopedReason::InvalidSnapshot,
                    phase: RecoveryPhase::Covered,
                    not_before: now,
                });
                if matches!(recovery.phase, RecoveryPhase::Covered) {
                    recovery.phase = RecoveryPhase::RetryAt(now.max(recovery.not_before));
                }
            } else {
                self.install(id, entry.baseline, &entry.result);
            }
            changes.push((id, entry.result));
        }
        self.focus = batch.focus.filter(|id| {
            self.connections
                .get(id)
                .is_some_and(|connection| connection.ready)
        });
        self.initial = false;
        if self.full_deadline.take().is_some() {
            self.upgraded.clear();
        }
        self.update(changes, Some(self.focus), None, outcome);
        Ok(())
    }

    fn connection(
        &mut self,
        header: ConnectionHeader,
        data: Result<ConnectionData, InvalidBody>,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        self.sequence(&header.bridge_session_id, header.seq)?;
        let id = header.connection_id;
        let baseline = (header.voice_session_id, header.revision);
        if self.initial && self.batch.is_none() || self.removed.len() == MAX_REMOVED {
            return Err(());
        }
        if let Some(batch) = &self.batch {
            if header.batch_id != Some(batch.id) || !batch.entries.contains_key(&id) {
                return Err(());
            }
        } else if header.batch_id.is_some() {
            return Err(());
        }

        // An open stream admits only continuations of the same key. With
        // trusted indices a bad body can be drained without buffering it.
        let position = match &data {
            Ok(ConnectionData::SnapshotChunk {
                chunk_index,
                total_chunks,
                ..
            }) => Some((*chunk_index, *total_chunks)),
            Err(InvalidBody {
                kind: ConnectionKind::SnapshotChunk,
                chunk_position,
            }) => *chunk_position,
            _ => None,
        };
        if let Some(fragments) = &self.fragments {
            let open = &fragments.header;
            if same_fragment(open, &header) && position.is_some() {
                return self.chunk(header, position.ok_or(())?, chunk_body(data), now, outcome);
            }
            match &data {
                Ok(ConnectionData::Snapshot(_))
                | Err(InvalidBody {
                    kind: ConnectionKind::Snapshot,
                    ..
                }) if self.batch.is_none()
                    && open.connection_id == id
                    && baseline >= (open.voice_session_id, open.revision) =>
                {
                    self.fragments = None;
                }
                Ok(ConnectionData::SnapshotChunk { .. })
                | Err(InvalidBody {
                    kind: ConnectionKind::SnapshotChunk,
                    ..
                }) if open.connection_id == id => {
                    let open = open.clone();
                    self.fragments = None;
                    // The term cannot count as complete when the header or
                    // index/count is inconsistent. Keep the error local.
                    return self.fail_baseline(
                        &open,
                        ScopedReason::InvalidSnapshot,
                        false,
                        now,
                        outcome,
                    );
                }
                _ => return Err(()),
            }
        }
        if self.removed.contains(&id) {
            return if self.batch.is_some() {
                Err(())
            } else {
                Ok(())
            };
        }
        let old = self.connections.get(&id);
        let floor = old.map_or((0, 0), |state| state.baseline);
        let failed = old.and_then(|state| state.failed_baseline);
        let terminal = self
            .batch
            .as_ref()
            .and_then(|batch| batch.entries[&id].as_ref());
        let removal = matches!(data, Ok(ConnectionData::Removed));
        let hint = matches!(
            data,
            Ok(ConnectionData::Mic(_) | ConnectionData::Focus(_))
                | Err(InvalidBody {
                    kind: ConnectionKind::Mic | ConnectionKind::Focus,
                    ..
                })
        );
        if let Some(terminal) = terminal {
            if baseline < terminal.baseline {
                return Ok(());
            }
            if !removal && hint && terminal.baseline == baseline {
                if terminal.failed {
                    return Ok(());
                }
                return self.hint(id, data.map_err(|_| ())?, outcome);
            } else if !removal {
                return Err(());
            }
        }
        if removal {
            if baseline < floor || failed.is_some_and(|failed| baseline < failed) {
                return Ok(());
            }
            return self.remove(id, baseline, outcome);
        }

        let installs = matches!(
            data,
            Ok(ConnectionData::Snapshot(_)
                | ConnectionData::SnapshotChunk { .. }
                | ConnectionData::Invalidated(_))
                | Err(InvalidBody {
                    kind: ConnectionKind::Snapshot
                        | ConnectionKind::SnapshotChunk
                        | ConnectionKind::Invalidated,
                    ..
                })
        );
        if baseline < floor
            || (installs && baseline == floor)
            || failed.is_some_and(|failed| baseline <= failed)
        {
            // Drain obsolete fragments without retaining their payload.
            if let Some((0, total)) = position.filter(|&(_, total)| total > 1) {
                self.fragments = Some(Fragments {
                    header,
                    total,
                    next: 1,
                    deadline: None,
                    failed: false,
                    assembly: ChunkAssembler::default(),
                });
            }
            return Ok(());
        }
        match data {
            Ok(ConnectionData::Snapshot(payload)) => self.snapshot(&header, payload, now, outcome),
            Ok(ConnectionData::SnapshotChunk { .. })
            | Err(InvalidBody {
                kind: ConnectionKind::SnapshotChunk,
                ..
            }) => {
                if let Some(position) = position {
                    self.chunk(header, position, chunk_body(data), now, outcome)
                } else {
                    self.fail_baseline(&header, ScopedReason::InvalidSnapshot, false, now, outcome)
                }
            }
            Ok(ConnectionData::Invalidated(reason)) => self.deliver(
                &header,
                V2Change::Unavailable(reason == InvalidationReason::Syncing),
                outcome,
            ),
            Ok(ConnectionData::Delta(payload))
                if baseline == floor && old.is_some_and(|state| state.ready) =>
            {
                outcome.events.push(BridgeEvent::V2Delta {
                    bridge_session_id: self.session_id.clone(),
                    connection_id: id,
                    payload,
                });
                Ok(())
            }
            Ok(data @ (ConnectionData::Mic(_) | ConnectionData::Focus(_)))
                if baseline == floor && old.is_some_and(|state| state.ready) =>
            {
                self.hint(id, data, outcome)
            }
            Err(InvalidBody {
                kind: ConnectionKind::Snapshot,
                ..
            }) => self.fail_baseline(&header, ScopedReason::InvalidSnapshot, true, now, outcome),
            Err(InvalidBody {
                kind: ConnectionKind::Invalidated,
                ..
            }) => self.fail_baseline(&header, ScopedReason::InvalidSnapshot, false, now, outcome),
            _ if self.batch.is_some() => Err(()),
            _ if baseline == floor && old.is_some_and(|state| !state.ready) => Ok(()),
            result => self.isolate(
                id,
                ScopedReason::BaseMismatch,
                result.is_err(),
                now,
                outcome,
            ),
        }
    }

    fn chunk(
        &mut self,
        header: ConnectionHeader,
        (index, total): (u32, u32),
        body: Option<String>,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        if self.fragments.is_none() {
            if index != 0 {
                return self.fail_baseline(
                    &header,
                    ScopedReason::InvalidSnapshot,
                    false,
                    now,
                    outcome,
                );
            }
            if let Some(recovery) = self
                .connections
                .get_mut(&header.connection_id)
                .and_then(|connection| connection.recovery.as_mut())
            {
                if matches!(recovery.phase, RecoveryPhase::ResponseBy(_)) {
                    recovery.phase = RecoveryPhase::Fragments;
                }
            }
            self.fragments = Some(Fragments {
                header: header.clone(),
                total,
                next: 0,
                deadline: Some(now + FRAGMENT_TIMEOUT),
                failed: false,
                assembly: ChunkAssembler::default(),
            });
        }
        let fragments = self.fragments.as_mut().ok_or(())?;
        if fragments.next != index || fragments.total != total {
            // Framing is no longer reliable. Outside a batch the key is
            // recoverable; within one it cannot be counted as delivered.
            self.fragments = None;
            return self.fail_baseline(&header, ScopedReason::InvalidSnapshot, false, now, outcome);
        }
        fragments.next += 1;
        let complete = fragments.next == total;
        if fragments.deadline.is_none() {
            if complete {
                let failed = fragments.failed;
                self.fragments = None;
                if failed && self.batch.is_some() {
                    self.stage_failure(&header)?;
                }
            }
            return Ok(());
        }
        let result = body
            .ok_or(super::protocol::ProtocolError::InvalidSnapshot)
            .and_then(|data| {
                fragments.assembly.push(&ConnectionFrame {
                    header: header.clone(),
                    data: ConnectionData::SnapshotChunk {
                        chunk_index: index,
                        total_chunks: total,
                        data,
                    },
                })
            });
        if complete {
            self.fragments = None;
        }
        match result {
            Ok(Some(payload)) => self.snapshot(&header, payload, now, outcome),
            Ok(None) => Ok(()),
            Err(_) => {
                if let Some(fragments) = &mut self.fragments {
                    fragments.deadline = None;
                    fragments.failed = true;
                    let _ = fragments.assembly.finish();
                }
                self.fail_baseline(
                    &header,
                    ScopedReason::InvalidSnapshot,
                    complete,
                    now,
                    outcome,
                )
            }
        }
    }

    fn snapshot(
        &mut self,
        header: &ConnectionHeader,
        payload: SnapshotPayload,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        let mut members = BTreeSet::new();
        if payload.channel_id == 0
            || payload.self_client_id == 0
            || !payload
                .members
                .iter()
                .all(|member| member.client_id != 0 && members.insert(member.client_id))
            || !members.contains(&payload.self_client_id)
        {
            return self.fail_baseline(header, ScopedReason::InvalidSnapshot, true, now, outcome);
        }
        self.deliver(
            header,
            V2Change::Ready(header.voice_session_id, payload, MicEvidence::None),
            outcome,
        )
    }

    fn deliver(
        &mut self,
        header: &ConnectionHeader,
        result: V2Change,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        let id = header.connection_id;
        let baseline = (header.voice_session_id, header.revision);
        if let Some(batch) = &mut self.batch {
            let unavailable = matches!(result, V2Change::Unavailable(_));
            if !unavailable {
                batch.entries.insert(
                    id,
                    Some(Delivery {
                        baseline,
                        result,
                        failed: false,
                    }),
                );
                return Ok(());
            }
            batch.entries.insert(
                id,
                Some(Delivery {
                    baseline,
                    result: result.clone(),
                    failed: false,
                }),
            );
            // A new Handler remains staged until this list is authoritative.
            if !self.connections.contains_key(&id) {
                return Ok(());
            }
            if batch.focus == Some(id) {
                batch.focus = None;
            }
        } else {
            self.reserve_connection(id)?;
        }
        self.install(id, baseline, &result);
        let focus = if !self.connections[&id].ready && self.focus == Some(id) {
            self.focus = None;
            Some(None)
        } else {
            None
        };
        self.update(vec![(id, result)], focus, None, outcome);
        Ok(())
    }

    fn install(&mut self, id: u64, baseline: Baseline, result: &V2Change) {
        self.connections.insert(
            id,
            Connection {
                baseline,
                authoritative: true,
                ready: matches!(result, V2Change::Ready(..)),
                ..Connection::default()
            },
        );
    }

    fn remove(
        &mut self,
        id: u64,
        baseline: Baseline,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        self.removed.insert(id);
        self.connections.remove(&id);
        if let Some(batch) = &mut self.batch {
            batch.entries.insert(
                id,
                Some(Delivery {
                    baseline,
                    result: V2Change::Removed,
                    failed: false,
                }),
            );
            if batch.focus == Some(id) {
                batch.focus = None;
            }
        }
        let focus = if self.focus == Some(id) {
            self.focus = None;
            Some(None)
        } else {
            None
        };
        self.update(vec![(id, V2Change::Removed)], focus, None, outcome);
        Ok(())
    }

    fn hint(
        &mut self,
        id: u64,
        data: ConnectionData,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        if let Some(batch) = &mut self.batch {
            let entry = batch
                .entries
                .get_mut(&id)
                .and_then(Option::as_mut)
                .ok_or(())?;
            let V2Change::Ready(_, _, ref mut mic) = entry.result else {
                return Err(());
            };
            match data {
                ConnectionData::Mic(evidence) => *mic = evidence,
                ConnectionData::Focus(current) => apply_focus(&mut batch.focus, id, current),
                _ => return Err(()),
            }
        } else {
            match data {
                ConnectionData::Mic(evidence) => {
                    self.update(vec![(id, V2Change::Mic(evidence))], None, None, outcome)
                }
                ConnectionData::Focus(current) => {
                    apply_focus(&mut self.focus, id, current);
                    self.update(Vec::new(), Some(self.focus), None, outcome);
                }
                _ => return Err(()),
            }
        }
        Ok(())
    }

    fn stage_failure(&mut self, header: &ConnectionHeader) -> SessionResult {
        let id = header.connection_id;
        let batch = self.batch.as_mut().ok_or(())?;
        if batch.focus == Some(id) {
            batch.focus = None;
        }
        batch.entries.insert(
            id,
            Some(Delivery {
                baseline: (header.voice_session_id, header.revision),
                result: V2Change::Unavailable(true),
                failed: true,
            }),
        );
        Ok(())
    }

    fn fail_baseline(
        &mut self,
        header: &ConnectionHeader,
        reason: ScopedReason,
        complete: bool,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        let id = header.connection_id;
        let baseline = (header.voice_session_id, header.revision);
        if self.batch.is_some() && complete {
            self.stage_failure(header)?;
        }
        if self
            .connections
            .get(&id)
            .and_then(|entry| entry.failed_baseline)
            .is_some_and(|old| baseline <= old)
        {
            return Ok(());
        }
        self.isolate(id, reason, true, now, outcome)?;
        let connection = self.connections.get_mut(&id).ok_or(())?;
        connection.failed_baseline = Some(baseline);
        connection.authoritative |= complete && self.batch.is_none();
        Ok(())
    }

    fn reserve_connection(&self, id: u64) -> SessionResult {
        if self.connections.len() == MAX_CONNECTIONS && !self.connections.contains_key(&id) {
            Err(())
        } else {
            Ok(())
        }
    }

    fn isolate(
        &mut self,
        id: u64,
        reason: ScopedReason,
        failed_response: bool,
        now: Instant,
        outcome: &mut SessionOutcome,
    ) -> SessionResult {
        if self.batch.is_none() {
            self.reserve_connection(id)?;
        }
        let covered = self.batch.is_some() || self.full_deadline.is_some();
        let connection = self.connections.entry(id).or_default();
        let was_ready = std::mem::replace(&mut connection.ready, false);
        if let Some(recovery) = &mut connection.recovery {
            if failed_response
                && matches!(
                    recovery.phase,
                    RecoveryPhase::ResponseBy(_) | RecoveryPhase::Fragments
                )
            {
                recovery.reason = reason;
                Self::fail_attempt(recovery, now);
            }
        } else {
            connection.recovery = Some(Recovery {
                failures: 0,
                reason,
                not_before: now,
                phase: if covered {
                    RecoveryPhase::Covered
                } else {
                    RecoveryPhase::RetryAt(now)
                },
            });
        }
        if was_ready {
            let focus = if self.focus == Some(id) {
                self.focus = None;
                Some(None)
            } else {
                None
            };
            self.update(
                vec![(id, V2Change::Unavailable(true))],
                focus,
                None,
                outcome,
            );
        }
        Ok(())
    }
}

fn chunk_body(data: Result<ConnectionData, InvalidBody>) -> Option<String> {
    match data {
        Ok(ConnectionData::SnapshotChunk { data, .. }) => Some(data),
        _ => None,
    }
}

fn same_fragment(left: &ConnectionHeader, right: &ConnectionHeader) -> bool {
    left.connection_id == right.connection_id
        && left.voice_session_id == right.voice_session_id
        && left.revision == right.revision
        && left.batch_id == right.batch_id
}

fn apply_focus(focus: &mut Option<u64>, id: u64, current: bool) {
    if current {
        *focus = Some(id);
    } else if *focus == Some(id) {
        *focus = None;
    }
}
