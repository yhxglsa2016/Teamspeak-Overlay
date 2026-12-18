import type { CSSProperties } from "react";
import {
  AwayIcon,
  DeafenedIcon,
  MicMutedIcon,
  RecordingIcon,
} from "../../../../components/icons";
import type { OverlayAlign } from "../../../../types/config";
import type { ChannelMember, TalkStatus } from "../../../../types/voice";
import {
  MAX_STATUS_ICONS,
  resolveStatusIcons,
  type StatusIconBadge,
} from "./statusIcons";
import {
  computeAvatarGradient,
  extractAvatarGlyph,
  sanitizeDisplayText,
} from "./textSanitizer";
import {
  STATUS_ICON_AREA_MAX_WIDTH,
  STATUS_ICON_GAP,
  STATUS_ICON_SIZE,
  resolveCapsuleStyles,
} from "./voiceCapsuleStyles";

export interface VoiceCapsuleProps {
  member: ChannelMember;
  /** 可覆盖视觉发言态（例如席位算法叠加 250ms 结束高亮缓冲） */
  talkStatus?: TalkStatus;
  align?: OverlayAlign;
  accentColor?: string;
  bgOpacity?: number;
}

const STATUS_ICON_COMPONENTS = {
  recording: RecordingIcon,
  away: AwayIcon,
  output_muted: DeafenedIcon,
  input_muted: MicMutedIcon,
} as const;

function statusIconStyle(icon: StatusIconBadge): CSSProperties {
  const base: CSSProperties = {
    display: "block",
    flexShrink: 0,
    width: STATUS_ICON_SIZE,
    height: STATUS_ICON_SIZE,
  };
  switch (icon.kind) {
    case "recording":
      return { ...base, color: "var(--danger-strong, #EF4444)" };
    case "away":
      return { ...base, color: "var(--away, #FBBF24)" };
    case "output_muted":
      return { ...base, color: "var(--danger, #F87171)", opacity: 0.9 };
    case "input_muted":
      return {
        ...base,
        color: "var(--danger, #F87171)",
        opacity: icon.hardwareDisabled ? 0.72 : 0.9,
        filter: icon.hardwareDisabled ? "saturate(0.5)" : undefined,
      };
  }
}

/**
 * FPS 语音悬浮窗独立成员胶囊（docs/UI_SPEC.md §3.1～§3.3）。
 * 26px 固定行高、18px 头像槽位、右侧最多 2 个 12px 状态图标。
 */
export function VoiceCapsule({
  member,
  talkStatus,
  align = "left",
  accentColor,
  bgOpacity,
}: VoiceCapsuleProps) {
  const state = talkStatus ?? member.talkStatus;
  const styles = resolveCapsuleStyles({
    state,
    align,
    accentColor,
    bgOpacity,
  });
  const displayName = sanitizeDisplayText(member.nickname) || "?";
  const statusIcons = resolveStatusIcons(member).slice(0, MAX_STATUS_ICONS);

  return (
    <li
      className="voice-capsule"
      data-state={state}
      data-align={align}
      style={styles.container}
    >
      <span
        aria-hidden="true"
        className="shrink-0 overflow-hidden rounded-full"
        style={{
          ...styles.avatar,
          background: computeAvatarGradient(member.nickname),
        }}
      >
        {member.avatarUrl ? (
          <img
            className="h-full w-full rounded-full object-cover"
            src={member.avatarUrl}
            alt=""
            draggable={false}
          />
        ) : (
          extractAvatarGlyph(member.nickname)
        )}
      </span>

      <span className="min-w-0 truncate" title={displayName} style={styles.name}>
        {displayName}
      </span>

      {statusIcons.length > 0 && (
        <span
          aria-hidden="true"
          data-icon-count={statusIcons.length}
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: STATUS_ICON_GAP,
            flexShrink: 0,
            maxWidth: STATUS_ICON_AREA_MAX_WIDTH,
          }}
        >
          {statusIcons.map((icon) => {
            const Icon = STATUS_ICON_COMPONENTS[icon.kind];
            return (
              <Icon
                key={icon.kind}
                width={STATUS_ICON_SIZE}
                height={STATUS_ICON_SIZE}
                data-status-icon={
                  icon.hardwareDisabled ? `${icon.kind}:hardware` : icon.kind
                }
                style={statusIconStyle(icon)}
              />
            );
          })}
        </span>
      )}
    </li>
  );
}
