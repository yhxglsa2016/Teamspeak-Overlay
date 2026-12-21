import { bilingual } from "../../../../i18n/locale";
import type { CSSProperties } from "react";
import type { OverlayAlign } from "../../../../types/config";
import type { MicEvidence } from "../../../../types/voice";
import { sanitizeDisplayText } from "./textSanitizer";
import {
  DEFAULT_ACCENT_COLOR,
  normalizeHexColor,
} from "./voiceCapsuleStyles";

export interface VoiceGroupHeaderProps {
  /** 已含来源简称的标头文本，如 "TS6·主服" */
  label: string;
  micEvidence?: MicEvidence;
  reconnecting?: boolean;
  align?: OverlayAlign;
  accentColor?: string;
}

/**
 * 多服分组标头（docs/UI_SPEC.md §3.5）：
 * 固定 18px 高、单行纯文本截断、右侧固定空间麦克风三态标记，不占成员右侧双图标槽位。
 */
export function VoiceGroupHeader({
  label,
  micEvidence = "none",
  reconnecting = false,
  align = "left",
  accentColor,
}: VoiceGroupHeaderProps) {
  const accent = normalizeHexColor(accentColor, DEFAULT_ACCENT_COLOR);
  const evidence: MicEvidence =
    micEvidence === "high" || micEvidence === "medium" ? micEvidence : "none";
  const displayLabel = sanitizeDisplayText(label) || "?";
  const alignRight = align === "right";

  const containerStyle: CSSProperties = {
    boxSizing: "border-box",
    height: 18,
    minHeight: 18,
    maxHeight: 18,
    maxWidth: 168,
    width: "fit-content",
    padding: "0 6px",
    borderRadius: 5,
    display: "inline-flex",
    alignItems: "center",
    gap: 4,
    fontSize: 10.5,
    lineHeight: 1,
    whiteSpace: "nowrap",
    overflow: "hidden",
    color: "rgba(255, 255, 255, 0.78)",
    background: "rgba(10, 12, 16, 0.55)",
    border: "1px solid rgba(255, 255, 255, 0.06)",
    alignSelf: alignRight ? "flex-end" : "flex-start",
    flexShrink: 0,
  };

  const markerStyle: CSSProperties = {
    display: "inline-flex",
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
    width: 8,
    height: 8,
  };

  const dotStyle: CSSProperties =
    evidence === "high"
      ? {
          width: 6,
          height: 6,
          borderRadius: 9999,
          background: accent,
          boxShadow: `0 0 4px ${accent}`,
        }
      : evidence === "medium"
        ? {
            width: 5,
            height: 5,
            borderRadius: 9999,
            background: accent,
            opacity: 0.45,
          }
        : { width: 0, height: 0 };

  return (
    <div
      className="voice-group-header"
      data-align={align}
      data-reconnecting={reconnecting ? "true" : undefined}
      data-mic-evidence={evidence}
      style={containerStyle}
    >
      <span className="min-w-0 truncate" title={displayLabel}>
        {displayLabel}
      </span>
      {reconnecting && (
        <span
          data-testid="voice-group-reconnecting-label"
          style={{ flexShrink: 0, color: "#FBBF24", fontWeight: 500 }}
        >
          {bilingual("重连中", "Reconnecting")}
        </span>
      )}
      <span aria-hidden="true" data-mic-marker={evidence} style={markerStyle}>
        {evidence !== "none" && <span style={dotStyle} />}
      </span>
    </div>
  );
}
