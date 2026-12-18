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
/**
 * 向上展开动态条固定预留槽位高度：3 条(22px) + 2 处间距(3px) + 底部间距(4px) = 76px。
 * 固定槽位使 0~3 条动态条增删或退场时 HWND 顶部与成员列表屏幕 Y 零变化，彻底消除跨进程重绘抖动。
 */
export const ABOVE_ACTIVITY_SLOT_HEIGHT_PX = 76;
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
 * - 启用动态条且向上展开时包含固定 76px 透明动态条槽位高度（与当前 0~3 条动态条数量无关）。
 * 槽位高度恒定确保增减成员与动态条出现/消失时 HWND 顶部坐标不变化，成员列表屏幕 Y 零跳动。
 */
export function computeVoiceTopOffsetLogical(params: {
  readonly locked: boolean;
  readonly activityFeedEnabled: boolean;
  readonly feedDirection: ActivityFeedDirection;
}): number {
  const editHeaderOffset = params.locked ? 0 : EDIT_HEADER_TOTAL_HEIGHT_PX;
  const aboveSlotOffset =
    params.activityFeedEnabled && params.feedDirection === "above"
      ? ABOVE_ACTIVITY_SLOT_HEIGHT_PX
      : 0;
  return editHeaderOffset + aboveSlotOffset;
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
