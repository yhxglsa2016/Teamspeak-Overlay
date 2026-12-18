import type { CSSProperties } from "react";
import type { OverlayAlign } from "../../../../types/config";
import type { TalkStatus } from "../../../../types/voice";

export const DEFAULT_ACCENT_COLOR = "#22C55E";
export const DEFAULT_WHISPER_COLOR = "#F59E0B";
export const DEFAULT_BG_OPACITY = 0.58;

export const CAPSULE_HEIGHT = 26;
export const CAPSULE_MIN_WIDTH = 104;
export const CAPSULE_MAX_WIDTH = 168;
export const CAPSULE_BORDER_WIDTH = 1;
export const CAPSULE_FONT_WEIGHT = 500;
export const CAPSULE_NAME_MAX_WIDTH = 110;
export const AVATAR_SIZE = 18;
export const AVATAR_GLYPH_FONT_SIZE = 10;

export const STATUS_ICON_SIZE = 12;
export const STATUS_ICON_GAP = 3;
export const STATUS_ICON_AREA_MAX_WIDTH = 27;

export const CAPSULE_STATE_TRANSITION =
  "color 140ms ease, background 140ms ease, border-color 140ms ease, box-shadow 140ms ease, opacity 140ms ease, filter 140ms ease";

export interface RgbColor {
  r: number;
  g: number;
  b: number;
}

const FALLBACK_ACCENT_RGB: RgbColor = { r: 34, g: 197, b: 94 };
const FALLBACK_WHISPER_RGB: RgbColor = { r: 245, g: 158, b: 11 };

/** 解析 #RGB / #RRGGBB 颜色；非法值回退指定颜色 */
export function hexToRgb(hex: string | undefined, fallback: RgbColor): RgbColor {
  if (!hex) return fallback;
  const trimmed = hex.trim();
  const short = /^#([0-9a-fA-F]{3})$/.exec(trimmed);
  if (short) {
    const digits = short[1];
    return {
      r: Number.parseInt(digits[0] + digits[0], 16),
      g: Number.parseInt(digits[1] + digits[1], 16),
      b: Number.parseInt(digits[2] + digits[2], 16),
    };
  }
  const long = /^#([0-9a-fA-F]{6})$/.exec(trimmed);
  if (long) {
    const value = long[1];
    return {
      r: Number.parseInt(value.slice(0, 2), 16),
      g: Number.parseInt(value.slice(2, 4), 16),
      b: Number.parseInt(value.slice(4, 6), 16),
    };
  }
  return fallback;
}

export function normalizeHexColor(hex: string | undefined, fallback: string): string {
  if (!hex) return fallback;
  const trimmed = hex.trim();
  if (/^#[0-9a-fA-F]{3}$/.test(trimmed)) {
    return `#${trimmed[1]}${trimmed[1]}${trimmed[2]}${trimmed[2]}${trimmed[3]}${trimmed[3]}`;
  }
  if (/^#[0-9a-fA-F]{6}$/.test(trimmed)) {
    return trimmed;
  }
  return fallback;
}

export function rgbChannels(color: RgbColor): string {
  return `${color.r}, ${color.g}, ${color.b}`;
}

export function clampOpacity(value: number | undefined): number {
  if (value === undefined || !Number.isFinite(value)) return DEFAULT_BG_OPACITY;
  return Math.min(1, Math.max(0, value));
}

function roundAlpha(value: number): number {
  return Math.round(value * 1000) / 1000;
}

export interface CapsuleStyleParams {
  state: TalkStatus;
  align: OverlayAlign;
  accentColor?: string;
  whisperColor?: string;
  bgOpacity?: number;
}

export interface CapsuleStyleSet {
  container: CSSProperties;
  avatar: CSSProperties;
  name: CSSProperties;
}

/**
 * 计算胶囊在沉默 / 说话 / 耳语三态的确定性视觉样式。
 * 三种状态均固定 font-weight: 500 与 1px 边框，说话切换不会改变布局尺寸。
 */
export function resolveCapsuleStyles(params: CapsuleStyleParams): CapsuleStyleSet {
  const alignRight = params.align === "right";
  const isSilent = params.state === "silent";
  const isWhisper = params.state === "whispering";
  const alpha = clampOpacity(params.bgOpacity);

  const accentRgb = hexToRgb(params.accentColor, FALLBACK_ACCENT_RGB);
  const whisperRgb = hexToRgb(params.whisperColor, FALLBACK_WHISPER_RGB);
  const activeRgb = isWhisper ? whisperRgb : accentRgb;
  const activeHex = isWhisper
    ? normalizeHexColor(params.whisperColor, DEFAULT_WHISPER_COLOR)
    : normalizeHexColor(params.accentColor, DEFAULT_ACCENT_COLOR);

  const gradientDirection = alignRight ? 270 : 90;
  const activeChannels = rgbChannels(activeRgb);
  const activeBackground = `linear-gradient(${gradientDirection}deg, rgba(${activeChannels}, 0.22), rgba(12, 15, 20, ${roundAlpha(Math.min(0.92, alpha + 0.16))}))`;
  const silentBackground = `rgba(12, 15, 20, ${roundAlpha(alpha * 0.65)})`;

  const container: CSSProperties = {
    boxSizing: "border-box",
    display: "inline-flex",
    alignItems: "center",
    gap: 6,
    flexDirection: alignRight ? "row-reverse" : "row",
    width: "fit-content",
    minWidth: CAPSULE_MIN_WIDTH,
    maxWidth: CAPSULE_MAX_WIDTH,
    height: CAPSULE_HEIGHT,
    padding: alignRight ? "0 5px 0 8px" : "0 8px 0 5px",
    borderRadius: 9999,
    borderStyle: "solid",
    borderWidth: CAPSULE_BORDER_WIDTH,
    borderColor: isSilent
      ? "rgba(255, 255, 255, 0.05)"
      : `rgba(${activeChannels}, 0.35)`,
    background: isSilent ? silentBackground : activeBackground,
    backdropFilter: "blur(6px)",
    WebkitBackdropFilter: "blur(6px)",
    fontSize: 12,
    fontWeight: CAPSULE_FONT_WEIGHT,
    lineHeight: 1,
    whiteSpace: "nowrap",
    transition: CAPSULE_STATE_TRANSITION,
  };

  const avatar: CSSProperties = {
    width: AVATAR_SIZE,
    height: AVATAR_SIZE,
    flexShrink: 0,
    borderRadius: "50%",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    overflow: "hidden",
    fontSize: AVATAR_GLYPH_FONT_SIZE,
    fontWeight: 600,
    color: "rgba(255, 255, 255, 0.88)",
    opacity: isSilent ? 0.62 : 1,
    filter: isSilent ? "saturate(0.75)" : "saturate(1.1)",
    boxShadow: isSilent
      ? "0 0 0 1.5px transparent"
      : `0 0 0 1.8px ${activeHex}, 0 0 8px rgba(${activeChannels}, ${isWhisper ? 0.9 : 0.85})`,
    transition: "box-shadow 140ms ease, opacity 140ms ease, filter 140ms ease",
  };

  const name: CSSProperties = {
    flex: "0 1 auto",
    minWidth: 0,
    maxWidth: CAPSULE_NAME_MAX_WIDTH,
    fontSize: 12,
    fontWeight: CAPSULE_FONT_WEIGHT,
    letterSpacing: "0.01em",
    lineHeight: "16px",
    whiteSpace: "nowrap",
    overflow: "hidden",
    textOverflow: "ellipsis",
    color: isSilent
      ? "rgba(255, 255, 255, 0.54)"
      : isWhisper
        ? "#FEF3C7"
        : "#FFFFFF",
    textAlign: alignRight ? "right" : "left",
    transition: "color 140ms ease",
  };

  return { container, avatar, name };
}
