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

  it("启用向上动态条时顶部偏移恒定为 76px/106px，不随 0~3 条动态条数量变化", () => {
    // 锁定 + 启用 + 向上展开：恒定 76px 固定透明槽位
    expect(
      computeVoiceTopOffsetLogical({
        locked: true,
        activityFeedEnabled: true,
        feedDirection: "above",
      }),
    ).toBe(76);

    // 未锁定编辑态 + 启用 + 向上展开：恒定 76 + 30 = 106px
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: true,
        feedDirection: "above",
      }),
    ).toBe(106);

    // 锁定 + 向下展开 / 关闭动态条：0px
    expect(
      computeVoiceTopOffsetLogical({
        locked: true,
        activityFeedEnabled: true,
        feedDirection: "below",
      }),
    ).toBe(0);
    expect(
      computeVoiceTopOffsetLogical({
        locked: true,
        activityFeedEnabled: false,
        feedDirection: "above",
      }),
    ).toBe(0);

    // 未锁定编辑态 + 向下展开 / 关闭动态条：仅含 30px 顶部拖拽条
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: true,
        feedDirection: "below",
      }),
    ).toBe(30);
    expect(
      computeVoiceTopOffsetLogical({
        locked: false,
        activityFeedEnabled: false,
        feedDirection: "above",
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
