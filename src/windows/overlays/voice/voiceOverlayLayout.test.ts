import { describe, expect, it } from "vitest";
import {
  ABOVE_ACTIVITY_SLOT_HEIGHT_PX,
  EDIT_BUTTON_HEIGHT_PX,
  EDIT_BUTTON_WIDTH_PX,
  EDIT_HEADER_GAP_PX,
  EDIT_HEADER_HEIGHT_PX,
  EDIT_HEADER_TOTAL_HEIGHT_PX,
  EDIT_QUICK_LOCK_BUTTON_RECT,
  EDIT_SURFACE_PADDING_PX,
  EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX,
  computeVoiceTopOffsetLogical,
  measureUnscaledContentSize,
} from "./voiceOverlayLayout";

describe("voiceOverlayLayout", () => {
  it.each([
    [96, 140, 208, 46, 56, 76],
    [120, 175, 260, 58, 70, 95],
    [144, 210, 312, 69, 84, 114],
    [192, 280, 416, 92, 112, 152],
  ])("负坐标下与 Win32 编辑框和按钮的物理边界一致（DPI %i）", (dpi, left, right, frame, top, bottom) => {
    const frameTop = computeVoiceTopOffsetLogical({
      activityFeedEnabled: true,
      feedDirection: "above",
    }) - EDIT_HEADER_TOTAL_HEIGHT_PX;
    const button = EDIT_QUICK_LOCK_BUTTON_RECT;
    const x = (value: number) => -800 + Math.round(value * dpi / 96);
    const y = (value: number) => -300 + Math.round(value * dpi / 96);
    expect(y(frameTop)).toBe(-300 + frame);
    expect([
      x(button.x), x(button.x + button.width),
      y(frameTop + button.y), y(frameTop + button.y + button.height),
    ]).toEqual([-800 + left, -800 + right, -300 + top, -300 + bottom]);
  });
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

  it("向上展开共用 76px，向下展开或关闭时只保留 30px", () => {
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: true, feedDirection: "above" })).toBe(76);
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: true, feedDirection: "below" })).toBe(30);
    expect(computeVoiceTopOffsetLogical({ activityFeedEnabled: false, feedDirection: "above" })).toBe(30);
  });

  it("顶部共用槽位时按钮下移 46px，顶栏与成员间距仍为 6px", () => {
    const topOffset = computeVoiceTopOffsetLogical({
      activityFeedEnabled: true,
      feedDirection: "above",
    });
    const frameTop = topOffset - EDIT_HEADER_TOTAL_HEIGHT_PX;
    const headerTop = frameTop + EDIT_SURFACE_PADDING_PX;
    const firstMemberTop = topOffset + EDIT_SURFACE_PADDING_PX;

    expect(frameTop).toBe(46);
    expect(frameTop + EDIT_QUICK_LOCK_BUTTON_RECT.y).toBe(56);
    expect(firstMemberTop - (headerTop + EDIT_HEADER_HEIGHT_PX)).toBe(6);
    expect(EDIT_SURFACE_PADDING_PX + ABOVE_ACTIVITY_SLOT_HEIGHT_PX).toBe(firstMemberTop);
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
