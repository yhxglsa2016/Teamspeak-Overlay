import { describe, expect, it } from "vitest";
import {
  ABOVE_ACTIVITY_SLOT_HEIGHT_PX,
  EDIT_BUTTON_HEIGHT_PX,
  EDIT_BUTTON_WIDTH_PX,
  EDIT_HEADER_GAP_PX,
  EDIT_HEADER_HEIGHT_PX,
  EDIT_HEADER_TOTAL_HEIGHT_PX,
  EDIT_QUICK_LOCK_BUTTON_RECT,
  EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX,
  computeVoiceTopOffsetLogical,
  measureUnscaledContentSize,
} from "./voiceOverlayLayout";

describe("voiceOverlayLayout", () => {
  it("与 Rust 侧共享一致的编辑态几何常量、固定动态条槽位高度与快捷锁定按钮矩形", () => {
    expect(EDIT_HEADER_HEIGHT_PX).toBe(24);
    expect(EDIT_HEADER_GAP_PX).toBe(6);
    expect(EDIT_HEADER_TOTAL_HEIGHT_PX).toBe(30);
    expect(ABOVE_ACTIVITY_SLOT_HEIGHT_PX).toBe(76);
    expect(EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX).toBe(216);
    expect(EDIT_QUICK_LOCK_BUTTON_RECT).toEqual({
      x: 140,
      y: 10,
      width: EDIT_BUTTON_WIDTH_PX,
      height: EDIT_BUTTON_HEIGHT_PX,
    });
  });

  it("在两种显示方向下都预留固定控制栏，向上展开另预留 76px", () => {
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: true, feedDirection: "above" })).toBe(106);
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: true, feedDirection: "below" })).toBe(30);
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: false, feedDirection: "above" })).toBe(30);
  });

  it("测量内容尺寸时按缩放反算并向上取整，防止亚像素高度触发 WebView 滚动条", () => {
    const fakeElement = {
      offsetWidth: 216,
      offsetHeight: 186,
      getBoundingClientRect: () =>
        ({
          width: 216.2 * 1.25,
          height: 186.4 * 1.25,
        }) as DOMRect,
    };

    expect(measureUnscaledContentSize(fakeElement, 1.25)).toEqual({
      width: 217,
      height: 187,
    });
  });
});
