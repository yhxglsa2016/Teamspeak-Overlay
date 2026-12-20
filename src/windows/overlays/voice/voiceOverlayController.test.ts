import { describe, expect, it, vi } from "vitest";
import type {
  ChannelActivityEvent,
  ChannelMember,
  VoiceDeltaEvent,
  VoiceSnapshot,
} from "../../../types/voice";
import { createOverflowBadgeModel } from "./components/overflowBadgeModel";
import {
  VoiceOverlayController,
  type VoiceOverlaySettings,
  type VoiceOverlayViewState,
} from "./voiceOverlayController";
import { voiceEvents, type VoiceTransport } from "./voiceSync";

function makeMember(id: string, overrides: Partial<ChannelMember> = {}): ChannelMember {
  return {
    id,
    nickname: id,
    isSelf: false,
    talkStatus: "silent",
    inputMuted: false,
    outputMuted: false,
    inputHardwareDisabled: false,
    away: false,
    isRecording: false,
    prioritySpeaker: false,
    talkStartedAtMs: null,
    lastTalkEndedAtMs: null,
    avatarHash: null,
    avatarUrl: null,
    ...overrides,
  };
}

function makeSnapshot(
  members: ChannelMember[],
  overrides: Partial<VoiceSnapshot> = {},
): VoiceSnapshot {
  return {
    sessionId: "1",
    source: "mock",
    connectionId: "1",
    selfClientId: "1001",
    syncState: "ready",
    revision: 1,
    serverName: "Mock",
    channelId: "101",
    channelName: "Mock 频道",
    members,
    updatedAtMs: 0,
    ...overrides,
  };
}

function makeActivity(
  eventId: string,
  sessionId: string,
  overrides: Partial<ChannelActivityEvent> = {},
): ChannelActivityEvent {
  return {
    eventId,
    sessionId,
    source: "mock",
    kind: "join",
    memberId: "mock:1:1002",
    nickname: "Member",
    reason: "entered",
    timestampMs: 0,
    ...overrides,
  };
}

function createTransport(initialSnapshot: VoiceSnapshot) {
  const handlers = new Map<string, (payload: unknown) => void>();
  let currentSnapshot = initialSnapshot;
  let currentSequence = 0;
  const transport: VoiceTransport = {
    async listen(name, handler) {
      handlers.set(name, (payload: unknown) =>
        (handler as unknown as (value: unknown) => void)(payload),
      );
      return () => {
        handlers.delete(name);
      };
    },
    async getSnapshot() {
      return {
        snapshot: JSON.parse(JSON.stringify(currentSnapshot)) as VoiceSnapshot,
        sequence: currentSequence,
      };
    },
  };
  return {
    transport,
    setSnapshot(snapshot: VoiceSnapshot, sequence = 0) {
      currentSnapshot = snapshot;
      currentSequence = sequence;
    },
    emit(name: string, payload: unknown) {
      const handler = handlers.get(name);
      if (!handler) throw new Error(`未注册事件监听: ${name}`);
      handler(payload);
    },
    hasListener(name: string) {
      return handlers.has(name);
    },
  };
}

function createFakeClock(startMs: number) {
  let current = startMs;
  let nextId = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  let scheduledCount = 0;
  let clearedCount = 0;

  const setTimeoutFn = (callback: () => void, delayMs: number) => {
    const id = nextId;
    nextId += 1;
    timers.set(id, { at: current + Math.max(0, delayMs), callback });
    scheduledCount += 1;
    return id;
  };
  const clearTimeoutFn = (handle: unknown) => {
    const id = handle as number;
    if (timers.delete(id)) clearedCount += 1;
  };
  const advanceTo = (target: number) => {
    for (;;) {
      let foundId: number | null = null;
      let found: { at: number; callback: () => void } | null = null;
      for (const [id, timer] of timers) {
        if (
          timer.at <= target &&
          (found === null ||
            timer.at < found.at ||
            (timer.at === found.at && (foundId === null || id < foundId)))
        ) {
          foundId = id;
          found = timer;
        }
      }
      if (foundId === null || found === null) break;
      timers.delete(foundId);
      if (found.at > current) current = found.at;
      found.callback();
    }
    if (target > current) current = target;
  };

  return {
    now: () => current,
    setTimeout: setTimeoutFn,
    clearTimeout: clearTimeoutFn,
    advance(ms: number) {
      advanceTo(current + ms);
    },
    advanceTo,
    setNow(ms: number) {
      current = ms;
    },
    pendingAt() {
      return [...timers.values()].map((timer) => timer.at).sort((a, b) => a - b);
    },
    pendingCount() {
      return timers.size;
    },
    get scheduledCount() {
      return scheduledCount;
    },
    get clearedCount() {
      return clearedCount;
    },
  };
}

function createHarness(
  initialSnapshot: VoiceSnapshot,
  options: { startMs?: number; settings?: Partial<VoiceOverlaySettings> } = {},
) {
  const clock = createFakeClock(options.startMs ?? 1000);
  const net = createTransport(initialSnapshot);
  const states: VoiceOverlayViewState[] = [];
  const errors: unknown[] = [];
  const controller = new VoiceOverlayController({
    transport: net.transport,
    settings: {
      maxVisibleUsers: 8,
      activityFeedEnabled: true,
      activityFeedDurationSec: 4,
      logicalY: 200,
      actuallyVisible: true,
      ...options.settings,
    },
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    onState: (state) => states.push(state),
    onError: (error) => errors.push(error),
  });
  const latest = (): VoiceOverlayViewState => {
    const state = states.at(-1);
    if (!state) throw new Error("尚未发布视图状态");
    return state;
  };
  const deltaEmitter = (snapshot: VoiceSnapshot) => {
    let sequence = 1;
    return (
      delta: Omit<VoiceDeltaEvent, "sessionId" | "revision" | "sequence">,
    ) => {
      net.emit(voiceEvents.delta, {
        ...delta,
        sessionId: snapshot.sessionId,
        revision: snapshot.revision,
        sequence,
      });
      sequence += 1;
    };
  };
  return { clock, net, controller, states, errors, latest, deltaEmitter };
}

function assertSingleSlotReplacement(
  before: VoiceOverlayViewState["slots"],
  after: VoiceOverlayViewState["slots"],
  newMemberId: string,
): void {
  const beforeMap = new Map(before.map((seat) => [seat.member.id, seat.slotIndex]));
  const afterMap = new Map(after.map((seat) => [seat.member.id, seat.slotIndex]));
  expect(after).toHaveLength(before.length);
  const retained = [...beforeMap.keys()].filter((id) => afterMap.has(id));
  expect(retained).toHaveLength(before.length - 1);
  for (const id of retained) {
    expect(afterMap.get(id)).toBe(beforeMap.get(id));
  }
  const removed = [...beforeMap.keys()].filter((id) => !afterMap.has(id));
  expect(removed).toHaveLength(1);
  const added = [...afterMap.keys()].filter((id) => !beforeMap.has(id));
  expect(added).toEqual([newMemberId]);
  expect(afterMap.get(newMemberId)).toBe(beforeMap.get(removed[0]));
}

describe("voiceOverlayController 动态条与单次到期计时器", () => {
  it("监听三路语音事件并驱动动态条到期更新", async () => {
    const harness = createHarness(makeSnapshot([makeMember("m1", { nickname: "Alice" })]));
    await harness.controller.start();
    expect(harness.net.hasListener(voiceEvents.snapshot)).toBe(true);
    expect(harness.net.hasListener(voiceEvents.delta)).toBe(true);
    expect(harness.net.hasListener(voiceEvents.activity)).toBe(true);
    expect(harness.latest().slots).toHaveLength(1);
    expect(harness.latest().activityItems).toEqual([]);
    expect(harness.clock.pendingCount()).toBe(0);

    harness.net.emit(
      voiceEvents.activity,
      makeActivity("e1", "1", { nickname: "\u0000\u202EAlice" }),
    );
    const withActivity = harness.latest();
    expect(withActivity.activityItems).toHaveLength(1);
    expect(withActivity.activityItems[0].nickname).toBe("Alice");
    expect(withActivity.nextActivityExpiryAtMs).toBe(5000);
    expect(withActivity.nextTimerAtMs).toBe(5000);
    expect(harness.clock.pendingAt()).toEqual([5000]);

    harness.clock.advanceTo(4999);
    expect(harness.latest().activityItems).toHaveLength(1);
    expect(harness.clock.pendingAt()).toEqual([5000]);

    harness.clock.advanceTo(5000);
    expect(harness.latest().activityItems).toEqual([]);
    expect(harness.latest().nextActivityExpiryAtMs).toBeNull();
    expect(harness.clock.pendingCount()).toBe(0);
    harness.controller.dispose();
  });

  it("动态条停留秒数可配置为 10 秒并在到期时移除", async () => {
    const harness = createHarness(makeSnapshot([makeMember("m1")]), {
      settings: { activityFeedDurationSec: 10 },
    });
    await harness.controller.start();
    harness.net.emit(voiceEvents.activity, makeActivity("e1", "1"));
    expect(harness.latest().activityItems[0].expiresAtMs).toBe(11_000);
    harness.clock.advanceTo(10_999);
    expect(harness.latest().activityItems).toHaveLength(1);
    harness.clock.advanceTo(11_000);
    expect(harness.latest().activityItems).toEqual([]);
    harness.controller.dispose();
  });

  it("无新语音事件时单次计时器精确推进 250ms / 1500ms / 15s 边界", async () => {
    const snapshot = makeSnapshot([
      makeMember("m1", { talkStatus: "talking", talkStartedAtMs: 1000 }),
    ]);
    const harness = createHarness(snapshot, { startMs: 2000 });
    await harness.controller.start();
    expect(harness.latest().slots[0].visualTalkStatus).toBe("talking");
    expect(harness.clock.pendingCount()).toBe(0);
    const emitDelta = harness.deltaEmitter(snapshot);

    emitDelta({
      kind: "talk_changed",
      memberId: "m1",
      patch: {
        talkStatus: "silent",
        talkStartedAtMs: null,
        lastTalkEndedAtMs: 2000,
      },
      timestampMs: 2000,
    });
    expect(harness.latest().slots[0].visualTalkStatus).toBe("talking");
    expect(harness.latest().nextRecomputeAtMs).toBe(2250);
    expect(harness.latest().nextTimerAtMs).toBe(2250);
    expect(harness.clock.pendingAt()).toEqual([2250]);
    expect(harness.states).toHaveLength(2);

    harness.clock.advanceTo(2250);
    expect(harness.latest().nowMs).toBe(2250);
    expect(harness.latest().slots[0].visualTalkStatus).toBe("silent");
    expect(harness.latest().nextRecomputeAtMs).toBe(3500);
    expect(harness.clock.pendingAt()).toEqual([3500]);
    expect(harness.states).toHaveLength(3);

    harness.clock.advanceTo(3500);
    expect(harness.latest().nowMs).toBe(3500);
    expect(harness.latest().nextRecomputeAtMs).toBe(17_000);
    expect(harness.clock.pendingAt()).toEqual([17_000]);
    expect(harness.states).toHaveLength(4);

    harness.clock.advanceTo(16_999);
    expect(harness.latest().nowMs).toBe(3500);
    expect(harness.states).toHaveLength(4);

    harness.clock.advanceTo(17_000);
    expect(harness.latest().nowMs).toBe(17_000);
    expect(harness.latest().nextRecomputeAtMs).toBeNull();
    expect(harness.clock.pendingCount()).toBe(0);
    expect(harness.states).toHaveLength(5);
    harness.controller.dispose();
  });

  it("单次计时器取席位边界与动态条到期时刻的较早值", async () => {
    const snapshot = makeSnapshot([
      makeMember("m1", { talkStatus: "talking", talkStartedAtMs: 2000 }),
    ]);
    const harness = createHarness(snapshot, { startMs: 3000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);
    emitDelta({
      kind: "talk_changed",
      memberId: "m1",
      patch: {
        talkStatus: "silent",
        talkStartedAtMs: null,
        lastTalkEndedAtMs: 3000,
      },
      timestampMs: 3000,
    });
    harness.net.emit(voiceEvents.activity, makeActivity("e1", "1"));
    expect(harness.latest().nextRecomputeAtMs).toBe(3250);
    expect(harness.latest().nextActivityExpiryAtMs).toBe(7000);
    expect(harness.latest().nextTimerAtMs).toBe(3250);
    expect(harness.clock.pendingAt()).toEqual([3250]);

    harness.clock.advanceTo(3250);
    expect(harness.latest().nextRecomputeAtMs).toBe(4500);
    expect(harness.latest().nextTimerAtMs).toBe(4500);
    expect(harness.clock.pendingAt()).toEqual([4500]);

    harness.clock.advanceTo(4500);
    expect(harness.latest().nextRecomputeAtMs).toBe(18_000);
    expect(harness.latest().nextTimerAtMs).toBe(7000);
    expect(harness.clock.pendingAt()).toEqual([7000]);

    harness.clock.advanceTo(7000);
    expect(harness.latest().activityItems).toEqual([]);
    expect(harness.latest().nextActivityExpiryAtMs).toBeNull();
    expect(harness.clock.pendingAt()).toEqual([18_000]);
    harness.controller.dispose();
  });

  it("关闭动态条期间消费事件，20 秒后重新启用不重播 e4..e6 且新事件 e7 正常显示", async () => {
    const harness = createHarness(makeSnapshot([makeMember("m1")]), {
      startMs: 1000,
    });
    await harness.controller.start();
    harness.controller.setOverlayState({ activityFeedEnabled: false });
    expect(harness.latest().activityItems).toEqual([]);

    for (let index = 1; index <= 6; index += 1) {
      const at = 1000 + index * 400;
      harness.clock.advanceTo(at);
      harness.net.emit(
        voiceEvents.activity,
        makeActivity(`e${index}`, "1", { nickname: `Member-${index}` }),
      );
      expect(harness.latest().activityItems).toEqual([]);
    }

    harness.clock.advanceTo(21_000);
    harness.controller.setOverlayState({ activityFeedEnabled: true });
    expect(harness.latest().activityItems).toEqual([]);

    harness.clock.advanceTo(21_500);
    harness.net.emit(
      voiceEvents.activity,
      makeActivity("e7", "1", { nickname: "Newcomer" }),
    );
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "e7",
    ]);
    harness.controller.dispose();
  });

  it.each([
    { logicalY: 83, direction: "below" },
    { logicalY: 84, direction: "above" },
  ])("成员锚点为 $logicalY 时切换锁定保持动态条向 $direction 展开", async ({ logicalY, direction }) => {
    const harness = createHarness(makeSnapshot([makeMember("m1")]), {
      startMs: 1000,
      settings: { logicalY, workAreaLogicalHeight: 1000, locked: true },
    });
    await harness.controller.start();
    harness.net.emit(voiceEvents.activity, makeActivity("join", "1"));
    for (const locked of [true, false, true]) {
      harness.controller.setOverlayState({ locked });
      expect(harness.latest().activityDirection).toBe(direction);
      expect(harness.latest().activityItems.map(({ eventId }) => eventId)).toEqual(["join"]);
    }
    harness.controller.dispose();
  });

  it("150% 缩放与真实上下剩余空间准确选择动态条展开方向", async () => {
    const members = Array.from({ length: 5 }, (_, index) =>
      makeMember(`m${index + 1}`, { nickname: `User ${index + 1}` }),
    );

    const nearTop = createHarness(makeSnapshot(members), {
      startMs: 1000,
      settings: {
        logicalY: 100,
        workAreaLogicalHeight: 1000,
        scale: 1.5,
      },
    });
    await nearTop.controller.start();
    for (let index = 1; index <= 3; index += 1) {
      nearTop.net.emit(
        voiceEvents.activity,
        makeActivity(`top-${index}`, "1"),
      );
    }
    expect(nearTop.latest().activityDirection).toBe("below");
    nearTop.controller.dispose();

    const nearBottom = createHarness(makeSnapshot(members), {
      startMs: 1000,
      settings: {
        logicalY: 110,
        workAreaLogicalHeight: 340,
        scale: 1.5,
      },
    });
    await nearBottom.controller.start();
    for (let index = 1; index <= 3; index += 1) {
      nearBottom.net.emit(
        voiceEvents.activity,
        makeActivity(`bottom-${index}`, "1"),
      );
    }
    expect(nearBottom.latest().activityDirection).toBe("above");
    nearBottom.controller.dispose();

    const midScreen = createHarness(makeSnapshot(members), {
      startMs: 1000,
      settings: {
        logicalY: 600,
        workAreaLogicalHeight: 1000,
        scale: 1.5,
      },
    });
    await midScreen.controller.start();
    for (let index = 1; index <= 3; index += 1) {
      midScreen.net.emit(
        voiceEvents.activity,
        makeActivity(`mid-${index}`, "1"),
      );
    }
    expect(midScreen.latest().activityDirection).toBe("above");
    midScreen.controller.dispose();
  });
});

describe("voiceOverlayController 隐藏暂停与恢复最新状态", () => {
  it("隐藏时清除计时器并停止渲染刷新，重新可见后立即按当前时间重算", async () => {
    const snapshot = makeSnapshot([
      makeMember("m1", { nickname: "Alice", talkStatus: "talking", talkStartedAtMs: 2000 }),
    ]);
    const harness = createHarness(snapshot, { startMs: 3000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);

    emitDelta({
      kind: "talk_changed",
      memberId: "m1",
      patch: {
        talkStatus: "silent",
        talkStartedAtMs: null,
        lastTalkEndedAtMs: 3000,
      },
      timestampMs: 3000,
    });
    harness.net.emit(voiceEvents.activity, makeActivity("e1", "1"));
    expect(harness.clock.pendingAt()).toEqual([3250]);
    const statesBeforeHide = harness.states.length;

    harness.controller.setOverlayState({ actuallyVisible: false });
    expect(harness.clock.pendingCount()).toBe(0);
    expect(harness.clock.clearedCount).toBeGreaterThan(0);
    expect(harness.latest().paused).toBe(true);
    const statesAfterHide = harness.states.length;
    expect(statesAfterHide).toBe(statesBeforeHide + 1);

    harness.clock.setNow(4000);
    emitDelta({
      kind: "member_updated",
      memberId: "m1",
      patch: { nickname: "Bob" },
      timestampMs: 4000,
    });
    harness.net.emit(
      voiceEvents.activity,
      makeActivity("e2", "1", { memberId: "m2", nickname: "Charlie" }),
    );
    harness.clock.setNow(8000);
    expect(harness.states).toHaveLength(statesAfterHide);
    expect(harness.clock.pendingCount()).toBe(0);

    harness.controller.setOverlayState({ actuallyVisible: true });
    expect(harness.states).toHaveLength(statesAfterHide + 1);
    const resumed = harness.latest();
    expect(resumed.paused).toBe(false);
    expect(resumed.nowMs).toBe(8000);
    expect(resumed.slots[0].member.nickname).toBe("Bob");
    expect(resumed.slots[0].visualTalkStatus).toBe("silent");
    expect(resumed.activityItems).toEqual([]);
    expect(resumed.nextTimerAtMs).toBe(18_000);
    expect(harness.clock.pendingAt()).toEqual([18_000]);
    harness.controller.dispose();
  });

  it("初始隐藏时不发布渲染状态，语音状态仍在底层持续保留", async () => {
    const snapshot = makeSnapshot([makeMember("m1", { nickname: "Alice" })]);
    const harness = createHarness(snapshot, {
      startMs: 1000,
      settings: { actuallyVisible: false },
    });
    await harness.controller.start();
    expect(harness.states).toHaveLength(0);
    const emitDelta = harness.deltaEmitter(snapshot);
    emitDelta({
      kind: "member_updated",
      memberId: "m1",
      patch: { nickname: "Bob" },
      timestampMs: 1000,
    });
    expect(harness.states).toHaveLength(0);
    expect(harness.clock.pendingCount()).toBe(0);

    harness.controller.setOverlayState({ actuallyVisible: true });
    expect(harness.states).toHaveLength(1);
    expect(harness.latest().slots[0].member.nickname).toBe("Bob");
    harness.controller.dispose();
  });
});

describe("voiceOverlayController 会话清理与 A01", () => {
  it("同步期、会话切换与重置清空旧成员和动态条且不产生虚假进出提示", async () => {
    const harness = createHarness(
      makeSnapshot([makeMember("m1", { nickname: "Alice" }), makeMember("m2", { nickname: "Bob" })], {
        sessionId: "1",
        revision: 1,
      }),
    );
    await harness.controller.start();
    harness.net.emit(voiceEvents.activity, makeActivity("e1", "1", { nickname: "Alice" }));
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(["m1", "m2"]);
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual(["e1"]);

    // 会话重置进入同步期：立即清空旧成员与动态条
    harness.net.emit(
      voiceEvents.snapshot,
      makeSnapshot([], { sessionId: "2", revision: 2, syncState: "syncing" }),
    );
    expect(harness.latest().ready).toBe(false);
    expect(harness.latest().syncState).toBe("syncing");
    expect(harness.latest().slots).toEqual([]);
    expect(harness.latest().activityItems).toEqual([]);

    // 同步期到达的进出事件不会产生虚假动态条
    const statesInSync = harness.states.length;
    harness.net.emit(voiceEvents.activity, makeActivity("sync-1", "2"));
    expect(harness.states).toHaveLength(statesInSync);
    expect(harness.latest().activityItems).toEqual([]);

    // 新会话就绪：展示新成员但不带任何旧动态条
    harness.net.emit(
      voiceEvents.snapshot,
      makeSnapshot([makeMember("m3", { nickname: "Cinder" }), makeMember("m4", { nickname: "Dusk" })], {
        sessionId: "2",
        revision: 3,
        syncState: "ready",
      }),
    );
    expect(harness.latest().ready).toBe(true);
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(["m3", "m4"]);
    expect(harness.latest().activityItems).toEqual([]);

    harness.net.emit(voiceEvents.activity, makeActivity("e2", "2", { nickname: "Cinder" }));
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual(["e2"]);

    // Mock 重置/切换源导致 sessionId 再次递增：旧动态条立即清空
    harness.net.emit(
      voiceEvents.snapshot,
      makeSnapshot([makeMember("m5", { nickname: "Echo" })], {
        sessionId: "3",
        revision: 4,
        syncState: "ready",
      }),
    );
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(["m5"]);
    expect(harness.latest().activityItems).toEqual([]);

    const statesAfterReset = harness.states.length;
    harness.net.emit(voiceEvents.activity, makeActivity("stale", "2", { nickname: "Cinder" }));
    expect(harness.states).toHaveLength(statesAfterReset);
    expect(harness.latest().activityItems).toEqual([]);

    // 失效快照同样清空席位与动态条
    harness.net.emit(
      voiceEvents.snapshot,
      makeSnapshot([], { sessionId: "4", revision: 5, syncState: "invalidated" }),
    );
    expect(harness.latest().ready).toBe(false);
    expect(harness.latest().slots).toEqual([]);
    expect(harness.latest().activityItems).toEqual([]);
    harness.controller.dispose();
  });

  it("sequence 断层触发重同步时清空旧动态条且不残留提示", async () => {
    const snapshot = makeSnapshot([makeMember("m1", { nickname: "Alice" })], {
      sessionId: "1",
      revision: 1,
    });
    const harness = createHarness(snapshot, { startMs: 1000 });
    await harness.controller.start();

    harness.net.emit(voiceEvents.activity, makeActivity("e1", "1", { nickname: "Alice" }));
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual(["e1"]);

    // 预置恢复后的快照序号，模拟断层后重拉最新快照
    const recoveredSnapshot = makeSnapshot([makeMember("m1", { nickname: "Bob" })], {
      sessionId: "1",
      revision: 1,
    });
    harness.net.setSnapshot(recoveredSnapshot, 5);
    // 直接推送序号 5 的增量，触发 subscribeVoice 断序恢复
    harness.net.emit(voiceEvents.delta, {
      sessionId: snapshot.sessionId,
      revision: snapshot.revision,
      sequence: 5,
      kind: "member_updated",
      memberId: "m1",
      patch: { nickname: "Bob" },
      timestampMs: 1000,
    });

    await vi.waitFor(() => {
      expect(harness.latest().slots[0].member.nickname).toBe("Bob");
    });
    expect(harness.latest().activityItems).toEqual([]);

    // 恢复后的新事件仍可正常入队
    harness.net.emit(
      voiceEvents.activity,
      makeActivity("e2", "1", { kind: "leave", nickname: "Bob" }),
    );
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual(["e2"]);
    harness.controller.dispose();
  });
});

describe("voiceOverlayController 端到端剧本回放", () => {
  it("已确认耳语在停止后 250ms 缓冲保持耳语色而非回落为普通发言", async () => {
    const snapshot = makeSnapshot([makeMember("m1", { nickname: "Alice" })], {
      sessionId: "30",
    });
    const harness = createHarness(snapshot, { startMs: 10_000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);

    emitDelta({
      kind: "talk_changed",
      memberId: "m1",
      patch: { talkStatus: "whispering", talkStartedAtMs: 10_000 },
      timestampMs: 10_000,
    });
    expect(harness.latest().slots[0].visualTalkStatus).toBe("whispering");

    // 探针同成员次序：约 70ms 后普通开始被后端确认耳语锁存吸收，约 28ms 后停止。
    harness.clock.advanceTo(10_098);
    emitDelta({
      kind: "talk_changed",
      memberId: "m1",
      patch: {
        talkStatus: "silent",
        talkStartedAtMs: null,
        lastTalkEndedAtMs: 10_098,
      },
      timestampMs: 10_098,
    });
    expect(harness.latest().slots[0].visualTalkStatus).toBe("whispering");

    harness.clock.advanceTo(10_347);
    expect(harness.latest().slots[0].visualTalkStatus).toBe("whispering");
    harness.clock.advanceTo(10_348);
    expect(harness.latest().slots[0].visualTalkStatus).toBe("silent");
    harness.controller.dispose();
  });

  it("S01 12 人频道快速轮流插话：每次仅替换最低优先级沉默行并保持 250ms 结束缓冲", async () => {
    const ids = Array.from({ length: 12 }, (_, index) => `m${String(index + 1).padStart(2, "0")}`);
    const members = ids.map((id, index) =>
      makeMember(id, { nickname: `User ${id}`, isSelf: index === 0 }),
    );
    const snapshot = makeSnapshot(members, { sessionId: "10", revision: 1 });
    const harness = createHarness(snapshot, { startMs: 10_000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);
    expect(harness.latest().slots).toHaveLength(8);
    expect(harness.latest().hiddenCount).toBe(4);

    for (const id of ["m09", "m10", "m11", "m12"]) {
      harness.clock.advance(100);
      const beforeSlots = harness.latest().slots;
      emitDelta({
        kind: "talk_changed",
        memberId: id,
        patch: { talkStatus: "talking", talkStartedAtMs: harness.clock.now() },
        timestampMs: harness.clock.now(),
      });
      const afterStart = harness.latest();
      expect(afterStart.slots).toHaveLength(8);
      expect(afterStart.hiddenCount).toBe(4);
      expect(afterStart.hiddenTalkingCount).toBe(0);
      assertSingleSlotReplacement(beforeSlots, afterStart.slots, id);
      expect(afterStart.slots.find((seat) => seat.member.id === id)?.visualTalkStatus).toBe(
        "talking",
      );

      harness.clock.advance(100);
      emitDelta({
        kind: "talk_changed",
        memberId: id,
        patch: {
          talkStatus: "silent",
          talkStartedAtMs: null,
          lastTalkEndedAtMs: harness.clock.now(),
        },
        timestampMs: harness.clock.now(),
      });
      // 250ms 视觉高亮缓冲内仍显示为发言中
      expect(
        harness.latest().slots.find((seat) => seat.member.id === id)?.visualTalkStatus,
      ).toBe("talking");

      harness.clock.advance(250);
      const afterBuffer = harness.latest();
      expect(
        afterBuffer.slots.find((seat) => seat.member.id === id)?.visualTalkStatus,
      ).toBe("silent");
      // 1500ms 短期保护内仍保留席位
      expect(afterBuffer.slots.some((seat) => seat.member.id === id)).toBe(true);
      expect(afterBuffer.slots).toHaveLength(8);
    }
    expect(harness.clock.pendingCount()).toBeLessThanOrEqual(1);
    harness.controller.dispose();
  });

  it("S02 10 人同时发言与满席 prioritySpeaker 插话：+4 人 · 2 说话中且其余 7 行不动", async () => {
    const ids = Array.from({ length: 12 }, (_, index) => `m${String(index + 1).padStart(2, "0")}`);
    const members = ids.map((id, index) =>
      makeMember(id, { nickname: `User ${id}`, isSelf: index === 0 }),
    );
    const snapshot = makeSnapshot(members, { sessionId: "20", revision: 1 });
    const harness = createHarness(snapshot, { startMs: 20_000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);

    const startTalk = (memberId: string) => {
      harness.clock.advance(10);
      emitDelta({
        kind: "talk_changed",
        memberId,
        patch: { talkStatus: "talking", talkStartedAtMs: harness.clock.now() },
        timestampMs: harness.clock.now(),
      });
    };

    // Mock S02 剧本：m03..m10 同时发言（8 人），m11 发言，m12 设为优先发言者后发言
    for (const id of ["m03", "m04", "m05", "m06", "m07", "m08", "m09", "m10"]) {
      startTalk(id);
    }
    expect(harness.latest().slots.map((seat) => seat.member.id).sort()).toEqual([
      "m03",
      "m04",
      "m05",
      "m06",
      "m07",
      "m08",
      "m09",
      "m10",
    ]);
    expect(harness.latest().hiddenCount).toBe(4);
    expect(harness.latest().hiddenTalkingCount).toBe(0);

    const beforeNinth = harness.latest().slots.map((seat) => seat.member.id);
    startTalk("m11");
    expect(harness.latest().hiddenCount).toBe(4);
    expect(harness.latest().hiddenTalkingCount).toBe(1);
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(beforeNinth);

    emitDelta({
      kind: "member_updated",
      memberId: "m12",
      patch: { prioritySpeaker: true },
      timestampMs: harness.clock.now(),
    });
    const beforePriorityTalk = harness.latest().slots;
    expect(harness.latest().hiddenTalkingCount).toBe(1);

    startTalk("m12");
    const afterPriorityTalk = harness.latest();
    expect(afterPriorityTalk.slots).toHaveLength(8);
    expect(afterPriorityTalk.hiddenCount).toBe(4);
    expect(afterPriorityTalk.hiddenTalkingCount).toBe(2);
    const badge = createOverflowBadgeModel(
      afterPriorityTalk.hiddenCount,
      afterPriorityTalk.hiddenTalkingCount,
    );
    expect(badge.fullText).toBe("+4 人 · 2 说话中");

    const beforeMap = new Map(
      beforePriorityTalk.map((seat) => [seat.member.id, seat.slotIndex]),
    );
    const afterMap = new Map(
      afterPriorityTalk.slots.map((seat) => [seat.member.id, seat.slotIndex]),
    );
    const retained = [...beforeMap.keys()].filter((id) => afterMap.has(id));
    expect(retained).toHaveLength(7);
    for (const id of retained) {
      expect(afterMap.get(id)).toBe(beforeMap.get(id));
    }
    const replacedId = [...beforeMap.keys()].find((id) => !afterMap.has(id));
    expect(replacedId).toBeDefined();
    expect(afterMap.get("m12")).toBe(beforeMap.get(replacedId!));
    harness.controller.dispose();
  });

  it("S03 人数反复跨越 N 阈值：行位稳定、动态条按 3 条上限淘汰并到期清空", async () => {
    const coreIds = ["m01", "m02", "m03", "m04", "m05", "m06", "m07", "m08"];
    const members = coreIds.map((id, index) =>
      makeMember(id, { nickname: `User ${id}`, isSelf: index === 0 }),
    );
    const snapshot = makeSnapshot(members, { sessionId: "30", revision: 1 });
    const harness = createHarness(snapshot, { startMs: 30_000 });
    await harness.controller.start();
    const emitDelta = harness.deltaEmitter(snapshot);
    const baseSlotIds = harness.latest().slots.map((seat) => seat.member.id);
    expect(baseSlotIds).toEqual(coreIds);

    const guest = makeMember("m09", { nickname: "\u0000Iris" });
    const emitJoin = (member: ChannelMember, eventId: string) => {
      emitDelta({
        kind: "member_joined",
        memberId: member.id,
        member,
        timestampMs: harness.clock.now(),
      });
      harness.net.emit(
        voiceEvents.activity,
        makeActivity(eventId, snapshot.sessionId, {
          kind: "join",
          memberId: member.id,
          nickname: member.nickname,
          timestampMs: harness.clock.now(),
        }),
      );
    };
    const emitLeave = (memberId: string, eventId: string) => {
      emitDelta({
        kind: "member_left",
        memberId,
        timestampMs: harness.clock.now(),
      });
      harness.net.emit(
        voiceEvents.activity,
        makeActivity(eventId, snapshot.sessionId, {
          kind: "leave",
          memberId,
          nickname: "Iris",
          reason: "mock_leave",
          timestampMs: harness.clock.now(),
        }),
      );
    };

    emitJoin(guest, "join-1");
    // 第 6 级沉默成员严格按 nickname/id 补位：Iris 在昵称序上先于 User m08，替换最低优先级所在行。
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual([
      ...baseSlotIds.slice(0, 7),
      "m09",
    ]);
    expect(harness.latest().hiddenCount).toBe(1);
    expect(harness.latest().activityItems.map((item) => item.nickname)).toEqual(["Iris"]);

    harness.clock.advance(200);
    emitLeave("m09", "leave-1");
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(baseSlotIds);
    expect(harness.latest().hiddenCount).toBe(0);
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "join-1",
      "leave-1",
    ]);

    harness.clock.advance(200);
    emitJoin(guest, "join-2");
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "join-1",
      "leave-1",
      "join-2",
    ]);
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual([
      ...baseSlotIds.slice(0, 7),
      "m09",
    ]);
    expect(harness.latest().hiddenCount).toBe(1);

    harness.clock.advance(200);
    emitLeave("m09", "leave-2");
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "leave-1",
      "join-2",
      "leave-2",
    ]);
    expect(harness.latest().hiddenCount).toBe(0);

    const guest2 = makeMember("m10", { nickname: "Juno" });
    harness.clock.advance(200);
    emitJoin(guest2, "join-3");
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "join-2",
      "leave-2",
      "join-3",
    ]);
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual([
      ...baseSlotIds.slice(0, 7),
      "m10",
    ]);
    expect(harness.latest().hiddenCount).toBe(1);

    harness.clock.advance(200);
    emitLeave("m10", "leave-3");
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "leave-2",
      "join-3",
      "leave-3",
    ]);
    expect(harness.latest().slots.map((seat) => seat.member.id)).toEqual(baseSlotIds);
    expect(harness.latest().hiddenCount).toBe(0);
    // 当前最早到期的是 leave-2（30600 + 4000 = 34600）
    expect(harness.clock.pendingAt()).toEqual([34_600]);

    harness.clock.advanceTo(34_600);
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual([
      "join-3",
      "leave-3",
    ]);
    harness.clock.advanceTo(34_800);
    expect(harness.latest().activityItems.map((item) => item.eventId)).toEqual(["leave-3"]);
    harness.clock.advanceTo(35_000);
    expect(harness.latest().activityItems).toEqual([]);
    expect(harness.clock.pendingCount()).toBe(0);
    harness.controller.dispose();
  });
});
