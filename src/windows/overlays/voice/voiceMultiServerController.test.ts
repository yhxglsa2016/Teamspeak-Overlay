import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ChannelMember,
  ConnectionKey,
  VoiceCollectionEvent,
  VoiceCollectionGroup,
  VoiceCollectionLayout,
  VoiceCollectionSnapshot,
} from "../../../types/voice";
import { invoke } from "@tauri-apps/api/core";
import { recordCommittedTalk, type MeasuredCollectionDelta } from "./voicePerf";
import { formatActivityFeedItemText } from "./activityFeed";
import {
  GROUP_GAP_PX,
  GROUP_HEADER_HEIGHT_PX,
  GROUP_HEADER_MEMBER_GAP_PX,
  GROUP_OVERFLOW_RESERVED_HEIGHT_PX,
} from "./multiServerLayout";
import { computeVoiceTopOffsetLogical, EDIT_SURFACE_PADDING_PX } from "./voiceOverlayLayout";
import { VoiceOverlayController, type VoiceOverlayViewState } from "./voiceOverlayController";
import {
  collectionVoiceEvents as events,
  type CollectionActivity,
  type VoiceCollectionTransport,
} from "./voiceCollectionSync";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockResolvedValue(undefined) }));

const disposers: (() => void)[] = [];
afterEach(() => {
  for (const stop of disposers.splice(0)) stop();
});

function key(connectionId: string, source: ConnectionKey["source"] = "ts6"): ConnectionKey {
  return { source, connectionId };
}

function member(id: string, overrides: Partial<ChannelMember> = {}): ChannelMember {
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

function group(
  connectionKey: ConnectionKey,
  members: readonly ChannelMember[],
  options: {
    serverName?: string | null;
    sessionId?: string;
    revision?: string;
    sequence?: string;
    micEvidence?: VoiceCollectionGroup["micEvidence"];
  } = {},
): VoiceCollectionGroup {
  const sessionId = options.sessionId ?? connectionKey.connectionId;
  return {
    key: connectionKey,
    snapshot: {
      source: connectionKey.source,
      connectionId: connectionKey.connectionId,
      sessionId,
      revision: options.revision ?? "1",
      syncState: "ready",
      selfClientId: null,
      serverName:
        options.serverName === undefined ? `服${connectionKey.connectionId}` : options.serverName,
      channelId: "1",
      channelName: null,
      members: [...members],
      updatedAtMs: 0,
    },
    sequence: options.sequence ?? "0",
    micEvidence: options.micEvidence ?? "none",
    reconnecting: false,
  };
}

function placeholderOf(source: VoiceCollectionGroup): VoiceCollectionGroup {
  return {
    ...source,
    reconnecting: true,
    micEvidence: "none",
    snapshot: {
      ...source.snapshot,
      sessionId: `${source.snapshot.sessionId}0`,
      revision: "1",
      syncState: "invalidated",
      members: [],
    },
  };
}

type LayoutOverrides = Omit<Partial<VoiceCollectionLayout>, "multiServer"> & {
  multiServer?: Partial<VoiceCollectionLayout["multiServer"]>;
};

function makeLayout(overrides: LayoutOverrides = {}): VoiceCollectionLayout {
  const multi = overrides.multiServer ?? {};
  return {
    multiServer: {
      enabled: multi.enabled ?? true,
      maxVisibleServers: multi.maxVisibleServers ?? 3,
      maxVisibleUsersPerGroup: multi.maxVisibleUsersPerGroup ?? 5,
      maxVisibleUsersTotal: multi.maxVisibleUsersTotal ?? 12,
    },
    maxVisibleUsers: overrides.maxVisibleUsers ?? 8,
    scale: overrides.scale ?? 1,
    activityFeedEnabled: overrides.activityFeedEnabled ?? true,
    overflowServerCount: overrides.overflowServerCount ?? 0,
    heightPriorityKeys: overrides.heightPriorityKeys ?? [],
  };
}

const viewEpoch = "10";

function version(collectionRevision = "9", epoch = viewEpoch) {
  return { viewEpoch: epoch, collectionRevision };
}

function makeCollection(
  groups: readonly VoiceCollectionGroup[],
  layout: VoiceCollectionLayout,
  collectionRevision = "9",
): VoiceCollectionSnapshot {
  return {
    ...version(collectionRevision),
    groups: [...groups],
    layout,
  };
}

function createNetwork(initial: VoiceCollectionSnapshot) {
  const callbacks = new Map<string, (payload: never) => void>();
  const getCollection = vi.fn<VoiceCollectionTransport["getCollection"]>().mockResolvedValue(initial);
  const getGroup = vi.fn<VoiceCollectionTransport["getGroup"]>();
  const transport: VoiceCollectionTransport = {
    listen: (name, callback) => {
      callbacks.set(name, callback);
      return Promise.resolve(() => {
        callbacks.delete(name);
      });
    },
    getCollection,
    getGroup,
  };
  return {
    transport,
    callbacks,
    getCollection,
    getGroup,
    emit(name: string, payload: unknown) {
      const callback = callbacks.get(name);
      if (!callback) throw new Error(`未注册事件监听: ${name}`);
      callback(payload as never);
    },
  };
}

function createFakeClock(startMs: number) {
  let current = startMs;
  let nextId = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();

  const setTimeoutFn = (callback: () => void, delayMs: number) => {
    const id = nextId;
    nextId += 1;
    timers.set(id, { at: current + Math.max(0, delayMs), callback });
    return id;
  };
  const clearTimeoutFn = (handle: unknown) => {
    timers.delete(handle as number);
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
  };
}

async function createHarness(
  initialGroups: readonly VoiceCollectionGroup[],
  layout: VoiceCollectionLayout = makeLayout(),
  options: { startMs?: number; settings?: Record<string, unknown> } = {},
) {
  const clock = createFakeClock(options.startMs ?? 1000);
  const initial = makeCollection(initialGroups, layout);
  const net = createNetwork(initial);
  const states: VoiceOverlayViewState[] = [];
  const errors: unknown[] = [];
  const controller = new VoiceOverlayController({
    collectionTransport: net.transport,
    settings: {
      actuallyVisible: true,
      logicalY: 200,
      workAreaLogicalHeight: 1040,
      scale: 1,
      activityFeedEnabled: true,
      activityFeedDurationSec: 4,
      maxVisibleUsers: 8,
      ...options.settings,
    },
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    onState: (state) => states.push(state),
    onError: (error) => errors.push(error),
  });
  disposers.push(() => controller.dispose());
  await controller.start();
  const latest = (): VoiceOverlayViewState => {
    const state = states.at(-1);
    if (!state) throw new Error("尚未发布视图状态");
    return state;
  };
  let collectionRevision = "9";
  const emitStructure = (
    nextRevision: string,
    groups: readonly VoiceCollectionGroup[],
    options: {
      addedGroups?: readonly VoiceCollectionGroup[];
      updatedGroups?: readonly VoiceCollectionGroup[];
      layout?: VoiceCollectionLayout;
      epoch?: string;
    } = {},
  ) => {
    const payload: VoiceCollectionEvent = {
      ...version(nextRevision, options.epoch ?? viewEpoch),
      keys: groups.map((entry) => entry.key),
      addedGroups: [...(options.addedGroups ?? [])],
      updatedGroups: [...(options.updatedGroups ?? [])],
      layout: options.layout ?? layout,
    };
    collectionRevision = nextRevision;
    net.emit(events.collection, payload);
  };
  const emitDelta = (
    target: VoiceCollectionGroup,
    sequence: string,
    payload: Partial<MeasuredCollectionDelta> & Pick<MeasuredCollectionDelta, "kind">,
  ) => {
    const delta: MeasuredCollectionDelta = {
      ...version(collectionRevision),
      key: target.key,
      sessionId: target.snapshot.sessionId,
      revision: target.snapshot.revision,
      sequence,
      timestampMs: clock.now(),
      ...payload,
    };
    net.emit(events.delta, delta);
  };
  const emitActivity = (
    target: VoiceCollectionGroup,
    sequence: string,
    options: {
      kind?: CollectionActivity["kind"];
      nickname?: string;
      eventId?: string;
    } = {},
  ) => {
    const activity: CollectionActivity = {
      ...version(collectionRevision),
      key: target.key,
      sessionId: target.snapshot.sessionId,
      revision: target.snapshot.revision,
      sequence,
      eventId: options.eventId ?? `${target.key.source}:${target.key.connectionId}:${sequence}`,
      source: target.key.source,
      kind: options.kind ?? "join",
      memberId: "member",
      nickname: options.nickname ?? `Member-${sequence}`,
      reason: "join",
      timestampMs: clock.now(),
    };
    net.emit(events.activity, activity);
  };
  return {
    clock,
    net,
    controller,
    states,
    errors,
    latest,
    emitStructure,
    emitDelta,
    emitActivity,
    layout,
  };
}

describe("多服分组视图、独立席位与高度降级", () => {
  it("多组同屏渲染标头、同名稳定短编号与各组独立容量，发言不跨组抢位（MS08）", async () => {
    const a = group(key("1"), [
      member("a1", { nickname: "Alice" }),
      member("a2", { nickname: "Bob" }),
      member("a3", { nickname: "Cara" }),
    ], { serverName: "主服" });
    const b = group(key("2"), [
      member("b1", { nickname: "Dan" }),
      member("b2", { nickname: "Eve" }),
      member("b3", { nickname: "Finn" }),
    ], { serverName: "主服" });
    const harness = await createHarness([a, b], makeLayout({
      multiServer: { maxVisibleServers: 3, maxVisibleUsersPerGroup: 2, maxVisibleUsersTotal: 12 },
    }));
    const view = harness.latest();
    expect(view.multiServer).toBe(true);
    expect(view.groups).toHaveLength(2);
    expect(view.groups.map((entry) => entry.label)).toEqual([
      "TS6·主服#1",
      "TS6·主服#2",
    ]);
    expect(view.groups.map((entry) => entry.capacity)).toEqual([2, 2]);
    expect(view.groups.map((entry) => entry.slots.length)).toEqual([2, 2]);
    expect(view.groups.map((entry) => entry.hiddenCount)).toEqual([1, 1]);

    const beforeB = view.groups[1].slots.map((seat) => seat.member.id);
    harness.emitDelta(a, "1", {
      kind: "talk_changed",
      memberId: "a3",
      patch: { talkStatus: "talking", talkStartedAtMs: harness.clock.now() },
    });
    const after = harness.latest();
    expect(after.groups[0].slots.map((seat) => seat.member.id)).toContain("a3");
    expect(after.groups[0].capacity).toBe(2);
    expect(after.groups[0].slots).toHaveLength(2);
    expect(after.groups[1].slots.map((seat) => seat.member.id)).toEqual(beforeB);
    expect(after.groups[1].capacity).toBe(2);
  });

  it("5 组 × 全局 4 人：视图降至 4 组各 1 人并显示 +1 个服务器", async () => {
    const groups = Array.from({ length: 5 }, (_, index) =>
      group(key(String(index + 1)), [member(`m${index + 1}`)]),
    );
    const layout = makeLayout({
      multiServer: {
        maxVisibleServers: 5,
        maxVisibleUsersPerGroup: 5,
        maxVisibleUsersTotal: 4,
      },
      heightPriorityKeys: groups.map((entry) => entry.key),
    });
    const harness = await createHarness(groups, layout);
    const view = harness.latest();
    expect(view.groups).toHaveLength(4);
    expect(view.groups.map((entry) => entry.capacity)).toEqual([1, 1, 1, 1]);
    expect(view.overflowServerCount).toBe(1);
    const offline = placeholderOf(groups[4]);
    harness.emitStructure("10", [...groups.slice(0, 4), offline], {
      updatedGroups: [offline], layout,
    });
    expect(harness.latest().groups.map((entry) => entry.capacity)).toEqual([1, 1, 1, 1]);
    expect(harness.latest().overflowServerCount).toBe(0);
    expect(harness.latest().reserveEmptySummary).toBe(true);
  });

  it("单纯断线占位冻结原容量与其他组行位，普通候选不抢占且高度固定（MS06）", async () => {
    const a = group(key("1"), [
      member("a1"),
      member("a2"),
      member("a3"),
      member("a4"),
    ], { serverName: "主服" });
    const b = group(key("2"), [
      member("b1"),
      member("b2"),
      member("b3"),
    ], { serverName: "副服" });
    const layout = makeLayout({
      multiServer: { maxVisibleServers: 3, maxVisibleUsersPerGroup: 5, maxVisibleUsersTotal: 12 },
    });
    const harness = await createHarness([a, b], layout);
    const before = harness.latest();
    expect(before.groups.map((entry) => entry.capacity)).toEqual([5, 5]);
    const beforeBSlots = before.groups[1].slots.map((seat) => seat.member.id);
    expect(beforeBSlots).toEqual(["b1", "b2", "b3"]);

    const placeholder = placeholderOf(a);
    harness.emitStructure("10", [placeholder, b], {
      updatedGroups: [placeholder],
      layout: { ...layout, heightPriorityKeys: [b.key, a.key] },
    });
    const after = harness.latest();
    expect(after.groups.map((entry) => entry.key.connectionId)).toEqual(["1", "2"]);
    expect(after.groups[0].reconnecting).toBe(true);
    expect(after.groups[0].capacity).toBe(5);
    expect(after.groups[0].slots).toEqual([]);
    expect(after.groups[0].reservedRowsHeightPx).toBe(5 * 26 + 4 * 2);
    expect(after.groups[0].micEvidence).toBe("none");
    expect(after.groups[1].capacity).toBe(5);
    expect(after.groups[1].slots.map((seat) => seat.member.id)).toEqual(beforeBSlots);

    // 存活组发言仍只在本组有效容量内替换，占位组预算与行位保持不变
    harness.emitDelta(b, "1", {
      kind: "talk_changed",
      memberId: "b3",
      patch: { talkStatus: "talking", talkStartedAtMs: harness.clock.now() },
    });
    const talking = harness.latest();
    expect(talking.groups[0].capacity).toBe(5);
    expect(talking.groups[1].capacity).toBe(5);
    expect(talking.groups[1].slots.map((seat) => seat.member.id)).toEqual(["b1", "b2", "b3"]);
  });

  it("显式几何缩小允许按 heightPriorityKeys 裁减占位组", async () => {
    const a = group(key("1"), [member("a1")], { serverName: "主服" });
    const b = group(key("2"), [member("b1")], { serverName: "副服" });
    const layout = makeLayout({
      multiServer: { maxVisibleServers: 3, maxVisibleUsersPerGroup: 2, maxVisibleUsersTotal: 4 },
    });
    const harness = await createHarness([a, b], layout);
    const placeholder = placeholderOf(a);
    harness.emitStructure("10", [placeholder, b], {
      updatedGroups: [placeholder],
      layout: { ...layout, heightPriorityKeys: [b.key, a.key] },
    });
    expect(harness.latest().groups).toHaveLength(2);

    // 工作区缩小触发显式高度降级：占位组位于 heightPriorityKeys 末尾，优先被裁减
    harness.controller.setOverlayState({
      logicalY: 200,
      workAreaLogicalHeight: 300,
    });
    const degraded = harness.latest();
    expect(degraded.groups).toHaveLength(1);
    expect(degraded.groups[0].key.connectionId).toBe("2");
    expect(degraded.groups[0].reconnecting).toBe(false);
  });
});

describe("多组共享单一到期计时器", () => {
  it("跨组席位 250ms 边界与动态条到期共用同一计时器，隐藏时停止", async () => {
    const a = group(key("1"), [member("a1", { talkStatus: "talking", talkStartedAtMs: 500 })]);
    const b = group(key("2"), [member("b1", { talkStatus: "talking", talkStartedAtMs: 600 })]);
    const harness = await createHarness([a, b], makeLayout({
      multiServer: { maxVisibleServers: 3, maxVisibleUsersPerGroup: 5, maxVisibleUsersTotal: 12 },
    }), { startMs: 1000 });

    harness.emitDelta(a, "1", {
      kind: "talk_changed",
      memberId: "a1",
      patch: { talkStatus: "silent", talkStartedAtMs: null, lastTalkEndedAtMs: 1000 },
    });
    harness.clock.advanceTo(1050);
    harness.emitDelta(b, "1", {
      kind: "talk_changed",
      memberId: "b1",
      patch: { talkStatus: "silent", talkStartedAtMs: null, lastTalkEndedAtMs: 1050 },
    });
    harness.emitDelta(a, "2", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "2", { nickname: "Alice" });

    const withTimers = harness.latest();
    expect(withTimers.nextRecomputeAtMs).toBe(1250);
    expect(withTimers.nextActivityExpiryAtMs).toBe(5050);
    expect(withTimers.nextTimerAtMs).toBe(1250);
    expect(harness.clock.pendingAt()).toEqual([1250]);

    harness.clock.advanceTo(1250);
    const at1250 = harness.latest();
    expect(at1250.groups[0].slots[0].visualTalkStatus).toBe("silent");
    expect(at1250.groups[1].slots[0].visualTalkStatus).toBe("talking");
    expect(at1250.nextRecomputeAtMs).toBe(1300);
    expect(harness.clock.pendingAt()).toEqual([1300]);

    harness.clock.advanceTo(1300);
    const at1300 = harness.latest();
    expect(at1300.groups[1].slots[0].visualTalkStatus).toBe("silent");
    expect(at1300.nextRecomputeAtMs).toBe(2500);
    expect(harness.clock.pendingAt()).toEqual([2500]);

    // 隐藏时清除唯一计时器且不再刷新；重新可见按当前时间重算
    const stateCount = harness.states.length;
    harness.controller.setOverlayState({ actuallyVisible: false });
    expect(harness.clock.pendingCount()).toBe(0);
    expect(harness.latest().paused).toBe(true);
    harness.clock.advanceTo(6000);
    expect(harness.states).toHaveLength(stateCount + 1);
    expect(harness.clock.pendingCount()).toBe(0);

    harness.controller.setOverlayState({ actuallyVisible: true });
    const resumed = harness.latest();
    expect(resumed.paused).toBe(false);
    expect(resumed.nowMs).toBe(6000);
    expect(resumed.activityItems).toEqual([]);
  });
});

describe("多服全局单一动态条（MS16）", () => {
  it("同连接同会话同方向 500ms 聚合、全局最多 3 条、带来源前缀且按连接清理", async () => {
    const a = group(key("1"), [member("a1")], { serverName: "主服" });
    const b = group(key("2"), [member("b1")], { serverName: "主服" });
    const layout = makeLayout();
    const harness = await createHarness([a, b], layout, { startMs: 1000 });

    harness.emitDelta(a, "1", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "1", { nickname: "Alice" });
    expect(harness.latest().activityItems).toHaveLength(1);
    expect(
      formatActivityFeedItemText(harness.latest().activityItems[0]).fullText,
    ).toBe("[TS6·主服#1] + Alice 进入");

    harness.clock.advanceTo(1200);
    harness.emitDelta(a, "2", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "2", { nickname: "Bob" });
    const aggregated = harness.latest().activityItems;
    expect(aggregated).toHaveLength(1);
    expect(aggregated[0].aggregatedCount).toBe(2);
    expect(formatActivityFeedItemText(aggregated[0]).fullText).toBe(
      "[TS6·主服#1] + 2 人进入",
    );

    harness.clock.advanceTo(1300);
    harness.emitDelta(b, "1", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(b, "1", { nickname: "Carol" });
    const second = harness.latest().activityItems;
    expect(second).toHaveLength(2);
    expect(formatActivityFeedItemText(second[1]).fullText).toBe(
      "[TS6·主服#2] + Carol 进入",
    );

    harness.clock.advanceTo(1400);
    harness.emitDelta(b, "2", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(b, "2", { kind: "leave", nickname: "Dave" });
    expect(harness.latest().activityItems).toHaveLength(3);

    // 第 4 条到达（A 连接 500ms 窗口已过期，开启新条目）淘汰最早一条，严格保持 3 条
    harness.clock.advanceTo(1500);
    harness.emitDelta(a, "3", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "3", { nickname: "Eve" });
    const capped = harness.latest().activityItems;
    expect(capped).toHaveLength(3);
    expect(capped.map((item) => item.connectionKeyId)).toEqual([
      "ts6:2",
      "ts6:2",
      "ts6:1",
    ]);
    expect(formatActivityFeedItemText(capped[2]).fullText).toBe(
      "[TS6·主服#1] + Eve 进入",
    );

    // B 组断线占位仅清 B 连接动态，A 动态保留
    const placeholderB = placeholderOf(b);
    harness.emitStructure("10", [a, placeholderB], {
      updatedGroups: [placeholderB],
      layout: { ...layout, heightPriorityKeys: [a.key, b.key] },
    });
    const afterDisconnect = harness.latest().activityItems;
    expect(afterDisconnect).toHaveLength(1);
    expect(afterDisconnect[0].connectionKeyId).toBe("ts6:1");
    expect(formatActivityFeedItemText(afterDisconnect[0]).fullText).toBe(
      "[TS6·主服#1] + Eve 进入",
    );
  });

  it("关闭动态条期间消费事件 ID，重新开启后不重播历史", async () => {
    const a = group(key("1"), [member("a1")], { serverName: "主服" });
    const harness = await createHarness([a], makeLayout(), { startMs: 1000 });
    harness.controller.setOverlayState({ activityFeedEnabled: false });
    expect(harness.latest().activityItems).toEqual([]);

    harness.emitDelta(a, "1", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "1", { nickname: "Alice" });
    harness.clock.advanceTo(1200);
    harness.emitDelta(a, "2", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "2", { nickname: "Bob" });
    expect(harness.latest().activityItems).toEqual([]);

    harness.clock.advanceTo(3000);
    harness.controller.setOverlayState({ activityFeedEnabled: true });
    expect(harness.latest().activityItems).toEqual([]);

    harness.clock.advanceTo(3200);
    harness.emitDelta(a, "3", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "3", { nickname: "Newcomer" });
    const items = harness.latest().activityItems;
    expect(items.map((item) => item.eventId)).toEqual(["ts6:1:3"]);
    expect(formatActivityFeedItemText(items[0]).fullText).toBe(
      "[TS6·主服#1] + Newcomer 进入",
    );
  });
});

describe("原生几何世代与固定槽位（MS13–MS15）", () => {
  it("窗口因工作区变更隐藏时仍生成新世代布局，可等原生接受尺寸后恢复", async () => {
    const entries = [group(key("1"), [member("a")]), group(key("2"), [member("b")])];
    const harness = await createHarness(entries, makeLayout(), { settings: { actuallyVisible: false } });
    const geometry = {
      generation: 7,
      dpi: 144,
      workAreaLogicalWidth: 900,
      workAreaLogicalHeight: 500,
      anchorTopLogical: 180,
      anchorBottomLogical: 320,
    };
    harness.controller.setOverlayState({ multiLayoutGeometry: geometry, scale: 1.25 });
    expect(harness.latest().layoutGeneration).toBe(7);
    expect(harness.latest().activityDirection).toBe("above");
    expect(harness.latest().paused).toBe(true);
    harness.controller.setOverlayState({
      multiLayoutGeometry: {
        ...geometry,
        generation: 8,
        anchorTopLogical: 36,
        anchorBottomLogical: 464,
      },
    });
    expect(harness.latest().layoutGeneration).toBe(8);
    expect(harness.latest().activityDirection).toBe("below");
    expect(harness.clock.pendingCount()).toBe(0);
  });

  it.each(["above", "below"] as const)("动态条 0↔3、麦克风亮灭和 100 次锁定/编辑循环中保留组与成员坐标（%s）", async (direction) => {
    const a = group(key("1"), [member("a")]);
    const b = group(key("2"), [member("b")]);
    const harness = await createHarness([a, b], makeLayout(), {
      settings: { logicalY: direction === "above" ? 180 : 36 },
    });
    const positions = (view: VoiceOverlayViewState) => {
      let header = EDIT_SURFACE_PADDING_PX + computeVoiceTopOffsetLogical({
        activityFeedEnabled: view.showActivityFeed,
        feedDirection: view.activityDirection,
      });
      return view.groups.map((group) => {
        const member = header + GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX;
        const y = [header, member];
        header = member + group.reservedRowsHeightPx + GROUP_OVERFLOW_RESERVED_HEIGHT_PX + GROUP_GAP_PX;
        return y;
      });
    };
    const before = positions(harness.latest());
    expect(before[0]).toEqual(direction === "above" ? [84, 104] : [38, 58]);
    harness.emitDelta(a, "1", { kind: "group_updated", micEvidence: "high" });
    harness.emitActivity(a, "1", { nickname: "一" });
    harness.clock.advance(600);
    harness.emitDelta(a, "2", { kind: "group_updated", micEvidence: "none" });
    harness.emitActivity(a, "2", { nickname: "二" });
    harness.clock.advance(600);
    harness.emitDelta(a, "3", { kind: "group_updated", micEvidence: "high" });
    harness.emitActivity(a, "3", { nickname: "三" });
    expect(harness.latest().activityItems).toHaveLength(3);
    expect(harness.latest().groups[0].micEvidence).toBe("high");
    for (let index = 0; index < 100; index += 1) {
      for (const locked of [false, true]) {
        harness.controller.setOverlayState({ locked });
        expect(positions(harness.latest())).toEqual(before);
      }
    }
    harness.emitDelta(a, "4", { kind: "group_updated", micEvidence: "none" });
    harness.clock.advance(5000);
    expect(harness.latest().activityItems).toHaveLength(0);
    expect(harness.latest().groups[0].micEvidence).toBe("none");
    expect(positions(harness.latest())).toEqual(before);
  });
});

describe("动态消费水位", () => {
  it("单服暂停时清空动态并消费隐藏期间的事件", async () => {
    const a = group(key("1"), [member("a")]);
    const harness = await createHarness([a], makeLayout({ multiServer: { enabled: false } }));
    const guest = member("guest");
    harness.emitDelta(a, "1", { kind: "member_joined", memberId: guest.id, member: guest });
    harness.emitActivity(a, "1");
    expect(harness.latest().activityItems).toHaveLength(1);
    harness.controller.setOverlayState({ actuallyVisible: false });
    const paused = harness.latest();
    harness.emitDelta(a, "2", { kind: "member_left", memberId: guest.id });
    harness.emitActivity(a, "2", { kind: "leave" });
    harness.clock.advanceTo(1200);
    harness.controller.setOverlayState({ actuallyVisible: true });
    expect(harness.latest().activityItems).toHaveLength(0);
    expect(paused.activityItems).toHaveLength(0);
  });

  it("隐藏后立即清空动态，4 秒内重显也不重播隐藏期间的进出", async () => {
    const a = group(key("1"), [member("a")]);
    const b = group(key("2"), [member("b")]);
    const harness = await createHarness([a, b]);
    const guest = member("guest");
    harness.emitDelta(a, "1", { kind: "member_joined", memberId: guest.id, member: guest });
    harness.emitActivity(a, "1");
    expect(harness.latest().activityItems).toHaveLength(1);

    harness.controller.setOverlayState({ actuallyVisible: false });
    expect(harness.latest().activityItems).toHaveLength(0);
    harness.emitDelta(b, "1", { kind: "member_joined", memberId: guest.id, member: guest });
    harness.emitActivity(b, "1");
    harness.emitDelta(b, "2", { kind: "member_left", memberId: guest.id });
    harness.emitActivity(b, "2", { kind: "leave" });
    harness.clock.advanceTo(1200);
    harness.controller.setOverlayState({ actuallyVisible: true });
    expect(harness.latest().activityItems).toHaveLength(0);
  });

  it("B 消费 1025 条动态后 A 保留的旧动态仍不会重播", async () => {
    const a = group(key("1"), [member("a")]);
    const b = group(key("2"), [member("b")]);
    const harness = await createHarness([a, b]);
    const guest = member("guest");
    harness.emitDelta(a, "1", { kind: "member_joined", memberId: guest.id, member: guest });
    harness.emitActivity(a, "1");
    expect(harness.latest().activityItems.map(({ eventId }) => eventId)).toEqual(["ts6:1:1"]);
    harness.clock.advanceTo(5001);
    expect(harness.latest().activityItems).toHaveLength(0);
    for (let index = 1; index <= 1025; index++) {
      const sequence = String(index);
      const joining = index % 2 === 1;
      harness.emitDelta(b, sequence, joining
        ? { kind: "member_joined", memberId: guest.id, member: guest }
        : { kind: "member_left", memberId: guest.id });
      harness.emitActivity(b, sequence, { kind: joining ? "join" : "leave" });
      expect(harness.latest().activityItems.every(({ connectionKeyId }) =>
        connectionKeyId === "ts6:2")).toBe(true);
    }
  });
});

describe("集合语音首帧探针", () => {
  it.each(["single", "first", "second"] as const)("提交 %s 可见发言席位时采样", async (mode) => {
    const a = group(key("1"), [member("shared")]);
    const b = group(key("2"), [member("shared")]);
    const layout = makeLayout();
    if (mode === "single") layout.multiServer.enabled = false;
    const harness = await createHarness(mode === "single" ? [a] : [a, b], layout);
    vi.useFakeTimers();
    vi.setSystemTime(2000);
    vi.stubGlobal("document", { visibilityState: "visible" });
    vi.stubGlobal("requestAnimationFrame", (callback: () => void) => setTimeout(callback, 16));
    vi.mocked(invoke).mockClear();
    try {
      const target = mode === "second" ? b : a;
      harness.emitDelta(target, "1", {
        kind: "talk_changed", memberId: "shared",
        patch: { talkStatus: "talking", talkStartedAtMs: 1000 },
        perfFrame: { seq: 42, receivedUs: 2_000_000 },
      });
      if (mode === "second") {
        expect(harness.latest().groups[0].slots[0].visualTalkStatus).toBe("silent");
        expect(harness.latest().groups[1].slots[0].visualTalkStatus).toBe("talking");
      }
      expect(invoke).not.toHaveBeenCalled();
      recordCommittedTalk(harness.latest(), true, harness.latest);
      harness.emitDelta(target, "2", { kind: "group_updated", micEvidence: "high" });
      recordCommittedTalk(harness.latest(), true, harness.latest);
      await vi.advanceTimersByTimeAsync(20);
      expect(invoke).toHaveBeenCalledExactlyOnceWith("record_perf_frame", { seq: 42, elapsedUs: 17_000 });
    } finally {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  });
});
