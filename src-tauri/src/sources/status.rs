//! 统一数据源状态与输入模型。
//!
//! 这里定义 TS6、TS3 与 Mock 适配器上报给 Source Arbiter 的状态更新、快照、
//! 增量及进出动态输入类型，以及跨源就绪判断与自身发言识别辅助函数，
//! 供 M2-T4（TS6）与 M3（TS3）直接复用。

use crate::domain::{
    ChannelActivityEvent, DataSourceKind, DataSourceMode, DecimalId, SourceStatus, TalkStatus,
    Ts3Status, Ts6Status, VoiceDeltaEvent, VoiceSnapshot,
};

/// 自动仲裁中“自己最近实际发言”的有效窗口（含边界）。
pub const SELF_TALK_WINDOW_MS: u64 = 30_000;

/// 自动仲裁中当前活动源的最短保持防抖时间（达到该时长后解除保持）。
pub const ACTIVE_SOURCE_HOLD_MS: u64 = 10_000;

/// 设置页可配置的默认优先源（仅真实数据源）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreferredSource {
    #[default]
    Ts6,
    Ts3,
}

impl PreferredSource {
    pub fn as_kind(self) -> DataSourceKind {
        match self {
            Self::Ts6 => DataSourceKind::Ts6,
            Self::Ts3 => DataSourceKind::Ts3,
        }
    }
}

/// 是否为真实 TeamSpeak 数据源（不含 Mock 与 None）。
pub fn is_real_source(source: DataSourceKind) -> bool {
    matches!(source, DataSourceKind::Ts6 | DataSourceKind::Ts3)
}

/// 发言状态是否属于实际发言（普通发言或耳语）。
pub fn is_actual_talk(status: TalkStatus) -> bool {
    matches!(status, TalkStatus::Talking | TalkStatus::Whispering)
}

/// 判断指定数据源当前是否具备参与仲裁的就绪资格。
///
/// `Mock` 没有独立的 `ready` 字段，以 `mock_enabled` 表示其接管资格。
pub fn source_ready(status: &SourceStatus, source: DataSourceKind) -> bool {
    match source {
        DataSourceKind::Ts6 => status.ts6.ready,
        DataSourceKind::Ts3 => status.ts3.ready,
        DataSourceKind::Mock => status.mock_enabled,
        DataSourceKind::None => false,
    }
}

/// 数据源就绪状态的聚合快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceReadiness {
    pub ts6_ready: bool,
    pub ts3_ready: bool,
    pub mock_enabled: bool,
}

impl SourceReadiness {
    pub fn from_status(status: &SourceStatus) -> Self {
        Self {
            ts6_ready: status.ts6.ready,
            ts3_ready: status.ts3.ready,
            mock_enabled: status.mock_enabled,
        }
    }

    pub fn is_ready(self, source: DataSourceKind) -> bool {
        match source {
            DataSourceKind::Ts6 => self.ts6_ready,
            DataSourceKind::Ts3 => self.ts3_ready,
            DataSourceKind::Mock => self.mock_enabled,
            DataSourceKind::None => false,
        }
    }

    pub fn any_real_ready(self) -> bool {
        self.ts6_ready || self.ts3_ready
    }
}

/// 可原子应用到 [`SourceStatus`] 的单字段状态更新。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceStatusUpdate {
    Mode(DataSourceMode),
    Ts6(Ts6Status),
    Ts3(Ts3Status),
    MockEnabled(bool),
}

/// 应用单条状态更新，返回状态是否发生变化。
pub fn apply_status_update(status: &mut SourceStatus, update: SourceStatusUpdate) -> bool {
    match update {
        SourceStatusUpdate::Mode(mode) => replace_if_changed(&mut status.mode, mode),
        SourceStatusUpdate::Ts6(next) => replace_if_changed(&mut status.ts6, next),
        SourceStatusUpdate::Ts3(next) => replace_if_changed(&mut status.ts3, next),
        SourceStatusUpdate::MockEnabled(enabled) => {
            replace_if_changed(&mut status.mock_enabled, enabled)
        }
    }
}

fn replace_if_changed<T: PartialEq>(slot: &mut T, next: T) -> bool {
    if *slot == next {
        false
    } else {
        *slot = next;
        true
    }
}

/// 数据源上报的完整快照输入。
///
/// `snapshot.session_id` 必须等于仲裁器下发的当前会话标识，
/// 否则仲裁器会将其视为过期快照丢弃。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSnapshotInput {
    pub source: DataSourceKind,
    pub snapshot: VoiceSnapshot,
}

impl SourceSnapshotInput {
    pub fn new(source: DataSourceKind, snapshot: VoiceSnapshot) -> Self {
        Self { source, snapshot }
    }

    pub fn session_id(&self) -> DecimalId {
        self.snapshot.session_id
    }
}

/// 数据源上报的增量事件输入。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDeltaInput {
    pub source: DataSourceKind,
    pub delta: VoiceDeltaEvent,
    /// 可选业务原因，用于写入成员进出频道动态条。
    pub reason: Option<String>,
}

impl SourceDeltaInput {
    pub fn new(source: DataSourceKind, delta: VoiceDeltaEvent) -> Self {
        Self {
            source,
            delta,
            reason: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn session_id(&self) -> DecimalId {
        self.delta.session_id
    }
}

/// 数据源上报的进出频道动态事件输入。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceActivityInput {
    pub source: DataSourceKind,
    pub activity: ChannelActivityEvent,
}

impl SourceActivityInput {
    pub fn new(source: DataSourceKind, activity: ChannelActivityEvent) -> Self {
        Self { source, activity }
    }

    pub fn session_id(&self) -> DecimalId {
        self.activity.session_id
    }
}

/// 数据源输入统一枚举。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceInput {
    Snapshot(SourceSnapshotInput),
    Delta(SourceDeltaInput),
    Activity(SourceActivityInput),
}

impl SourceInput {
    pub fn source(&self) -> DataSourceKind {
        match self {
            Self::Snapshot(input) => input.source,
            Self::Delta(input) => input.source,
            Self::Activity(input) => input.source,
        }
    }
}

/// 快照中自己是否正在实际发言（`Talking` 或 `Whispering`）。
pub fn snapshot_self_talking(snapshot: &VoiceSnapshot) -> bool {
    snapshot
        .members
        .iter()
        .any(|member| member.is_self && is_actual_talk(member.talk_status))
}

/// 从增量事件中提取“自己实际发言”的状态。
///
/// 返回 `Some(status)` 表示该增量让自己进入实际发言状态；
/// `current` 用于在增量未显式携带 `is_self` 时判断目标成员是否为当前频道中的自己。
pub fn delta_self_talk_status(
    delta: &VoiceDeltaEvent,
    current: Option<&VoiceSnapshot>,
) -> Option<TalkStatus> {
    if let Some(member) = &delta.member {
        return (member.is_self && is_actual_talk(member.talk_status))
            .then_some(member.talk_status);
    }
    let patch = delta.patch.as_ref()?;
    let status = patch.talk_status?;
    if !is_actual_talk(status) {
        return None;
    }
    let is_self = patch.is_self == Some(true)
        || (patch.is_self != Some(false)
            && current.is_some_and(|snapshot| {
                snapshot
                    .members
                    .iter()
                    .find(|member| member.id == delta.member_id)
                    .is_some_and(|member| member.is_self)
            }));
    is_self.then_some(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        ChannelMember, SyncState, Ts3Status, Ts6AuthState, Ts6Status, VoiceDeltaKind,
        VoiceMemberPatch,
    };

    fn member(id: &str, is_self: bool, talk_status: TalkStatus) -> ChannelMember {
        ChannelMember {
            id: id.into(),
            nickname: id.into(),
            is_self,
            talk_status,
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

    #[test]
    fn preferred_source_and_readiness_helpers_cover_all_kinds() {
        assert_eq!(PreferredSource::default(), PreferredSource::Ts6);
        assert_eq!(PreferredSource::Ts6.as_kind(), DataSourceKind::Ts6);
        assert_eq!(PreferredSource::Ts3.as_kind(), DataSourceKind::Ts3);
        assert!(is_real_source(DataSourceKind::Ts6));
        assert!(is_real_source(DataSourceKind::Ts3));
        assert!(!is_real_source(DataSourceKind::Mock));
        assert!(!is_real_source(DataSourceKind::None));
        assert!(is_actual_talk(TalkStatus::Talking));
        assert!(is_actual_talk(TalkStatus::Whispering));
        assert!(!is_actual_talk(TalkStatus::Silent));

        let status = SourceStatus {
            mode: DataSourceMode::Auto,
            active_source: DataSourceKind::None,
            active_sources: vec![],
            ts6: Ts6Status {
                auth_state: Ts6AuthState::Ready,
                in_server: true,
                ready: true,
                ready_connection_count: 1,
                syncing: false,
                last_error: None,
            },
            ts3: Ts3Status::default(),
            mock_enabled: true,
        };
        assert!(source_ready(&status, DataSourceKind::Ts6));
        assert!(!source_ready(&status, DataSourceKind::Ts3));
        assert!(source_ready(&status, DataSourceKind::Mock));
        assert!(!source_ready(&status, DataSourceKind::None));

        let readiness = SourceReadiness::from_status(&status);
        assert!(readiness.ts6_ready);
        assert!(!readiness.ts3_ready);
        assert!(readiness.mock_enabled);
        assert!(readiness.is_ready(DataSourceKind::Ts6));
        assert!(!readiness.is_ready(DataSourceKind::Ts3));
        assert!(readiness.is_ready(DataSourceKind::Mock));
        assert!(!readiness.is_ready(DataSourceKind::None));
        assert!(readiness.any_real_ready());
        assert!(!SourceReadiness::default().any_real_ready());
    }

    #[test]
    fn apply_status_update_reports_only_real_changes() {
        let mut status = SourceStatus::default();
        assert!(!apply_status_update(
            &mut status,
            SourceStatusUpdate::Mode(DataSourceMode::Auto)
        ));
        assert!(apply_status_update(
            &mut status,
            SourceStatusUpdate::Mode(DataSourceMode::Ts3)
        ));
        assert_eq!(status.mode, DataSourceMode::Ts3);

        let ts6 = Ts6Status {
            auth_state: Ts6AuthState::Ready,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            syncing: false,
            last_error: Some("err".into()),
        };
        assert!(apply_status_update(
            &mut status,
            SourceStatusUpdate::Ts6(ts6.clone())
        ));
        assert!(!apply_status_update(
            &mut status,
            SourceStatusUpdate::Ts6(ts6.clone())
        ));
        assert_eq!(status.ts6, ts6);

        let ts3 = Ts3Status {
            server_listening: true,
            plugin_connected: true,
            plugin_authenticated: true,
            in_server: true,
            ready: true,
            ready_connection_count: 1,
            port: Some(23579),
            syncing: false,
            plugin_version: Some("1.0.0".into()),
            bridge_protocol_version: None,
            last_error: None,
        };
        assert!(apply_status_update(
            &mut status,
            SourceStatusUpdate::Ts3(ts3.clone())
        ));
        assert_eq!(status.ts3, ts3);
        assert!(apply_status_update(
            &mut status,
            SourceStatusUpdate::MockEnabled(true)
        ));
        assert!(!apply_status_update(
            &mut status,
            SourceStatusUpdate::MockEnabled(true)
        ));
        assert!(status.mock_enabled);
    }

    #[test]
    fn input_models_expose_session_and_detect_self_talk() {
        let snapshot = VoiceSnapshot {
            session_id: DecimalId(7),
            source: DataSourceKind::Ts6,
            sync_state: SyncState::Ready,
            members: vec![
                member("ts6:1:42", true, TalkStatus::Whispering),
                member("ts6:1:43", false, TalkStatus::Silent),
            ],
            ..VoiceSnapshot::default()
        };
        assert!(snapshot_self_talking(&snapshot));
        assert!(!snapshot_self_talking(&VoiceSnapshot::default()));

        let snapshot_input = SourceSnapshotInput::new(DataSourceKind::Ts6, snapshot.clone());
        assert_eq!(snapshot_input.session_id(), DecimalId(7));

        let patch_delta = VoiceDeltaEvent {
            session_id: DecimalId(7),
            revision: 0,
            sequence: 0,
            kind: VoiceDeltaKind::TalkChanged,
            member_id: "ts6:1:42".into(),
            patch: Some(VoiceMemberPatch {
                talk_status: Some(TalkStatus::Talking),
                ..VoiceMemberPatch::default()
            }),
            member: None,
            timestamp_ms: 1,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            source: None,
            server_label: None,
        };
        let input = SourceDeltaInput::new(DataSourceKind::Ts6, patch_delta.clone());
        assert_eq!(input.session_id(), DecimalId(7));
        assert_eq!(
            delta_self_talk_status(&patch_delta, Some(&snapshot)),
            Some(TalkStatus::Talking)
        );

        let other_delta = VoiceDeltaEvent {
            member_id: "ts6:1:43".into(),
            ..patch_delta.clone()
        };
        assert_eq!(delta_self_talk_status(&other_delta, Some(&snapshot)), None);

        let silent_delta = VoiceDeltaEvent {
            patch: Some(VoiceMemberPatch {
                talk_status: Some(TalkStatus::Silent),
                ..VoiceMemberPatch::default()
            }),
            ..patch_delta.clone()
        };
        assert_eq!(delta_self_talk_status(&silent_delta, Some(&snapshot)), None);

        let joined_delta = VoiceDeltaEvent {
            kind: VoiceDeltaKind::MemberJoined,
            member_id: "ts6:1:44".into(),
            patch: None,
            member: Some(member("ts6:1:44", true, TalkStatus::Talking)),
            ..patch_delta
        };
        assert_eq!(
            delta_self_talk_status(&joined_delta, None),
            Some(TalkStatus::Talking)
        );

        let activity = ChannelActivityEvent {
            event_id: "e1".into(),
            session_id: DecimalId(7),
            source: DataSourceKind::Ts6,
            kind: crate::domain::ActivityKind::Join,
            member_id: "ts6:1:44".into(),
            nickname: "Joined".into(),
            reason: "joined".into(),
            timestamp_ms: 2,
            view_epoch: None,
            collection_revision: None,
            connection_key: None,
            revision: None,
            sequence: None,
            server_label: None,
        };
        let activity_input = SourceActivityInput::new(DataSourceKind::Ts6, activity.clone());
        assert_eq!(activity_input.session_id(), DecimalId(7));
        assert_eq!(
            SourceInput::Activity(activity_input).source(),
            DataSourceKind::Ts6
        );
        assert_eq!(
            SourceInput::Snapshot(snapshot_input).source(),
            DataSourceKind::Ts6
        );
        assert_eq!(SourceInput::Delta(input).source(), DataSourceKind::Ts6);
    }
}
