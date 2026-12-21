import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  VoiceCollectionDeltaEvent,
  VoiceCollectionEvent,
  VoiceCollectionGroup,
  VoiceCollectionSnapshot,
} from "../../../types/voice";
import { bootstrapVoiceOverlay } from "./voiceBootstrap";
import { VoiceOverlayController } from "./voiceOverlayController";
import {
  collectionVoiceEvents as events,
  subscribeVoiceCollection,
  type CollectionActivity,
  type VoiceCollectionState,
  type VoiceCollectionTransport,
} from "./voiceCollectionSync";

const epoch = "10";
const group = (id: string, sequence = "0", revision = "1"): VoiceCollectionGroup => ({
  key: { source: "ts6", connectionId: id },
  snapshot: {
    source: "ts6", connectionId: id, sessionId: id, revision, syncState: "ready",
    selfClientId: null, serverName: id, channelId: "1", channelName: null, members: [], updatedAtMs: 0,
  },
  sequence,
  micEvidence: "none",
  reconnecting: false,
});
const a = group("1");
const b = group("2");
const layout: VoiceCollectionSnapshot["layout"] = {
  multiServer: { enabled: true, maxVisibleServers: 3, maxVisibleUsersPerGroup: 5, maxVisibleUsersTotal: 12 },
  maxVisibleUsers: 8, scale: 1, activityFeedEnabled: true, overflowServerCount: 0, heightPriorityKeys: [],
};
const version = (collectionRevision: string, viewEpoch = epoch) => ({ viewEpoch, collectionRevision });
const collection = (revision = "9", groups = [a, b], viewEpoch = epoch): VoiceCollectionSnapshot =>
  ({ ...version(revision, viewEpoch), groups, layout });
const structure = (revision: string, groups: VoiceCollectionGroup[], addedGroups: VoiceCollectionGroup[] = []): VoiceCollectionEvent =>
  ({ ...version(revision), keys: groups.map(({ key }) => key), addedGroups, updatedGroups: [], layout });
const delta = (
  target: VoiceCollectionGroup, sequence: string, revision = "9",
  patch: Partial<VoiceCollectionDeltaEvent> = {},
): VoiceCollectionDeltaEvent => ({
  ...version(revision), key: target.key, sessionId: target.snapshot.sessionId,
  revision: target.snapshot.revision, sequence, kind: "group_updated", micEvidence: "high",
  timestampMs: 100, ...patch,
});
const activity = (target: VoiceCollectionGroup, sequence: string, revision = "9"): CollectionActivity => ({
  ...version(revision), key: target.key, sessionId: target.snapshot.sessionId, revision: target.snapshot.revision,
  sequence, eventId: `${target.key.connectionId}:${sequence}`, source: "ts6", kind: "join",
  memberId: "member", nickname: "新成员", reason: "join", timestampMs: 100,
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const disposers: (() => void)[] = [];
afterEach(() => {
  for (const stop of disposers.splice(0)) stop();
  vi.useRealTimers();
});

function network(snapshot = collection()) {
  const callbacks = new Map<string, (payload: never) => void>();
  const getCollection = vi.fn<VoiceCollectionTransport["getCollection"]>().mockResolvedValue(snapshot);
  const getGroup = vi.fn<VoiceCollectionTransport["getGroup"]>();
  const transport: VoiceCollectionTransport = {
    listen: (name, callback) => {
      callbacks.set(name, callback);
      return Promise.resolve(() => { callbacks.delete(name); });
    },
    getCollection,
    getGroup,
  };
  return {
    transport, getCollection, getGroup, callbacks,
    emit(name: string, payload: unknown) { callbacks.get(name)?.(payload as never); },
  };
}

const tick = async () => { await new Promise<void>((resolve) => queueMicrotask(resolve)); };

function harness(net = network(), paused?: () => boolean) {
  const states: VoiceCollectionState[] = [];
  const onError = vi.fn();
  const subscription = subscribeVoiceCollection(net.transport, (state) => states.push(state), onError, paused);
  disposers.push(subscription.dispose);
  return {
    ...net, ...subscription, states, onError,
    latest: () => states.at(-1)!,
    sequence: (index: number) => states.at(-1)?.collection?.groups[index]?.sequence,
  };
}

describe("集合语音 IPC", () => {
  it("全部监听就绪才读取全集，按整数版本回放结构与增量并静默动态", async () => {
    const net = network();
    const registration = deferred<void>();
    const original = net.transport.listen;
    net.transport.listen = async (name, callback) => {
      const stop = await original(name, callback);
      if (name === events.activity) await registration.promise;
      return stop;
    };
    const pull = deferred<VoiceCollectionSnapshot>();
    net.getCollection.mockReturnValueOnce(pull.promise);
    const h = harness(net);
    expect([...net.callbacks.keys()]).toHaveLength(4);
    h.emit(events.delta, delta(a, "10", "10"));
    h.emit(events.collection, structure("10", [a, b]));
    h.emit(events.delta, delta(a, "11", "9", { viewEpoch: "9" }));
    h.emit(events.activity, activity(a, "10", "10"));
    await tick();
    expect(net.getCollection).not.toHaveBeenCalled();
    registration.resolve();
    await vi.waitFor(() => expect(net.getCollection).toHaveBeenCalledTimes(1));
    pull.resolve(collection("9", [group("1", "9"), b]));
    await h.ready;
    expect(h.latest().collection?.collectionRevision).toBe("10");
    expect(h.sequence(0)).toBe("10");
    expect(h.latest().activities.size).toBe(0);
    h.emit(events.collection, structure("9", []));
    h.emit(events.delta, delta(a, "11", "8"));
    expect(h.sequence(0)).toBe("10");
    expect(h.latest().collection?.groups).toHaveLength(2);
  });

  it("仅冻结断序组，回包后连续回放并保持另一组实时消费", async () => {
    const h = harness();
    await h.ready;
    const pull = deferred<Awaited<ReturnType<VoiceCollectionTransport["getGroup"]>>>();
    h.getGroup.mockReturnValueOnce(pull.promise);
    h.emit(events.delta, delta(a, "3"));
    h.emit(events.activity, activity(a, "3"));
    h.emit(events.delta, delta(b, "1"));
    h.emit(events.activity, activity(b, "1"));
    expect(h.latest().recoveringKeys).toEqual([a.key]);
    expect(h.sequence(0)).toBe("0");
    expect(h.sequence(1)).toBe("1");
    expect(h.latest().activities.get("ts6:2")).toHaveLength(1);
    pull.resolve({ ...version("9"), group: group("1", "2") });
    await tick();
    expect(h.sequence(0)).toBe("3");
    expect(h.latest().recoveringKeys).toEqual([]);
    expect(h.latest().activities.has("ts6:1")).toBe(false);
    expect(h.getCollection).toHaveBeenCalledTimes(1);
  });

  it("新增组使用入选令牌，局部回包等待集合追平", async () => {
    const h = harness(network(collection("9", [b])));
    await h.ready;
    h.emit(events.collection, structure("10", [b, a], [a]));
    h.getGroup.mockImplementation(async (key, request) => ({
      ...request!, ...version("11"), key, group: group("1", "0", "10"),
    }));
    h.emit(events.delta, delta(group("1", "0", "10"), "1", "10"));
    await tick();
    expect(h.getGroup).toHaveBeenCalledWith(a.key, expect.objectContaining({
      ...version("10"), token: "1", admission: "10", knownCursor: { sessionId: "1", revision: "1", sequence: "0" },
    }));
    expect(h.latest().collection?.groups[1].snapshot.revision).toBe("1");
    h.emit(events.collection, structure("11", [a, b]));
    expect(h.latest().collection?.groups[0].snapshot.revision).toBe("10");
    expect(h.sequence(0)).toBe("1");
  });

  it("推送的新基线覆写局部请求，迟到回包和重复快照均不能倒退", async () => {
    const h = harness();
    await h.ready;
    const pull = deferred<Awaited<ReturnType<VoiceCollectionTransport["getGroup"]>>>();
    h.getGroup.mockReturnValueOnce(pull.promise);
    h.emit(events.delta, delta(a, "3"));
    h.emit(events.snapshot, { ...version("9"), group: group("1", "0", "2") });
    h.emit(events.delta, delta(group("1", "0", "2"), "1"));
    h.emit(events.snapshot, { ...version("9"), group: group("1", "0", "2") });
    pull.resolve({ ...version("9"), group: group("1", "9") });
    await tick();
    expect(h.latest().collection?.groups[0].snapshot.revision).toBe("2");
    expect(h.sequence(0)).toBe("1");
    expect(h.getCollection).toHaveBeenCalledTimes(1);
  });

  it.each(["pull", "gap", "future collection"])("5s 到期后全集重拉 (%s)", async (mode) => {
    vi.useFakeTimers();
    const net = network();
    const h = harness(net);
    await h.ready;
    h.getCollection.mockResolvedValue(collection("10", [group("1", "3"), b]));
    const response = deferred<Awaited<ReturnType<VoiceCollectionTransport["getGroup"]>>>();
    h.getGroup.mockReturnValue(response.promise);
    h.emit(events.delta, delta(a, "3", mode === "future collection" ? "10" : "9"));
    if (mode === "gap") response.resolve({ ...version("9"), group: group("1", "1") });
    await vi.advanceTimersByTimeAsync(4999);
    expect(h.getCollection).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.getCollection).toHaveBeenCalledTimes(2);
    expect(h.sequence(0)).toBe("3");
  });

  it("全集缓冲 1,024 条可用，第 1,025 条废弃旧请求", async () => {
    const net = network();
    const old = deferred<VoiceCollectionSnapshot>();
    net.getCollection.mockReturnValueOnce(old.promise).mockResolvedValue(collection("10", [b]));
    const h = harness(net);
    await tick();
    await vi.waitFor(() => expect(h.getCollection).toHaveBeenCalledTimes(1));
    for (let i = 0; i < 1024; i++) h.emit(events.delta, delta(a, "1"));
    expect(h.getCollection).toHaveBeenCalledTimes(1);
    h.emit(events.collection, structure("10", [b]));
    await h.ready;
    old.resolve(collection());
    await tick();
    expect(h.getCollection).toHaveBeenCalledTimes(2);
    expect(h.latest().collection?.groups).toEqual([b]);
  });

  it("初始化期间移除原子回放，迟到事件与旧入选局部回包不能复活键", async () => {
    const net = network();
    const baseline = deferred<VoiceCollectionSnapshot>();
    net.getCollection.mockReturnValueOnce(baseline.promise);
    const h = harness(net);
    h.emit(events.collection, structure("10", [b]));
    h.emit(events.snapshot, { ...version("9"), group: group("1", "0", "2") });
    baseline.resolve(collection());
    await h.ready;
    expect(h.states.map((state) => state.collection?.groups)).toEqual([[b]]);

    const pull = deferred<Awaited<ReturnType<VoiceCollectionTransport["getGroup"]>>>();
    h.getGroup.mockReturnValueOnce(pull.promise);
    h.emit(events.collection, structure("11", [a, b], [a]));
    h.emit(events.delta, delta(a, "3", "11"));
    h.emit(events.collection, structure("12", [b]));
    h.emit(events.collection, structure("13", [a, b], [a]));
    pull.resolve({ ...version("11"), group: group("1", "100") });
    h.emit(events.delta, delta(a, "1", "12"));
    await tick();
    expect(h.sequence(0)).toBe("0");
    expect(h.latest().recoveringKeys).toEqual([]);
  });

  it("第 257 条移除须由权威全集覆盖，再回收旧屏障并拒绝基线前事件", async () => {
    const h = harness(network(collection("9", [a])));
    await h.ready;
    let current = a;
    let revision = 9;
    for (let i = 0; i < 256; i++) {
      const next = group(String(i + 10));
      h.emit(events.collection, structure(String(++revision), [next], [next]));
      current = next;
    }
    expect(h.getCollection).toHaveBeenCalledTimes(1);
    const nextRevision = String(revision + 1);
    h.getCollection.mockResolvedValue(collection(nextRevision, [a]));
    h.emit(events.collection, structure(nextRevision, [a], [a]));
    await tick();
    expect(h.getCollection).toHaveBeenCalledTimes(2);
    h.emit(events.delta, delta(a, "1", "9"));
    expect(h.sequence(0)).toBe("0");
    expect(h.latest().collection?.groups).not.toContain(current);
    h.emit(events.collection, structure(String(revision + 2), []));
    expect(h.getCollection).toHaveBeenCalledTimes(2);
    expect(h.latest().collection?.groups).toEqual([]);
  });

  it("epoch 推进、结构断层触发重拉，回包须覆盖缺口且不能倒退", async () => {
    vi.useFakeTimers();
    const h = harness();
    await h.ready;
    h.getCollection
      .mockResolvedValueOnce(collection("10"))
      .mockResolvedValueOnce(collection("11"))
      .mockResolvedValueOnce(collection("0", [b], "11"));
    h.emit(events.collection, structure("11", [a, b]));
    await vi.advanceTimersByTimeAsync(249);
    expect(h.latest().collection).toBeNull();
    await vi.advanceTimersByTimeAsync(1);
    expect(h.latest().collection?.collectionRevision).toBe("11");
    h.emit(events.collection, { ...structure("0", [b], [b]), viewEpoch: "11" });
    await vi.advanceTimersByTimeAsync(0);
    expect(h.latest().collection?.viewEpoch).toBe("11");
    h.emit(events.delta, delta(b, "1", "99", { viewEpoch: "10" }));
    expect(h.sequence(0)).toBe("0");
  });

  it("动态须高于基线且其增量已应用，每序号至多一次，换修订重建水位", async () => {
    const current = group("1", "9007199254740992", "9007199254740993");
    const h = harness(network(collection("9", [current])));
    await h.ready;
    h.emit(events.activity, activity(current, current.sequence));
    expect(h.latest().activities.size).toBe(0);
    const next = "9007199254740993";
    h.emit(events.activity, activity(current, next));
    expect(h.latest().activities.size).toBe(0);
    h.emit(events.delta, delta(current, next));
    h.emit(events.activity, { ...activity(current, next), eventId: "duplicate" });
    expect(h.latest().activities.get("ts6:1")).toHaveLength(1);
    const newer = group("1", "0", "9007199254740994");
    h.emit(events.snapshot, { ...version("9"), group: newer });
    h.emit(events.delta, delta(newer, "1"));
    h.emit(events.activity, activity(newer, "1"));
    expect(h.latest().activities.get("ts6:1")?.map(({ sequence }) => sequence)).toEqual(["1"]);
  });

  it("局部回包低于已装游标时保持冻结，其他组继续推进", async () => {
    const h = harness(network(collection("9", [group("1", "2"), b])));
    await h.ready;
    h.getGroup.mockResolvedValueOnce({ ...version("9"), group: group("1", "1") });
    h.emit(events.delta, delta(a, "4"));
    await tick();
    h.emit(events.delta, delta(b, "1"));
    expect(h.latest().recoveringKeys).toEqual([a.key]);
    expect(h.sequence(0)).toBe("2");
    expect(h.sequence(1)).toBe("1");
    expect(h.getCollection).toHaveBeenCalledTimes(1);
  });

  it("null 回包等结构确认移除，移除后一并清理积压和截止计时器", async () => {
    vi.useFakeTimers();
    const h = harness();
    await h.ready;
    h.getGroup.mockResolvedValueOnce({ ...version("10"), group: null });
    h.emit(events.delta, delta(a, "2"));
    await tick();
    expect(h.latest().collection?.groups).toEqual([a, b]);
    h.emit(events.collection, structure("10", [b]));
    await vi.advanceTimersByTimeAsync(5000);
    expect(h.latest().collection?.groups).toEqual([b]);
    expect(h.getCollection).toHaveBeenCalledTimes(1);
  });

  it.each([false, true])("隐藏时收到的动态不会在重显后补播，多服 %s", async (enabled) => {
    let paused = false;
    const snapshot = collection("9", [a]);
    snapshot.layout = { ...layout, multiServer: { ...layout.multiServer, enabled } };
    const h = harness(network(snapshot), () => paused);
    await h.ready;
    paused = true;
    h.emit(events.activity, activity(a, "1"));
    paused = false;
    h.emit(events.delta, delta(a, "1"));
    expect(h.latest().activities.size).toBe(0);
    h.emit(events.delta, delta(a, "2"));
    h.emit(events.activity, activity(a, "2"));
    expect(h.latest().activities.get("ts6:1")?.map(({ sequence }) => sequence)).toEqual(["2"]);
  });

  it("新增组和局部重拉分别以各自基线建立静默水位", async () => {
    const h = harness(network(collection("9", [b])));
    await h.ready;
    const added = group("1", "5");
    h.emit(events.collection, structure("10", [b, added], [added]));
    h.emit(events.activity, activity(added, "5", "10"));
    expect(h.latest().activities.size).toBe(0);
    h.getGroup.mockImplementation(async (key, request) => ({
      ...request!, key, group: group("1", "7"),
    }));
    h.emit(events.delta, delta(added, "8", "10"));
    await tick();
    h.emit(events.activity, activity(added, "7", "10"));
    h.emit(events.activity, activity(added, "8", "10"));
    expect(h.latest().activities.size).toBe(0);
    h.emit(events.delta, delta(added, "9", "10"));
    h.emit(events.activity, activity(added, "9", "10"));
    expect(h.latest().activities.get("ts6:1")?.map(({ sequence }) => sequence)).toEqual(["9"]);
  });

  it("引导等待集合订阅就绪，控制器暴露占位有效性和首组兼容投影", async () => {
    const net = network();
    const baseline = deferred<VoiceCollectionSnapshot>();
    net.getCollection.mockReturnValueOnce(baseline.promise);
    const onState = vi.fn();
    const onCollectionState = vi.fn();
    const controller = new VoiceOverlayController({ collectionTransport: net.transport, onState, onCollectionState });
    const overlayReady = deferred<never>();
    const invokeOverlayReady = vi.fn(() => overlayReady.promise);
    const bootstrap = bootstrapVoiceOverlay({
      verifyTransparentSurface: vi.fn(),
      listenOverlayState: async () => () => {},
      startVoiceSync: () => controller.start(),
      invokeOverlayReady,
      onOverlayState: vi.fn(),
    });
    disposers.push(() => { bootstrap.dispose(); controller.dispose(); });
    await tick();
    expect(invokeOverlayReady).not.toHaveBeenCalled();
    baseline.resolve(collection());
    await controller.start();
    await tick();
    expect(invokeOverlayReady).toHaveBeenCalledOnce();
    expect(controller.getViewState()?.snapshot?.connectionId).toBe(a.key.connectionId);
    const placeholder: VoiceCollectionGroup = {
      ...a, reconnecting: true, snapshot: { ...a.snapshot, sessionId: "3", syncState: "invalidated" },
    };
    net.emit(events.collection, { ...structure("10", [a]), updatedGroups: [placeholder] });
    expect(onCollectionState).toHaveBeenLastCalledWith(expect.objectContaining({ hasValidData: true }));
    expect(controller.getViewState()?.ready).toBe(false);
    net.emit(events.collection, structure("11", []));
    expect(onCollectionState).toHaveBeenLastCalledWith(expect.objectContaining({ hasValidData: false }));
    expect(controller.getViewState()?.snapshot).toBeNull();
  });
});
