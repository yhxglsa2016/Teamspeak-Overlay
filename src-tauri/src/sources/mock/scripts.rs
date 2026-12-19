use serde::{Deserialize, Serialize};

use crate::domain::{ChannelMember, TalkStatus};

pub const MOCK_SELF_CLIENT_ID: u64 = 1001;
pub const MOCK_CONNECTION_ID: u64 = 1;
pub const MOCK_CHANNEL_ID: u64 = 101;

const ROSTER: [&str; 22] = [
    "Astra", "Bolt", "Cinder", "Dusk", "Echo", "Flint", "Gale", "Harbor", "Iris", "Juno", "Kite",
    "Lumen", "Maple", "Nova", "Onyx", "Prism", "Quartz", "Raven", "Solaris", "Titan", "Umbra",
    "Vertex",
];

pub const MIN_MAX_VISIBLE_USERS: u8 = 3;
pub const MAX_MAX_VISIBLE_USERS: u8 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MockPreset {
    #[serde(rename = "preset5")]
    Preset5,
    #[serde(rename = "preset12")]
    Preset12,
}

impl MockPreset {
    pub const ALL: [Self; 2] = [Self::Preset5, Self::Preset12];

    pub fn member_count(self) -> usize {
        match self {
            Self::Preset5 => 5,
            Self::Preset12 => 12,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MockScriptId {
    #[serde(rename = "s01")]
    S01RapidInterrupt,
    #[serde(rename = "s02")]
    S02FullTalkingPriority,
    #[serde(rename = "s03")]
    S03ThresholdCrossing,
    #[serde(rename = "showcase")]
    Showcase,
    #[serde(rename = "m01")]
    M01,
    #[serde(rename = "m02")]
    M02,
    #[serde(rename = "m03")]
    M03,
    #[serde(rename = "m04")]
    M04,
    #[serde(rename = "m05")]
    M05,
    #[serde(rename = "m06")]
    M06,
    #[serde(rename = "m07")]
    M07,
    #[serde(rename = "m08")]
    M08,
}

impl MockScriptId {
    pub const ALL: [Self; 4] = [
        Self::S01RapidInterrupt,
        Self::S02FullTalkingPriority,
        Self::S03ThresholdCrossing,
        Self::Showcase,
    ];

    pub const MULTI: [Self; 8] = [
        Self::M01,
        Self::M02,
        Self::M03,
        Self::M04,
        Self::M05,
        Self::M06,
        Self::M07,
        Self::M08,
    ];

    pub fn is_multi(self) -> bool {
        Self::MULTI.contains(&self)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::S01RapidInterrupt => "s01",
            Self::S02FullTalkingPriority => "s02",
            Self::S03ThresholdCrossing => "s03",
            Self::Showcase => "showcase",
            Self::M01 => "m01",
            Self::M02 => "m02",
            Self::M03 => "m03",
            Self::M04 => "m04",
            Self::M05 => "m05",
            Self::M06 => "m06",
            Self::M07 => "m07",
            Self::M08 => "m08",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::S01RapidInterrupt => "S01 · 12 人快速轮流插话",
            Self::S02FullTalkingPriority => "S02 · 满席发言与优先发言者插话",
            Self::S03ThresholdCrossing => "S03 · 人数跨越 N 阈值",
            Self::Showcase => "综合演示剧本",
            Self::M01 => "M01 · TS6 与 TS3 三服同屏",
            Self::M02 => "M02 · 多组满席并发发言",
            Self::M03 => "M03 · 跨服同成员编号",
            Self::M04 => "M04 · 断线占位与恢复",
            Self::M05 => "M05 · 五服各十人高度降级",
            Self::M06 => "M06 · 多服动态条风暴",
            Self::M07 => "M07 · 四服竞争与保持期切换",
            Self::M08 => "M08 · 同名服务器稳定短编号",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::S01RapidInterrupt => "12 人频道中屏幕外成员依次快速开口并停止发言。",
            Self::S02FullTalkingPriority => {
                "12 人频道中 10 人同时发言，优先发言者插话，验证 8 行上限与 +4 人 · 2 说话中。"
            }
            Self::S03ThresholdCrossing => {
                "频道人数在 N 与 N+1 之间反复进出，触发真实进出频道动态事件。"
            }
            Self::M01 => "预览两个 TS6 模拟服务器与一个 TS3 模拟服务器。",
            Self::M02 => "三组同时发言，观察各组席位独立变化。",
            Self::M03 => "两服复用成员编号，依次切换各服的发言状态。",
            Self::M04 => "第二组断线，保留 2 秒重连占位后恢复。",
            Self::M05 => "五组各十人，验证全局人数上限与工作区高度降级。",
            Self::M06 => "三组在 500 毫秒内连续产生进出事件。",
            Self::M07 => "四服竞争三个槽位，新发言连接在 10 秒保持期结束时入选。",
            Self::M08 => "三个同名服务器，首服退出并重新入场，观察短编号稳定性。",
            Self::Showcase => {
                "覆盖 12 人频道、普通发言、耳语、进出频道、闭麦、闭耳、硬件禁用、Away、录音与优先发言者。"
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockScriptInfo {
    pub id: MockScriptId,
    pub name: String,
    pub description: String,
    pub step_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockScriptStep {
    pub delay_ms: u64,
    pub op: MockStepOp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MockStepOp {
    StartTalk { member_id: String },
    StartWhisper { member_id: String },
    StopTalk { member_id: String },
    SetInputMuted { member_id: String, value: bool },
    SetOutputMuted { member_id: String, value: bool },
    SetHardwareDisabled { member_id: String, value: bool },
    SetAway { member_id: String, value: bool },
    SetRecording { member_id: String, value: bool },
    SetPrioritySpeaker { member_id: String, value: bool },
    MemberJoin { member_id: String, nickname: String },
    MemberLeave { member_id: String, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockScriptDefinition {
    pub id: MockScriptId,
    pub initial_preset: Option<MockPreset>,
    pub initial_member_count: usize,
    pub steps: Vec<MockScriptStep>,
}

pub fn member_id_at(index: usize) -> String {
    format!("mock:1:{}", 1001 + index)
}

pub fn roster_nickname(index: usize) -> &'static str {
    ROSTER.get(index).copied().unwrap_or("Unknown")
}

pub fn preset_members(preset: MockPreset) -> Vec<ChannelMember> {
    build_members(preset.member_count())
}

pub(super) fn build_members(count: usize) -> Vec<ChannelMember> {
    (0..count.min(ROSTER.len()))
        .map(|index| ChannelMember {
            id: member_id_at(index),
            nickname: roster_nickname(index).to_string(),
            is_self: index == 0,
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
        })
        .collect()
}

pub fn script_infos() -> Vec<MockScriptInfo> {
    MockScriptId::ALL
        .into_iter()
        .chain(MockScriptId::MULTI)
        .map(|id| MockScriptInfo {
            id,
            name: id.name().to_string(),
            description: id.description().to_string(),
            step_count: super::multi::definition(id).map_or_else(
                || script_definition(id).steps.len(),
                |scene| scene.steps.len(),
            ),
        })
        .collect()
}

pub fn script_initial_members(script_id: MockScriptId) -> Vec<ChannelMember> {
    script_initial_members_for(script_id, 8)
}

/// 按当前最大显示人数生成固定剧本（仅 `S03` 使用 `max_visible_users`，钳位至 3..=20）。
pub fn script_initial_members_for(
    script_id: MockScriptId,
    max_visible_users: u8,
) -> Vec<ChannelMember> {
    let definition = script_definition_for(script_id, max_visible_users);
    build_members(definition.initial_member_count)
}

pub fn script_channel_name(script_id: MockScriptId, member_count: usize) -> String {
    format!("Mock 剧本 {} · {member_count} 人", script_id.as_str())
}

pub fn channel_name_for_count(member_count: usize) -> String {
    format!("Mock 频道 · {member_count} 人")
}

fn step(delay_ms: u64, op: MockStepOp) -> MockScriptStep {
    MockScriptStep { delay_ms, op }
}

pub fn script_definition(script_id: MockScriptId) -> MockScriptDefinition {
    script_definition_for(script_id, 8)
}

pub fn script_definition_for(
    script_id: MockScriptId,
    max_visible_users: u8,
) -> MockScriptDefinition {
    match script_id {
        MockScriptId::S01RapidInterrupt => s01_rapid_interrupt(),
        MockScriptId::S02FullTalkingPriority => s02_full_talking_priority(),
        MockScriptId::S03ThresholdCrossing => s03_threshold_crossing(max_visible_users),
        MockScriptId::Showcase => showcase(),
        _ => MockScriptDefinition {
            id: script_id,
            initial_preset: None,
            initial_member_count: 0,
            steps: Vec::new(),
        },
    }
}

fn s01_rapid_interrupt() -> MockScriptDefinition {
    let mut steps = Vec::new();
    for (position, index) in (8..=11).enumerate() {
        let start_delay = if position == 0 { 300 } else { 200 };
        steps.push(step(
            start_delay,
            MockStepOp::StartTalk {
                member_id: member_id_at(index),
            },
        ));
        steps.push(step(
            200,
            MockStepOp::StopTalk {
                member_id: member_id_at(index),
            },
        ));
    }
    MockScriptDefinition {
        id: MockScriptId::S01RapidInterrupt,
        initial_preset: Some(MockPreset::Preset12),
        initial_member_count: 12,
        steps,
    }
}

fn s02_full_talking_priority() -> MockScriptDefinition {
    let mut steps = Vec::new();
    for index in 2..=9 {
        steps.push(step(
            if index == 2 { 300 } else { 0 },
            MockStepOp::StartTalk {
                member_id: member_id_at(index),
            },
        ));
    }
    steps.push(step(
        150,
        MockStepOp::StartTalk {
            member_id: member_id_at(10),
        },
    ));
    steps.push(step(
        100,
        MockStepOp::SetPrioritySpeaker {
            member_id: member_id_at(11),
            value: true,
        },
    ));
    steps.push(step(
        50,
        MockStepOp::StartTalk {
            member_id: member_id_at(11),
        },
    ));
    MockScriptDefinition {
        id: MockScriptId::S02FullTalkingPriority,
        initial_preset: Some(MockPreset::Preset12),
        initial_member_count: 12,
        steps,
    }
}

fn s03_threshold_crossing(max_visible_users: u8) -> MockScriptDefinition {
    let initial_member_count =
        usize::from(max_visible_users.clamp(MIN_MAX_VISIBLE_USERS, MAX_MAX_VISIBLE_USERS));
    let first_guest_index = initial_member_count;
    let second_guest_index = initial_member_count + 1;
    let first_guest_id = member_id_at(first_guest_index);
    let second_guest_id = member_id_at(second_guest_index);
    let steps = vec![
        step(
            400,
            MockStepOp::MemberJoin {
                member_id: first_guest_id.clone(),
                nickname: roster_nickname(first_guest_index).to_string(),
            },
        ),
        step(
            400,
            MockStepOp::MemberLeave {
                member_id: first_guest_id.clone(),
                reason: "mock_leave".to_string(),
            },
        ),
        step(
            400,
            MockStepOp::MemberJoin {
                member_id: first_guest_id.clone(),
                nickname: roster_nickname(first_guest_index).to_string(),
            },
        ),
        step(
            400,
            MockStepOp::MemberLeave {
                member_id: first_guest_id,
                reason: "mock_leave".to_string(),
            },
        ),
        step(
            400,
            MockStepOp::MemberJoin {
                member_id: second_guest_id.clone(),
                nickname: roster_nickname(second_guest_index).to_string(),
            },
        ),
        step(
            400,
            MockStepOp::MemberLeave {
                member_id: second_guest_id,
                reason: "mock_leave".to_string(),
            },
        ),
    ];
    MockScriptDefinition {
        id: MockScriptId::S03ThresholdCrossing,
        initial_preset: None,
        initial_member_count,
        steps,
    }
}

fn showcase() -> MockScriptDefinition {
    let steps = vec![
        step(
            300,
            MockStepOp::StartTalk {
                member_id: member_id_at(1),
            },
        ),
        step(
            250,
            MockStepOp::StartWhisper {
                member_id: member_id_at(2),
            },
        ),
        step(
            250,
            MockStepOp::SetInputMuted {
                member_id: member_id_at(3),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::SetOutputMuted {
                member_id: member_id_at(4),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::SetHardwareDisabled {
                member_id: member_id_at(5),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::SetAway {
                member_id: member_id_at(6),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::SetRecording {
                member_id: member_id_at(7),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::SetPrioritySpeaker {
                member_id: member_id_at(11),
                value: true,
            },
        ),
        step(
            250,
            MockStepOp::StartTalk {
                member_id: member_id_at(11),
            },
        ),
        step(
            250,
            MockStepOp::MemberJoin {
                member_id: "mock:1:2001".to_string(),
                nickname: "Mimosa".to_string(),
            },
        ),
        step(
            250,
            MockStepOp::MemberLeave {
                member_id: member_id_at(8),
                reason: "mock_leave".to_string(),
            },
        ),
        step(
            250,
            MockStepOp::StopTalk {
                member_id: member_id_at(1),
            },
        ),
    ];
    MockScriptDefinition {
        id: MockScriptId::Showcase,
        initial_preset: Some(MockPreset::Preset12),
        initial_member_count: 12,
        steps,
    }
}
