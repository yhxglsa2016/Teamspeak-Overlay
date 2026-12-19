pub mod events;
pub(crate) mod perf;

use std::sync::Mutex;

use thiserror::Error;

use crate::domain::{
    ActivityKind, ChannelActivityEvent, ChannelMember, DataSourceKind, DataSourceMode, DecimalId,
    SourceStatus, SyncState, VoiceDeltaEvent, VoiceDeltaKind, VoiceMemberPatch, VoiceSnapshot,
};

#[derive(Clone, Copy, Debug)]
pub enum SessionReset {
    Syncing(DataSourceKind),
    Invalidated,
}

#[derive(Debug)]
pub enum MemberChange {
    Upsert {
        member: ChannelMember,
        reason: String,
    },
    Remove {
        member_id: String,
        reason: String,
    },
    Update {
        member_id: String,
        patch: VoiceMemberPatch,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum VoiceEvent<'a> {
    Snapshot {
        snapshot: &'a VoiceSnapshot,
        has_valid_data: bool,
    },
    Delta {
        delta: &'a VoiceDeltaEvent,
        has_valid_data: bool,
    },
    Activity(&'a ChannelActivityEvent),
    SourceStatus(&'a SourceStatus),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StoreError {
    #[error("语音状态存储不可用")]
    Unavailable,
    #[error("语音状态版本已达到上限")]
    CounterExhausted,
    #[error("语音快照包含空白或重复成员标识")]
    InvalidMembers,
}

#[derive(Default)]
struct State {
    snapshot: VoiceSnapshot,
    source_status: SourceStatus,
    sequence: u64,
}

type Publish = dyn for<'a> Fn(VoiceEvent<'a>) + Send + Sync;

/// The publisher runs under the state lock to preserve commit order.
/// It must be non-blocking and must not call back into this store.
pub struct VoiceStateStore {
    state: Mutex<State>,
    publish: Box<Publish>,
}

impl Default for VoiceStateStore {
    fn default() -> Self {
        Self::new(|_| {})
    }
}

impl VoiceStateStore {
    pub fn new(publish: impl for<'a> Fn(VoiceEvent<'a>) + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::default(),
            publish: Box::new(publish),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, StoreError> {
        self.state.lock().map_err(|_| StoreError::Unavailable)
    }

    pub fn snapshot(&self) -> Result<VoiceSnapshot, StoreError> {
        self.snapshot_with_sequence().map(|(snapshot, _)| snapshot)
    }

    pub fn snapshot_with_sequence(&self) -> Result<(VoiceSnapshot, u64), StoreError> {
        let state = self.lock()?;
        Ok((state.snapshot.clone(), state.sequence))
    }

    pub fn source_status(&self) -> Result<SourceStatus, StoreError> {
        Ok(self.lock()?.source_status.clone())
    }

    pub fn update_source_status(&self, status: SourceStatus) -> Result<SourceStatus, StoreError> {
        let mut state = self.lock()?;
        if state.source_status != status {
            state.source_status = status;
            (self.publish)(VoiceEvent::SourceStatus(&state.source_status));
        }
        Ok(state.source_status.clone())
    }

    pub fn set_source_mode(&self, mode: DataSourceMode) -> Result<SourceStatus, StoreError> {
        let mut state = self.lock()?;
        if state.source_status.mode != mode {
            state.source_status.mode = mode;
            (self.publish)(VoiceEvent::SourceStatus(&state.source_status));
        }
        Ok(state.source_status.clone())
    }

    pub fn reset_session(
        &self,
        reset: SessionReset,
        timestamp_ms: u64,
    ) -> Result<VoiceSnapshot, StoreError> {
        let mut state = self.lock()?;
        let (source, sync_state) = match reset {
            SessionReset::Syncing(source) => (source, SyncState::Syncing),
            SessionReset::Invalidated => (DataSourceKind::None, SyncState::Invalidated),
        };
        let snapshot = VoiceSnapshot {
            session_id: DecimalId(
                state
                    .snapshot
                    .session_id
                    .0
                    .checked_add(1)
                    .ok_or(StoreError::CounterExhausted)?,
            ),
            revision: next_counter(state.snapshot.revision)?,
            source,
            sync_state,
            updated_at_ms: timestamp_ms,
            ..VoiceSnapshot::default()
        };
        self.commit_snapshot(&mut state, snapshot);
        Ok(state.snapshot.clone())
    }

    pub fn replace_snapshot(
        &self,
        mut snapshot: VoiceSnapshot,
    ) -> Result<Option<VoiceSnapshot>, StoreError> {
        let mut state = self.lock()?;
        if snapshot.session_id != state.snapshot.session_id
            || snapshot.source != state.snapshot.source
        {
            return Ok(None);
        }
        let mut member_ids = std::collections::HashSet::new();
        if snapshot
            .members
            .iter()
            .any(|member| member.id.trim().is_empty() || !member_ids.insert(&member.id))
        {
            return Err(StoreError::InvalidMembers);
        }
        snapshot.revision = next_counter(state.snapshot.revision)?;
        self.commit_snapshot(&mut state, snapshot);
        Ok(Some(state.snapshot.clone()))
    }

    fn commit_snapshot(&self, state: &mut State, snapshot: VoiceSnapshot) {
        state.snapshot = snapshot;
        state.sequence = 0;
        let has_valid_data = has_valid_voice_data(&state.snapshot);
        (self.publish)(VoiceEvent::Snapshot {
            snapshot: &state.snapshot,
            has_valid_data,
        });
    }

    pub fn apply_delta(
        &self,
        session_id: DecimalId,
        change: MemberChange,
        timestamp_ms: u64,
    ) -> Result<Option<VoiceDeltaEvent>, StoreError> {
        let mut state = self.lock()?;
        if state.snapshot.session_id != session_id
            || state.snapshot.sync_state == SyncState::Invalidated
        {
            return Ok(None);
        }

        let member_id = match &change {
            MemberChange::Upsert { member, .. } => &member.id,
            MemberChange::Remove { member_id, .. } | MemberChange::Update { member_id, .. } => {
                member_id
            }
        };
        if member_id.trim().is_empty() {
            return Ok(None);
        }

        let sequence = next_counter(state.sequence)?;
        let mut delta = VoiceDeltaEvent {
            session_id,
            revision: state.snapshot.revision,
            sequence,
            kind: VoiceDeltaKind::MemberUpdated,
            member_id: member_id.clone(),
            patch: None,
            member: None,
            timestamp_ms,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            source: None,
            server_label: None,
        };
        let members = &mut state.snapshot.members;
        let index = members.iter().position(|member| member.id == *member_id);
        let activity = match (change, index) {
            (MemberChange::Upsert { member, reason, .. }, None) => {
                delta.kind = VoiceDeltaKind::MemberJoined;
                delta.member = Some(member.clone());
                let nickname = member.nickname.clone();
                members.push(member);
                Some((ActivityKind::Join, nickname, reason))
            }
            (MemberChange::Remove { reason, .. }, Some(index)) => {
                delta.kind = VoiceDeltaKind::MemberLeft;
                Some((ActivityKind::Leave, members.remove(index).nickname, reason))
            }
            (MemberChange::Upsert { member, .. }, Some(index)) => {
                if !update(&mut members[index], member, &mut delta) {
                    return Ok(None);
                }
                None
            }
            (MemberChange::Update { patch, .. }, Some(index)) => {
                let mut member = members[index].clone();
                patch.apply(&mut member);
                if !update(&mut members[index], member, &mut delta) {
                    return Ok(None);
                }
                None
            }
            _ => return Ok(None),
        };

        state.sequence = sequence;
        state.snapshot.updated_at_ms = timestamp_ms;
        let has_valid_data = has_valid_voice_data(&state.snapshot);
        (self.publish)(VoiceEvent::Delta {
            delta: &delta,
            has_valid_data,
        });
        if let (SyncState::Ready, Some((kind, nickname, reason))) =
            (state.snapshot.sync_state, activity)
        {
            (self.publish)(VoiceEvent::Activity(&ChannelActivityEvent {
                event_id: format!("{}:{}:{sequence}", session_id.0, delta.revision),
                session_id,
                source: state.snapshot.source,
                kind,
                member_id: delta.member_id.clone(),
                nickname,
                reason,
                timestamp_ms,
                view_epoch: None,
                collection_revision: None,
                connection_key: None,
                revision: None,
                sequence: None,
                server_label: None,
            }));
        }
        Ok(Some(delta))
    }
}

fn has_valid_voice_data(snapshot: &VoiceSnapshot) -> bool {
    snapshot.sync_state == SyncState::Ready && !snapshot.members.is_empty()
}

fn update(current: &mut ChannelMember, next: ChannelMember, delta: &mut VoiceDeltaEvent) -> bool {
    if *current == next {
        return false;
    }
    if current.talk_status != next.talk_status {
        delta.kind = VoiceDeltaKind::TalkChanged;
    }
    delta.patch = Some(VoiceMemberPatch::between(current, &next));
    *current = next;
    true
}

fn next_counter(value: u64) -> Result<u64, StoreError> {
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
    if value < MAX_SAFE_INTEGER {
        Ok(value + 1)
    } else {
        Err(StoreError::CounterExhausted)
    }
}

#[cfg(test)]
mod tests;
