import { describe, expect, it } from "vitest";
import type { ChannelActivityEvent, VoiceSnapshot } from "../../../types/voice";
import {
  MAX_ACTIVITY_ITEMS,
  applyActivityEvent,
  clampActivityDurationSec,
  getNextActivityExpiryAtMs,
  initialActivityFeedState,
  pruneActivityFeed,
  resolveActivityFeedDirection,
  syncActivityFeed,
  type ActivityFeedState,
} from "./activityFeed";

const snapshot: VoiceSnapshot = {
  sessionId: "100",
  source: "mock",
  connectionId: "1",
  selfClientId: "1001",
  syncState: "ready",
  revision: 1,
  serverName: "Mock",
  channelId: "101",
  channelName: "Mock 频道",
  members: [],
  updatedAtMs: 0,
};

function activity(
  eventId: string,
  overrides: Partial<ChannelActivityEvent> = {},
): ChannelActivityEvent {
  return {
    eventId,
    sessionId: snapshot.sessionId,
    source: snapshot.source,
    kind: "join",
    memberId: "mock:1:1002",
    nickname: `Member-${eventId}`,
    reason: "entered",
    timestampMs: 0,
    ...overrides,
  };
}

function readyFeed(): ActivityFeedState {
  return syncActivityFeed(initialActivityFeedState, snapshot, { enabled: true });
}

describe("activityFeed 配置与基础规则", () => {
  it("停留秒数钳位到 2 ~ 10 秒，默认 4 秒", () => {
    expect(clampActivityDurationSec(undefined)).toBe(4);
    expect(clampActivityDurationSec(Number.NaN)).toBe(4);
    expect(clampActivityDurationSec(1)).toBe(2);
    expect(clampActivityDurationSec(2)).toBe(2);
    expect(clampActivityDurationSec(4)).toBe(4);
    expect(clampActivityDurationSec(10)).toBe(10);
    expect(clampActivityDurationSec(15)).toBe(10);
  });

  it("最多同时显示 3 条，超额立即淘汰最早一条，并按 eventId 去重", () => {
    let state = readyFeed();
    for (let i = 1; i <= 4; i += 1) {
      state = applyActivityEvent(state, activity(`e${i}`), { nowMs: 1000 + i * 100 });
    }
    expect(MAX_ACTIVITY_ITEMS).toBe(3);
    expect(state.items.map((item) => item.eventId)).toEqual(["e2", "e3", "e4"]);

    const duplicate = applyActivityEvent(state, activity("e4"), { nowMs: 2000 });
    expect(duplicate).toBe(state);
    expect(duplicate.items.map((item) => item.eventId)).toEqual(["e2", "e3", "e4"]);

    // 已被淘汰的旧事件到达不会重复入队
    const oldDuplicate = applyActivityEvent(state, activity("e2"), { nowMs: 2400 });
    expect(oldDuplicate.items.map((item) => item.eventId)).toEqual(["e2", "e3", "e4"]);
  });

  it.each([2, 4, 10])("停留 %i 秒后到期移除并正确返回 nextExpiryAtMs", (durationSec) => {
    let state = readyFeed();
    state = applyActivityEvent(state, activity("e1"), {
      nowMs: 1000,
      durationSec,
    });
    const expiry = 1000 + durationSec * 1000;
    expect(state.items).toHaveLength(1);
    expect(state.items[0].expiresAtMs).toBe(expiry);
    expect(getNextActivityExpiryAtMs(state)).toBe(expiry);

    const before = pruneActivityFeed(state, expiry - 1);
    expect(before.items).toHaveLength(1);
    expect(getNextActivityExpiryAtMs(before)).toBe(expiry);

    const expired = pruneActivityFeed(state, expiry);
    expect(expired.items).toEqual([]);
    expect(getNextActivityExpiryAtMs(expired)).toBeNull();
  });

  it("多条动态条时 nextExpiryAtMs 取最早到期时间", () => {
    let state = readyFeed();
    state = applyActivityEvent(state, activity("e1"), { nowMs: 1000, durationSec: 4 });
    state = applyActivityEvent(state, activity("e2"), { nowMs: 2000, durationSec: 2 });
    state = applyActivityEvent(state, activity("e3"), { nowMs: 2500, durationSec: 10 });
    expect(getNextActivityExpiryAtMs(state)).toBe(4000);
    const pruned = pruneActivityFeed(state, 4000);
    expect(pruned.items.map((item) => item.eventId)).toEqual(["e1", "e3"]);
    expect(getNextActivityExpiryAtMs(pruned)).toBe(5000);
  });

  it("关闭动态条开关时清空现有动态条且不再入队", () => {
    let state = readyFeed();
    state = applyActivityEvent(state, activity("e1"), { nowMs: 1000 });
    expect(state.items).toHaveLength(1);

    const disabled = syncActivityFeed(state, snapshot, { enabled: false });
    expect(disabled.enabled).toBe(false);
    expect(disabled.items).toEqual([]);

    const ignored = applyActivityEvent(disabled, activity("e2"), { nowMs: 1200 });
    expect(ignored.items).toEqual([]);

    // 重新开启后保留已见 eventId，避免重放旧动态条
    const reenabled = syncActivityFeed(disabled, snapshot, { enabled: true });
    expect(reenabled.enabled).toBe(true);
    const replay = applyActivityEvent(reenabled, activity("e1"), { nowMs: 1300 });
    expect(replay.items).toEqual([]);
    const fresh = applyActivityEvent(reenabled, activity("e3"), { nowMs: 1400 });
    expect(fresh.items.map((item) => item.eventId)).toEqual(["e3"]);
  });

  it("关闭期间仍消费当前就绪会话事件，重新启用后绝不重播历史缓存", () => {
    let state = readyFeed();
    state = syncActivityFeed(state, snapshot, { enabled: false });
    expect(state.enabled).toBe(false);

    for (let index = 1; index <= 6; index += 1) {
      state = applyActivityEvent(state, activity(`e${index}`), {
        nowMs: 1000 + index * 400,
        enabled: false,
      });
      expect(state.items).toEqual([]);
    }
    expect(state.seenEventIds).toEqual(
      expect.arrayContaining(["e1", "e2", "e3", "e4", "e5", "e6"]),
    );

    // 非当前会话事件不会被记入当前会话已见集合
    const stale = applyActivityEvent(
      state,
      activity("stale", { sessionId: "999" }),
      { nowMs: 3000, enabled: false },
    );
    expect(stale.seenEventIds).not.toContain("stale");

    state = syncActivityFeed(state, snapshot, { enabled: true });
    expect(state.enabled).toBe(true);
    expect(state.items).toEqual([]);

    // voiceSync 缓存中的最近 3 条旧事件 e4..e6 不得在重新启用后重播
    for (const eventId of ["e4", "e5", "e6"]) {
      state = applyActivityEvent(state, activity(eventId), {
        nowMs: 20_000,
        durationSec: 4,
      });
    }
    expect(state.items).toEqual([]);

    const fresh = applyActivityEvent(state, activity("e7"), {
      nowMs: 20_500,
      durationSec: 4,
    });
    expect(fresh.items.map((item) => item.eventId)).toEqual(["e7"]);
  });

  it("同步中与失效快照立即清空旧动态条并拒绝入队，不产生虚假进出提示", () => {
    let state = readyFeed();
    state = applyActivityEvent(state, activity("e1"), { nowMs: 1000 });
    expect(state.items).toHaveLength(1);

    for (const syncState of ["syncing", "invalidated"] as const) {
      const paused = syncActivityFeed(
        state,
        { ...snapshot, revision: 2, syncState },
        { enabled: true },
      );
      expect(paused.items).toEqual([]);
      expect(paused.syncState).toBe(syncState);

      const ignored = applyActivityEvent(paused, activity("new-1"), { nowMs: 1100 });
      expect(ignored.items).toEqual([]);
    }

    const resumed = syncActivityFeed(
      syncActivityFeed(initialActivityFeedState, snapshot),
      { ...snapshot, revision: 3, syncState: "syncing" },
      { enabled: true },
    );
    const readyAgain = syncActivityFeed(
      resumed,
      { ...snapshot, revision: 4, syncState: "ready" },
      { enabled: true },
    );
    expect(readyAgain.items).toEqual([]);
    const afterReady = applyActivityEvent(readyAgain, activity("e9"), { nowMs: 2000 });
    expect(afterReady.items.map((item) => item.eventId)).toEqual(["e9"]);
  });

  it("sessionId 或数据源变化立即清空旧动态条并忽略非当前会话事件", () => {
    let state = readyFeed();
    state = applyActivityEvent(state, activity("e1"), { nowMs: 1000 });
    expect(state.items).toHaveLength(1);

    const nextSession: VoiceSnapshot = {
      ...snapshot,
      sessionId: "200",
      revision: 5,
      syncState: "ready",
      source: "mock",
    };
    const switched = syncActivityFeed(state, nextSession, { enabled: true });
    expect(switched.items).toEqual([]);
    expect(switched.sessionId).toBe("200");

    const stale = applyActivityEvent(
      switched,
      activity("stale-1", { sessionId: "100" }),
      { nowMs: 1200 },
    );
    expect(stale.items).toEqual([]);

    const current = applyActivityEvent(switched, activity("current-1", { sessionId: "200" }), {
      nowMs: 1300,
    });
    expect(current.items.map((item) => item.eventId)).toEqual(["current-1"]);

    const invalidSource = applyActivityEvent(
      current,
      activity("bad-source", { sessionId: "200", source: "ts6" }),
      { nowMs: 1400 },
    );
    expect(invalidSource.items.map((item) => item.eventId)).toEqual(["current-1"]);

    const sourceChanged = syncActivityFeed(
      current,
      { ...nextSession, source: "ts6", revision: 6 },
      { enabled: true },
    );
    expect(sourceChanged.items).toEqual([]);
  });

  it("昵称在入队前经 sanitizeDisplayText 清理控制字符与双向文本欺骗字符", () => {
    let state = readyFeed();
    state = applyActivityEvent(
      state,
      activity("evil", { nickname: " \u0000\u202EAlice\u202C\u0007 " }),
      { nowMs: 1000 },
    );
    expect(state.items[0].nickname).toBe("Alice");
  });
});

describe("resolveActivityFeedDirection 自动上下展开方向", () => {
  it("默认位于成员列表上方", () => {
    expect(resolveActivityFeedDirection({ requiredHeightPx: 75 })).toBe("above");
    expect(
      resolveActivityFeedDirection({ logicalY: 200, requiredHeightPx: 75 }),
    ).toBe("above");
    expect(
      resolveActivityFeedDirection({
        logicalY: 84,
        requiredHeightPx: 75,
      }),
    ).toBe("above");
    expect(
      resolveActivityFeedDirection({
        availableTopPx: 200,
        availableBottomPx: 600,
        requiredHeightPx: 75,
      }),
    ).toBe("above");
  });

  it("上边缘空间不足时翻转为向下展开", () => {
    expect(
      resolveActivityFeedDirection({ logicalY: 24, requiredHeightPx: 75 }),
    ).toBe("below");
    expect(
      resolveActivityFeedDirection({ logicalY: 83, requiredHeightPx: 75 }),
    ).toBe("below");
    expect(
      resolveActivityFeedDirection({ availableTopPx: 40, requiredHeightPx: 75 }),
    ).toBe("below");
    expect(
      resolveActivityFeedDirection({ logicalY: 10, requiredHeightPx: 0 }),
    ).toBe("below");
  });

  it("150% 缩放与真实上下剩余空间共同决定展开方向", () => {
    // 3 条动态条基础高度 76px，150% 缩放后 114px；阈值 84px 缩放后 126px。
    expect(
      resolveActivityFeedDirection({
        logicalY: 100,
        availableTopPx: 100,
        availableBottomPx: 693,
        requiredHeightPx: 114,
        topThresholdPx: 126,
      }),
    ).toBe("below");
    expect(
      resolveActivityFeedDirection({
        logicalY: 110,
        availableTopPx: 110,
        availableBottomPx: 23,
        requiredHeightPx: 114,
        topThresholdPx: 126,
      }),
    ).toBe("above");
    expect(
      resolveActivityFeedDirection({
        logicalY: 600,
        availableTopPx: 600,
        availableBottomPx: 193,
        requiredHeightPx: 114,
        topThresholdPx: 126,
      }),
    ).toBe("above");
  });

  it("上下空间都不足时向剩余空间更大的一侧展开", () => {
    expect(
      resolveActivityFeedDirection({
        availableTopPx: 60,
        availableBottomPx: 40,
        requiredHeightPx: 75,
      }),
    ).toBe("above");
    expect(
      resolveActivityFeedDirection({
        availableTopPx: 40,
        availableBottomPx: 60,
        requiredHeightPx: 75,
      }),
    ).toBe("below");
    expect(
      resolveActivityFeedDirection({
        logicalY: 20,
        availableBottomPx: 10,
        requiredHeightPx: 75,
      }),
    ).toBe("above");
  });
});
