import type { CSSProperties } from "react";
import type { ActivityFeedDirection } from "./activityFeed";
import { hexToRgb, rgbChannels, type RgbColor } from "./components/voiceCapsuleStyles";

/**
 * 编辑态几何常量：与 `src-tauri/src/overlay/layout.rs` 共享 1:1 逻辑坐标约定（未乘 userScale 与 DPI）。
 * 任意修改必须同步更新 Rust 端 `EDIT_*` 常量，确保 Win32 顶层命中区与 React 渲染像素对齐。
 */
export const EDIT_SURFACE_PADDING_PX = 8;
export const EDIT_HEADER_WIDTH_PX = 200;
export const EDIT_HEADER_HEIGHT_PX = 24;
export const EDIT_HEADER_GAP_PX = 6;
export const EDIT_HEADER_TOTAL_HEIGHT_PX = EDIT_HEADER_HEIGHT_PX + EDIT_HEADER_GAP_PX;
export const EDIT_BUTTON_WIDTH_PX = 68;
export const EDIT_BUTTON_HEIGHT_PX = 20;
export const EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX =
  EDIT_HEADER_WIDTH_PX + EDIT_SURFACE_PADDING_PX * 2;

export interface LogicalRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/**
 * 编辑态快捷「锁定穿透」按钮相对悬浮窗左上角的精确逻辑矩形：
 * - x = padding(8) + headerWidth(200) - buttonWidth(68) = 140
 * - y = padding(8) + (headerHeight(24) - buttonHeight(20)) / 2 = 10
 */
export const EDIT_QUICK_LOCK_BUTTON_RECT: LogicalRect = {
  x: EDIT_SURFACE_PADDING_PX + EDIT_HEADER_WIDTH_PX - EDIT_BUTTON_WIDTH_PX,
  y: EDIT_SURFACE_PADDING_PX + (EDIT_HEADER_HEIGHT_PX - EDIT_BUTTON_HEIGHT_PX) / 2,
  width: EDIT_BUTTON_WIDTH_PX,
  height: EDIT_BUTTON_HEIGHT_PX,
};

/**
 * 计算成员列表上方的临时逻辑偏移量：
 * - 未锁定编辑态包含顶部拖拽条（24px）及其下间距（6px），共 30px；
 * - 启用动态条且向上展开时累加当前可见动态条占用高度。
 * 该偏移仅作用于运行态 HWND 顶部上移，使成员列表在解锁、弹出动态条与锁定时保持屏幕 Y 锚点不变。
 */
export function computeVoiceTopOffsetLogical(params: {
  readonly locked: boolean;
  readonly activityFeedEnabled: boolean;
  readonly feedDirection: ActivityFeedDirection;
  readonly visibleAboveActivityCount: number;
  readonly requiredAboveActivityHeightPx: number;
}): number {
  const editHeaderOffset = params.locked ? 0 : EDIT_HEADER_TOTAL_HEIGHT_PX;
  const activityOffset =
    params.activityFeedEnabled &&
    params.feedDirection === "above" &&
    params.visibleAboveActivityCount > 0
      ? Math.max(0, params.requiredAboveActivityHeightPx)
      : 0;
  return editHeaderOffset + activityOffset;
}

/**
 * 以向上取整的方式测量未缩放内容尺寸，避免 `offsetWidth`/`offsetHeight` 四舍五入
 * 导致亚像素内容超出 WebView 视口并触发裁剪或滚动条。
 */
export function measureUnscaledContentSize(
  element: Pick<HTMLElement, "offsetWidth" | "offsetHeight" | "getBoundingClientRect">,
  scale: number,
): { readonly width: number; readonly height: number } {
  const safeScale = Number.isFinite(scale) && scale > 0 ? scale : 1;
  const rect = element.getBoundingClientRect();
  const rectWidth = Number.isFinite(rect.width) && rect.width > 0 ? Math.ceil(rect.width / safeScale) : 0;
  const rectHeight = Number.isFinite(rect.height) && rect.height > 0 ? Math.ceil(rect.height / safeScale) : 0;
  return {
    width: Math.max(Math.ceil(element.offsetWidth), rectWidth),
    height: Math.max(Math.ceil(element.offsetHeight), rectHeight),
  };
}

const FALLBACK_ACCENT_RGB: RgbColor = { r: 34, g: 197, b: 94 };

/**
 * 按 UI_SPEC §3.4 解析编辑态外框与底罩样式：
 * - 底罩使用当前用户主题色 `rgba(accentRgb, 0.05)`；
 * - 外框使用 `1.5px dashed rgba(accentRgb, 0.9)`，`outlineOffset: "-2px"` 配合内容区 `8px` 内边距，
 *   在不被窗口裁剪的前提下保留 `6px` 视觉留白，且不影响快捷锁定按钮的相对坐标。
 */
export function resolveEditSurfaceStyle(accentColor: string | undefined): CSSProperties {
  const accentRgb = hexToRgb(accentColor, FALLBACK_ACCENT_RGB);
  const channels = rgbChannels(accentRgb);
  return {
    backgroundColor: `rgba(${channels}, 0.05)`,
    outline: `1.5px dashed rgba(${channels}, 0.9)`,
    outlineOffset: "-2px",
    borderRadius: "10px",
  };
}
