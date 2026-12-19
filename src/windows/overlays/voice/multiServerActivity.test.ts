import { describe, expect, it } from "vitest";
import type { ActivityFeedItem } from "./activityFeed";
import { formatActivityFeedItemText, MAX_ACTIVITY_ITEMS } from "./activityFeed";
import { buildActivityFeedRenderItems, computeActivityFeedLeaving } from "./activityFeedView";
import {
  ACTIVITY_AGGREGATION_WINDOW_MS,
  applyMultiServerActivityEvent,
  clearConnectionActivity,
  getNextMultiActivityExpiryAtMs,
  initialMultiServerActivityState,
  pruneMultiActivityItems,
  syncMultiActivityEnabled,
  type MultiActivityEventInput,
  type MultiServerActivityState,
} from "./multiServerActivity";

function event(
  eventId: string,
  overrides: Partial<MultiActivityEventInput> = {},
): MultiActivityEventInput {
  return {
    eventId,
    sessionId: "10",
    source: "ts6",
    kind: "join",
    memberId: "member-1",
    nickname: `Member-${eventId}`,
    timestampMs: 0,
    connectionKeyId: "ts6:1",
    serverLabel: "TS6·主服",
    ...overrides,
  };
}

function apply(
  state: MultiServerActivityState,
  input: MultiActivityEventInput,
  nowMs: number,
  options: { durationSec?: number; enabled?: boolean; visible?: boolean } = {},
): MultiServerActivityState {
  return applyMultiServerActivityEvent(state, input, {
    nowMs,
    durationSec: options.durationSec ?? 4,
    enabled: options.enabled ?? state.enabled,
    visible: options.visible ?? true,
  });
}

describe("全局单一 3 条聚合动态条", () => {
  it("最多同时保留 3 条，含退场渲染总条目仍严格不超过 3 条", () => {
    let state = initialMultiServerActivityState;
    for (let index = 1; index <= 4; index += 1) {
      state = apply(
        state,
        event(`e${index}`, {
          connectionKeyId: `ts6:${index}`,
          serverLabel: `TS6·服${index}`,
          nickname: `User-${index}`,
        }),
        1000 + index * 10,
      );
    }
    expect(MAX_ACTIVITY_ITEMS).toBe(3);
    expect(state.items.map((item) => item.eventId)).toEqual(["e2", "e3", "e4"]);

    // 模拟 3 条中一条自然到期进入退场，渲染总数仍不超过 3
    const previous = state.items;
    const active = previous.slice(1);
    const leavingResult = computeActivityFeedLeaving(previous, active, [], {
      paused: false,
      enabled: true,
      sessionChanged: false,
      reducedMotion: false,
    });
    expect(leavingResult.leavingItems).toHaveLength(1);
    const rendered = buildActivityFeedRenderItems(active, leavingResult.leavingItems);
    expect(rendered).toHaveLength(3);
  });

  it("同连接、同语音会话、同方向在 500ms 窗口内聚合计数，跨连接/会话/方向不合并", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("e1", { nickname: "Alice" }), 1000);
    expect(state.items).toHaveLength(1);
    expect(state.items[0].aggregatedCount).toBe(1);

    state = apply(state, event("e2", { nickname: "Bob" }), 1300);
    expect(state.items).toHaveLength(1);
    expect(state.items[0].aggregatedCount).toBe(2);
    expect(state.items[0].expiresAtMs).toBe(5000);

    state = apply(state, event("e3", { nickname: "Cindy" }), 1499);
    expect(state.items).toHaveLength(1);
    expect(state.items[0].aggregatedCount).toBe(3);
    expect(formatActivityFeedItemText(state.items[0]).fullText).toBe(
      "[TS6·主服] + 3 人进入",
    );

    // 固定窗口在首事件 +500ms 到期，新事件开启新窗口与条目
    state = apply(state, event("e4", { nickname: "Dora" }), 1500);
    expect(state.items).toHaveLength(2);
    expect(state.items[0].aggregatedCount).toBe(3);
    expect(state.items[1].aggregatedCount).toBe(1);
    expect(formatActivityFeedItemText(state.items[1]).fullText).toBe(
      "[TS6·主服] + Dora 进入",
    );
    expect(ACTIVITY_AGGREGATION_WINDOW_MS).toBe(500);

    // 不同连接、不同会话、不同方向各自独立
    state = apply(
      state,
      event("e5", { connectionKeyId: "ts6:2", serverLabel: "TS6·副服", nickname: "Evan" }),
      1510,
    );
    state = apply(state, event("e6", { sessionId: "11", nickname: "Fay" }), 1520);
    state = apply(state, event("e7", { kind: "leave", nickname: "Gale" }), 1530);
    expect(state.items.map((item) => item.eventId)).toEqual(["e5", "e6", "e7"]);
    expect(state.items.every((item) => item.aggregatedCount === 1)).toBe(true);
  });

  it("同窗口内离开方向也按计数聚合且带前缀文案", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("l1", { kind: "leave", nickname: "Alice" }), 1000);
    state = apply(state, event("l2", { kind: "leave", nickname: "Bob" }), 1200);
    expect(state.items).toHaveLength(1);
    expect(state.items[0].aggregatedCount).toBe(2);
    expect(formatActivityFeedItemText(state.items[0]).fullText).toBe(
      "[TS6·主服] - 2 人离开",
    );
  });

  it("单条事件沿用昵称文案，多服带方括号来源前缀", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("e1", { nickname: "\u0000Alice" }), 1000);
    const model = formatActivityFeedItemText(state.items[0]);
    expect(model.prefix).toBe("[TS6·主服]");
    expect(model.sign).toBe("+");
    expect(model.body).toBe("Alice 进入");
    expect(model.fullText).toBe("[TS6·主服] + Alice 进入");
    expect(model.aggregated).toBe(false);

    const singleItem: ActivityFeedItem = {
      eventId: "single",
      sessionId: "1",
      source: "mock",
      kind: "join",
      nickname: "Alice",
      arrivedAtMs: 0,
      expiresAtMs: 4000,
    };
    expect(formatActivityFeedItemText(singleItem).fullText).toBe("+ Alice 进入频道");
  });

  it("按连接归属清理仅清该服动态与聚合窗口，不影响其他连接", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("a1", { connectionKeyId: "ts6:1", nickname: "Alice" }), 1000);
    state = apply(state, event("a2", { connectionKeyId: "ts6:1", nickname: "Bob" }), 1100);
    state = apply(
      state,
      event("b1", {
        connectionKeyId: "ts3:7",
        serverLabel: "TS3·备用",
        source: "ts3",
        nickname: "Carol",
      }),
      1200,
    );
    expect(state.items).toHaveLength(2);

    const cleared = clearConnectionActivity(state, "ts6:1");
    expect(cleared.items.map((item) => item.eventId)).toEqual(["b1"]);
    expect(cleared.windows.every((window) => window.connectionKeyId !== "ts6:1")).toBe(true);

    // 清理后同连接新事件重新从 1 开始计数
    const next = apply(cleared, event("a3", { connectionKeyId: "ts6:1", nickname: "Dan" }), 1250);
    const a3 = next.items.find((item) => item.eventId === "a3");
    expect(a3?.aggregatedCount).toBe(1);
  });

  it("关闭动态条期间继续消费事件游标，重开不重播历史事件", () => {
    let state = initialMultiServerActivityState;
    state = syncMultiActivityEnabled(state, false);
    for (let index = 1; index <= 5; index += 1) {
      state = apply(
        state,
        event(`e${index}`, { nickname: `Member-${index}` }),
        1000 + index * 100,
        { enabled: false },
      );
      expect(state.items).toEqual([]);
    }
    expect(state.seenEventIds).toEqual(
      expect.arrayContaining(["e1", "e2", "e3", "e4", "e5"]),
    );

    state = syncMultiActivityEnabled(state, true);
    expect(state.enabled).toBe(true);
    expect(state.items).toEqual([]);
    for (let index = 1; index <= 5; index += 1) {
      state = apply(state, event(`e${index}`), 5000 + index * 100, { enabled: true });
    }
    expect(state.items).toEqual([]);

    state = apply(state, event("fresh", { nickname: "Newcomer" }), 6000, { enabled: true });
    expect(state.items.map((item) => item.eventId)).toEqual(["fresh"]);
  });

  it("未显示分组的事件仅消费事件 ID 不产生可见动态", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("hidden-1"), 1000, { visible: false });
    expect(state.items).toEqual([]);
    expect(state.seenEventIds).toContain("hidden-1");
    state = apply(state, event("hidden-1"), 1100, { visible: true });
    expect(state.items).toEqual([]);
    state = apply(state, event("visible-1"), 1200, { visible: true });
    expect(state.items.map((item) => item.eventId)).toEqual(["visible-1"]);
  });

  it("到期裁剪返回最早到期时刻并同步清理失效聚合窗口", () => {
    let state = initialMultiServerActivityState;
    state = apply(state, event("e1"), 1000, { durationSec: 2 });
    state = apply(state, event("e2", { connectionKeyId: "ts6:2", serverLabel: "TS6·副服" }), 1500, {
      durationSec: 4,
    });
    expect(getNextMultiActivityExpiryAtMs(state)).toBe(3000);
    const pruned = pruneMultiActivityItems(state, 3000);
    expect(pruned.items.map((item) => item.eventId)).toEqual(["e2"]);
    expect(pruned.windows.map((window) => window.itemId)).toEqual(["e2"]);
    expect(getNextMultiActivityExpiryAtMs(pruned)).toBe(5500);
  });
});
