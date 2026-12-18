import type { CSSProperties } from "react";
import type { OverlayAlign } from "../../../../types/config";
import { createOverflowBadgeModel } from "./overflowBadgeModel";
import {
  DEFAULT_ACCENT_COLOR,
  DEFAULT_BG_OPACITY,
  clampOpacity,
  normalizeHexColor,
} from "./voiceCapsuleStyles";

export interface OverflowBadgeProps {
  hiddenCount: number;
  hiddenTalkingCount: number;
  align?: OverlayAlign;
  accentColor?: string;
  bgOpacity?: number;
}

/**
 * 超额人数折叠角标（docs/UI_SPEC.md §3.1）：
 * 普通 "+N 人"；存在隐藏发言者时 "+N 人 · M 说话中"（说话中主题色高亮）。
 */
export function OverflowBadge({
  hiddenCount,
  hiddenTalkingCount,
  align = "left",
  accentColor,
  bgOpacity,
}: OverflowBadgeProps) {
  const model = createOverflowBadgeModel(hiddenCount, hiddenTalkingCount);
  if (!model.visible) return null;

  const alignRight = align === "right";
  const alpha = clampOpacity(bgOpacity ?? DEFAULT_BG_OPACITY);
  const accent = normalizeHexColor(accentColor, DEFAULT_ACCENT_COLOR);
  const containerStyle: CSSProperties = {
    marginTop: 2,
    height: 20,
    padding: "0 8px",
    borderRadius: 9999,
    display: "inline-flex",
    alignItems: "center",
    fontSize: 10.5,
    lineHeight: 1,
    color: "rgba(255, 255, 255, 0.68)",
    background: `rgba(10, 12, 16, ${Math.round(alpha * 0.82 * 1000) / 1000})`,
    border: "1px solid rgba(255, 255, 255, 0.06)",
    width: "fit-content",
    whiteSpace: "nowrap",
    alignSelf: alignRight ? "flex-end" : "flex-start",
  };

  return (
    <div className="voice-overflow-badge" data-align={align} style={containerStyle}>
      <span>{model.speakingText ? `${model.text} · ` : model.text}</span>
      {model.speakingText && (
        <span style={{ color: accent, fontWeight: 600 }}>{model.speakingText}</span>
      )}
    </div>
  );
}
