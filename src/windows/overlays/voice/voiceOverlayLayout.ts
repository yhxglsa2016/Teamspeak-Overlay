import type { CSSProperties } from "react";
import { hexToRgb, rgbChannels, type RgbColor } from "./components/voiceCapsuleStyles";

/**
 * 编辑态几何常量：与 `src-tauri/src/overlay/layout.rs` 共享 1:1 逻辑坐标约定（未乘 userScale 与 DPI）。
 * 任意修改必须同步更新 Rust 端 `EDIT_*` 常量，确保 Win32 顶层命中区与 React 渲染像素对齐。
 */
export const EDIT_SURFACE_PADDING_PX = 8;
export const EDIT_HEADER_WIDTH_PX = 200;
export const EDIT_HEADER_HEIGHT_PX = 24;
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
