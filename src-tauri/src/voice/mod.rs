mod collection;
pub mod events;

pub use collection::*;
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

#[derive(Clone, Debug)]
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

impl MemberChange {
    fn member_id(&self) -> &str {
        match self {
            Self::Upsert { member, .. } => &member.id,
            Self::Remove { member_id, .. } | Self::Update { member_id, .. } => member_id,
        }
    }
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
    #[error("展示集合包含无效连接或布局")]
    InvalidProjection,
    #[error("局部恢复版本已失效，请重新获取展示集合")]
    StaleRecovery,
}

#[derive(Default)]
struct State {
    snapshot: VoiceSnapshot,
    source_status: SourceStatus,
    sequence: u64,
    connections: collection::Connections,
}

type Publish = dyn for<'a> Fn(VoiceEvent<'a>) + Send + Sync;

/// The publisher runs under the state lock to preserve commit order.
/// It must be non-blocking and must not call back into this store.
pub struct VoiceStateStore {
    state: Mutex<State>,
    publish: Box<Publish>,
    publish_collection: Box<collection::PublishCollection>,
    collection_deadline: tokio::sync::watch::Sender<Option<u64>>,
}

impl Default for VoiceStateStore {
    fn default() -> Self {
        Self::new(|_| {})
    }
}

impl VoiceStateStore {
    pub fn new(publish: impl for<'a> Fn(VoiceEvent<'a>) + Send + Sync + 'static) -> Self {
        Self::with_collection_publisher(publish, |_| {})
    }

    /// Both publishers run under the same lock, in commit order. They may use
    /// the payload directly but must never read or write this store.
    pub fn with_collection_publisher(
        publish: impl for<'a> Fn(VoiceEvent<'a>) + Send + Sync + 'static,
        publish_collection: impl for<'a> Fn(CollectionVoiceEvent<'a>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::default(),
            publish: Box::new(publish),
            publish_collection: Box::new(publish_collection),
            collection_deadline: tokio::sync::watch::channel(None).0,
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
        self.commit_source_status(&mut state, status);
        Ok(state.source_status.clone())
    }

    pub fn set_source_mode(&self, mode: DataSourceMode) -> Result<SourceStatus, StoreError> {
        let mut state = self.lock()?;
        let mut status = state.source_status.clone();
        status.mode = mode;
        self.commit_source_status(&mut state, status);
        Ok(state.source_status.clone())
    }

    fn commit_source_status(&self, state: &mut State, mut status: SourceStatus) {
        state.connections.project_source_status(&mut status);
        if state.source_status != status {
            state.source_status = status;
            (self.publish)(VoiceEvent::SourceStatus(&state.source_status));
        }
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
        validate_members(&snapshot.members)?;
        snapshot.revision = next_counter(state.snapshot.revision)?;
        self.commit_snapshot(&mut state, snapshot);
        Ok(Some(state.snapshot.clone()))
    }

    fn commit_snapshot(&self, state: &mut State, snapshot: VoiceSnapshot) {
        state.snapshot = snapshot;
        state.sequence = 0;
        let has_valid_data = state.has_valid_data();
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
            || change.member_id().trim().is_empty()
        {
            return Ok(None);
        }

        let sequence = next_counter(state.sequence)?;
        let Some(applied) = apply_member_change(&mut state.snapshot.members, change) else {
            return Ok(None);
        };
        let delta = VoiceDeltaEvent {
            session_id,
            revision: state.snapshot.revision,
            sequence,
            kind: applied.kind,
            member_id: applied.member_id,
            patch: applied.patch,
            member: applied.member,
            timestamp_ms,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            source: None,
            server_label: None,
        };
        state.sequence = sequence;
        state.snapshot.updated_at_ms = timestamp_ms;
        let has_valid_data = state.has_valid_data();
        (self.publish)(VoiceEvent::Delta {
            delta: &delta,
            has_valid_data,
        });
        if let (SyncState::Ready, Some((kind, nickname, reason))) =
            (state.snapshot.sync_state, applied.activity)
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

impl State {
    fn has_valid_data(&self) -> bool {
        self.connections.has_valid_data().unwrap_or_else(|| {
            self.snapshot.sync_state == SyncState::Ready && !self.snapshot.members.is_empty()
        })
    }
}

fn validate_members(members: &[ChannelMember]) -> Result<(), StoreError> {
    let mut ids = std::collections::HashSet::new();
    if members
        .iter()
        .any(|member| member.id.trim().is_empty() || !ids.insert(&member.id))
    {
        return Err(StoreError::InvalidMembers);
    }
    Ok(())
}

struct AppliedMemberChange {
    kind: VoiceDeltaKind,
    member_id: String,
    patch: Option<VoiceMemberPatch>,
    member: Option<ChannelMember>,
    activity: Option<(ActivityKind, String, String)>,
}

fn apply_member_change(
    members: &mut Vec<ChannelMember>,
    change: MemberChange,
) -> Option<AppliedMemberChange> {
    let member_id = change.member_id();
    if member_id.trim().is_empty() {
        return None;
    }
    let index = members.iter().position(|member| member.id == member_id);
    let mut applied = AppliedMemberChange {
        kind: VoiceDeltaKind::MemberUpdated,
        member_id: member_id.to_owned(),
        patch: None,
        member: None,
        activity: None,
    };
    match (change, index) {
        (MemberChange::Upsert { member, reason }, None) => {
            applied.kind = VoiceDeltaKind::MemberJoined;
            applied.member = Some(member.clone());
            applied.activity = Some((ActivityKind::Join, member.nickname.clone(), reason));
            members.push(member);
        }
        (MemberChange::Remove { reason, .. }, Some(index)) => {
            applied.kind = VoiceDeltaKind::MemberLeft;
            applied.activity = Some((ActivityKind::Leave, members.remove(index).nickname, reason));
        }
        (MemberChange::Upsert { member, .. }, Some(index)) => {
            update_member(&mut members[index], member, &mut applied)?;
        }
        (MemberChange::Update { patch, .. }, Some(index)) => {
            let mut member = members[index].clone();
            patch.apply(&mut member);
            update_member(&mut members[index], member, &mut applied)?;
        }
        _ => return None,
    }
    Some(applied)
}

fn update_member(
    current: &mut ChannelMember,
    next: ChannelMember,
    applied: &mut AppliedMemberChange,
) -> Option<()> {
    if *current == next {
        return None;
    }
    if current.talk_status != next.talk_status {
        applied.kind = VoiceDeltaKind::TalkChanged;
    }
    applied.patch = Some(VoiceMemberPatch::between(current, &next));
    *current = next;
    Some(())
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
