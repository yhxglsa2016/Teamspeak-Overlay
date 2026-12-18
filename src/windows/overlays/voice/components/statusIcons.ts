/**
 * 语音悬浮窗右侧状态图标判定（docs/UI_SPEC.md §3.3）
 * 纯函数：不读取系统时钟、不产生副作用。
 */

export type StatusIconKind =
  | "recording"
  | "away"
  | "output_muted"
  | "input_muted";

export interface StatusIconBadge {
  kind: StatusIconKind;
  /** 硬件输入设备禁用复用闭麦图标时标记，用于低饱和度区分 */
  hardwareDisabled: boolean;
}

export interface StatusIconFlags {
  isRecording: boolean;
  away: boolean;
  outputMuted: boolean;
  inputMuted: boolean;
  inputHardwareDisabled: boolean;
  /** 优先发言者仅影响席位排序，绝不占用右侧图标槽位 */
  prioritySpeaker?: boolean;
}

/** 右侧图标区最多显示 2 个图标（12px × 2 + 3px 间距 = 27px） */
export const MAX_STATUS_ICONS = 2;

/**
 * 解析成员右侧状态图标（按优先级排序，最多返回 2 个）：
 * 1. isRecording -> 录音
 * 2. away -> 暂离（并互斥合并闭耳、闭麦与硬件无麦）
 * 3. outputMuted -> 闭耳
 * 4. inputMuted || inputHardwareDisabled -> 闭麦（硬件禁用为低饱和样式）
 */
export function resolveStatusIcons(flags: StatusIconFlags): StatusIconBadge[] {
  const icons: StatusIconBadge[] = [];

  if (flags.isRecording) {
    icons.push({ kind: "recording", hardwareDisabled: false });
  }

  if (flags.away) {
    // away 自动合并替代 inputMuted、outputMuted 与 inputHardwareDisabled
    icons.push({ kind: "away", hardwareDisabled: false });
  } else {
    if (flags.outputMuted) {
      icons.push({ kind: "output_muted", hardwareDisabled: false });
    }
    if (flags.inputMuted) {
      icons.push({ kind: "input_muted", hardwareDisabled: false });
    } else if (flags.inputHardwareDisabled) {
      icons.push({ kind: "input_muted", hardwareDisabled: true });
    }
  }

  return icons.slice(0, MAX_STATUS_ICONS);
}
