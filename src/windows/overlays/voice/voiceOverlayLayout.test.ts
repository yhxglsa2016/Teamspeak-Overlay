import { describe, expect, it } from "vitest";
import {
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
  it("与 Rust 侧共享一致的编辑态几何常量与快捷锁定按钮矩形", () => {
    expect(EDIT_HEADER_HEIGHT_PX).toBe(24);
    expect(EDIT_HEADER_GAP_PX).toBe(6);
    expect(EDIT_HEADER_TOTAL_HEIGHT_PX).toBe(30);
    expect(EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX).toBe(216);
    expect(EDIT_QUICK_LOCK_BUTTON_RECT).toEqual({
      x: 140,
      y: 10,
      width: EDIT_BUTTON_WIDTH_PX,
      height: EDIT_BUTTON_HEIGHT_PX,
    });
  });

  it("未锁定编辑态与锁定态下均正确计算成员上方临时逻辑偏移", () => {
    // 锁定且无动态条：0
    expect(
      computeVoiceTopOffsetLogical({
        locked: true,
        activityFeedEnabled: true,
        feedDirection: "above",
        visibleAboveActivityCount: 0,
        requiredAboveActivityHeightPx: 0,
      }),
    ).toBe(0);

    // 未锁定编辑态且无动态条：仅含 30px 拖拽栏高度
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: true,
        feedDirection: "above",
        visibleAboveActivityCount: 0,
        requiredAboveActivityHeightPx: 0,
      }),
    ).toBe(30);

    // 未锁定编辑态 + 3 条向上动态条（75px）：30 + 75 = 105
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: true,
        feedDirection: "above",
        visibleAboveActivityCount: 3,
        requiredAboveActivityHeightPx: 75,
      }),
    ).toBe(105);

    // 锁定后仅保留动态条偏移（75px），与编辑态精确差 30px 拖拽栏高度
    expect(
      computeVoiceTopOffsetLogical({
        locked: true,
        activityFeedEnabled: true,
        feedDirection: "above",
        visibleAboveActivityCount: 3,
        requiredAboveActivityHeightPx: 75,
      }),
    ).toBe(75);

    // 动态条向下展开或关闭时不叠加动态条偏移，但编辑态仍保留 30px 拖拽栏偏移
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: true,
        feedDirection: "below",
        visibleAboveActivityCount: 3,
        requiredAboveActivityHeightPx: 75,
      }),
    ).toBe(30);

    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: false,
        feedDirection: "above",
        visibleAboveActivityCount: 3,
        requiredAboveActivityHeightPx: 75,
      }),
    ).toBe(30);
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
