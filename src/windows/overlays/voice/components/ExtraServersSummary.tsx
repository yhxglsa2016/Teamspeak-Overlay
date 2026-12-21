import { bilingual } from "../../../../i18n/locale";
import type { CSSProperties } from "react";
import type { OverlayAlign } from "../../../../types/config";
import {
  DEFAULT_BG_OPACITY,
  clampOpacity,
} from "./voiceCapsuleStyles";

export interface ExtraServersSummaryProps {
  count: number;
  align?: OverlayAlign;
  bgOpacity?: number;
}

/**
 * 多服额外服务器摘要角标（docs/UI_SPEC.md §3.5）：
 * 紧凑 20px 高，展示 `+N 个服务器`，与组末尾间距 2px。
 */
export function ExtraServersSummary({
  count,
  align = "left",
  bgOpacity,
}: ExtraServersSummaryProps) {
  const visibleCount = Number.isFinite(count) ? Math.max(0, Math.trunc(count)) : 0;
  if (visibleCount <= 0) return null;
  const alignRight = align === "right";
  const alpha = clampOpacity(bgOpacity ?? DEFAULT_BG_OPACITY);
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
    <div
      className="voice-extra-servers-summary"
      data-align={align}
      style={containerStyle}
    >
      +{visibleCount}{bilingual(" 个服务器", visibleCount === 1 ? " server" : " servers")}
    </div>
  );
}
