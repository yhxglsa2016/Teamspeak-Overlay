import { describe, expect, it } from "vitest";
import type { ActivityFeedItem } from "./activityFeed";
import {
  ACTIVITY_EXIT_DURATION_MS,
  buildActivityFeedRenderItems,
  computeActivityFeedLeaving,
  removeActivityFeedLeaving,
  requiredActivityHeightPx,
} from "./activityFeedView";

function item(eventId: string): ActivityFeedItem {
  return {
    eventId,
    sessionId: "1",
    source: "mock",
    kind: "join",
    nickname: `Member-${eventId}`,
    arrivedAtMs: 0,
    expiresAtMs: 4000,
  };
}

const activeOptions = {
  paused: false,
  enabled: true,
  sessionChanged: false,
  reducedMotion: false,
} as const;

describe("activityFeedView 渲染上限与退场状态", () => {
  it("在 1～3 条动态时保持 4px 成员间距，并为 3 条预留 76px", () => {
    expect([0, 1, 2, 3].map(requiredActivityHeightPx)).toEqual([0, 26, 51, 76]);
  });

  it("第 4 条到达淘汰最旧条时渲染列表严格为 3 条且不保留退场占位", () => {
    const previous = [item("e1"), item("e2"), item("e3")];
    const items = [item("e2"), item("e3"), item("e4")];
    const result = computeActivityFeedLeaving(previous, items, [], activeOptions);
    expect(result.leavingItems).toEqual([]);
    expect(result.newlyLeaving).toEqual([]);

    const rendered = buildActivityFeedRenderItems(items, result.leavingItems);
    expect(rendered).toHaveLength(3);
    expect(rendered.map((entry) => entry.item.eventId)).toEqual(["e2", "e3", "e4"]);
    expect(rendered.every((entry) => !entry.leaving)).toBe(true);
  });

  it("3 条中自然到期一条时仅允许 1 条进入 leaving，总数仍为 3", () => {
    const previous = [item("e1"), item("e2"), item("e3")];
    const items = [item("e2"), item("e3")];
    const result = computeActivityFeedLeaving(previous, items, [], activeOptions);
    expect(result.leavingItems.map((entry) => entry.eventId)).toEqual(["e1"]);
    expect(result.newlyLeaving.map((entry) => entry.eventId)).toEqual(["e1"]);

    const rendered = buildActivityFeedRenderItems(items, result.leavingItems);
    expect(rendered).toHaveLength(3);
    expect(rendered[0]).toMatchObject({ leaving: true });
    expect(rendered[0].item.eventId).toBe("e1");
  });

  it("最后一条到期时进入 leaving，160ms 到期清理后清空", () => {
    expect(ACTIVITY_EXIT_DURATION_MS).toBe(160);
    const result = computeActivityFeedLeaving([item("e1")], [], [], activeOptions);
    expect(result.leavingItems.map((entry) => entry.eventId)).toEqual(["e1"]);
    const leavingRendered = buildActivityFeedRenderItems([], result.leavingItems);
    expect(leavingRendered).toHaveLength(1);
    expect(leavingRendered[0].leaving).toBe(true);

    const afterExit = removeActivityFeedLeaving(
      result.leavingItems,
      new Set(["e1"]),
    );
    expect(afterExit).toEqual([]);
    expect(buildActivityFeedRenderItems([], afterExit)).toEqual([]);
  });

  it("暂停、关闭或会话切换时立即清空退场条目且不新增", () => {
    const existing = [item("old-1"), item("old-2")];
    for (const options of [
      { ...activeOptions, paused: true },
      { ...activeOptions, enabled: false },
      { ...activeOptions, sessionChanged: true },
      { ...activeOptions, reducedMotion: true },
    ]) {
      const result = computeActivityFeedLeaving(
        [item("e1"), item("e2")],
        [],
        existing,
        options,
      );
      expect(result.leavingItems).toEqual([]);
      expect(result.newlyLeaving).toEqual([]);
      expect(buildActivityFeedRenderItems([], result.leavingItems)).toEqual([]);
    }
  });

  it("退场与新活跃条目并存时任意时刻总渲染条目数不超过 3", () => {
    const existing = [item("old-1"), item("old-2")];
    const items = [item("e3"), item("e4")];
    const result = computeActivityFeedLeaving(items, items, existing, activeOptions);
    expect(result.leavingItems).toHaveLength(1);
    const rendered = buildActivityFeedRenderItems(items, result.leavingItems);
    expect(rendered).toHaveLength(3);

    const overflow = buildActivityFeedRenderItems(
      [item("a"), item("b"), item("c")],
      [item("old-1"), item("old-2")],
    );
    expect(overflow).toHaveLength(3);
    expect(overflow.every((entry) => !entry.leaving)).toBe(true);
  });
});
