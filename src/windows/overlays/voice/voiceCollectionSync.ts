import {
  compareDecimalU64,
  compareVoiceCollectionVersion,
  compareVoiceGroupCursor,
  normalizeMicEvidence,
  parseDecimalU64,
  type ChannelActivityEvent,
  type ConnectionKey,
  type VoiceCollectionEvent,
  type VoiceCollectionGroup,
  type VoiceCollectionRemovalBarrier,
  type VoiceCollectionSnapshot,
  type VoiceCollectionVersion,
  type VoiceGroupCursor,
  type VoiceGroupRecoveryRequest,
  type VoiceGroupRecoveryResponse,
} from "../../../types/voice";
import { tagCollectionTalkFrames, type MeasuredCollectionDelta } from "./voicePerf";
import { applyMemberDelta, voiceEvents, type VoiceSubscription } from "./voiceSync";

export const collectionVoiceEvents = { ...voiceEvents, collection: "voice://collection" } as const;

type GroupSnapshot = VoiceCollectionVersion & { group: VoiceCollectionGroup };
export type CollectionActivity = Omit<ChannelActivityEvent, "serverLabel"> & VoiceCollectionVersion &
  VoiceGroupCursor & { key: ConnectionKey; serverLabel?: string | null };

type Payloads = {
  "voice://collection": VoiceCollectionEvent;
  "voice://snapshot": GroupSnapshot;
  "voice://delta": MeasuredCollectionDelta;
  "voice://activity": CollectionActivity;
};

type CollectionEvent =
  | { kind: "collection"; payload: VoiceCollectionEvent }
  | { kind: "snapshot"; payload: GroupSnapshot }
  | { kind: "delta"; payload: MeasuredCollectionDelta }
  | { kind: "activity"; payload: CollectionActivity; silent: boolean };

export interface VoiceCollectionTransport {
  listen<K extends keyof Payloads>(name: K, handler: (payload: Payloads[K]) => void): Promise<() => void>;
  getCollection(): Promise<VoiceCollectionSnapshot>;
  getGroup(
    key: ConnectionKey,
    recovery: VoiceGroupRecoveryRequest | undefined,
  ): Promise<VoiceCollectionVersion & { group: VoiceCollectionGroup | null }>;
}

export interface VoiceCollectionState {
  /** null 表示尚未完成初始化或全集恢复。 */
  collection: VoiceCollectionSnapshot | null;
  hasValidData: boolean;
  recoveringKeys: readonly ConnectionKey[];
  /** 每组至多三条，含连接归属。 */
  activities: ReadonlyMap<string, readonly CollectionActivity[]>;
  admissions: ReadonlyMap<string, string>;
}

export const MAX_COLLECTION_BUFFER = 1024;
export const MAX_REMOVAL_BARRIERS = 256;
const RECOVERY_TIMEOUT_MS = 5000;

type Timer = ReturnType<typeof setTimeout>;
type GroupReply = Awaited<ReturnType<VoiceCollectionTransport["getGroup"]>>;

interface Recovery {
  timer: Timer;
  version: VoiceCollectionVersion;
  request: VoiceGroupRecoveryRequest | undefined;
  reply?: GroupReply;
  canReplay: boolean;
}

interface GroupState {
  group: VoiceCollectionGroup;
  /** 全集不返回原始 admission，只有结构增组事件能提供它。 */
  admission: string | undefined;
  admittedAt: string;
  activityWatermark: string;
  activities: CollectionActivity[];
  recovery?: Recovery;
}

export function connectionKeyId(key: ConnectionKey): string {
  return `${key.source}:${key.connectionId}`;
}

function cursor(group: VoiceCollectionGroup): VoiceGroupCursor {
  const { sessionId, revision } = group.snapshot;
  return { sessionId, revision, sequence: group.sequence };
}

function sameRevision(a: VoiceGroupCursor, b: VoiceGroupCursor): boolean {
  return a.sessionId === b.sessionId && a.revision === b.revision;
}

function validCounters(...values: string[]): boolean {
  return values.every((value) => typeof value === "string" && parseDecimalU64(value) !== null);
}

function validVersion(version: VoiceCollectionVersion): boolean {
  return validCounters(version.viewEpoch, version.collectionRevision);
}

function validCursor(value: VoiceGroupCursor): boolean {
  return validCounters(value.sessionId, value.revision, value.sequence);
}

function isSuccessor(next: string, current: string): boolean {
  return BigInt(next) === BigInt(current) + 1n;
}

function groupId(event: Exclude<CollectionEvent, { kind: "collection" }>): string {
  return connectionKeyId(event.kind === "snapshot" ? event.payload.group.key : event.payload.key);
}

function isDisplayable({ snapshot, reconnecting, micEvidence }: VoiceCollectionGroup): boolean {
  // 占位到期由 Rust 仲裁，通过结构事件撤去。
  return reconnecting
    ? snapshot.syncState === "invalidated" && snapshot.members.length === 0 && micEvidence === "none"
    : snapshot.syncState === "ready" && snapshot.channelId !== null;
}

export function subscribeVoiceCollection(
  transport: VoiceCollectionTransport,
  onState: (state: VoiceCollectionState) => void,
  onError: (error: unknown) => void,
  isPaused: () => boolean = () => false,
): VoiceSubscription {
  let disposed = false;
  let listening = false;
  let loading = true;
  let generation = 0;
  let nextToken = 0n;
  let attempt = 0;
  let pullTimer: Timer | undefined;
  let waitTimer: Timer | undefined;
  let collection: VoiceCollectionSnapshot | null = null;
  let floor: VoiceCollectionVersion | null = null;
  let observed: VoiceCollectionVersion | null = null;
  let buffered: CollectionEvent[] = [];
  let published: VoiceCollectionState | undefined;
  const groups = new Map<string, GroupState>();
  const removals = new Map<string, VoiceCollectionRemovalBarrier>();
  const stops: (() => void)[] = [];
  let resolveInitialized!: () => void;
  const initialized = new Promise<void>((resolve) => { resolveInitialized = resolve; });

  function publish() {
    const activities = new Map<string, readonly CollectionActivity[]>();
    const admissions = new Map<string, string>();
    const recoveringKeys: ConnectionKey[] = [];
    if (!loading && collection) {
      for (const [id, state] of groups) {
        admissions.set(id, state.admittedAt);
        if (state.activities.length) activities.set(id, state.activities);
        if (state.recovery) recoveringKeys.push(state.group.key);
      }
    }
    const snapshot = loading || !collection ? null : {
      ...collection,
      groups: collection.groups.map(({ key }) => groups.get(connectionKeyId(key))!.group),
    };
    if (published?.collection === null && snapshot === null) return;
    published = {
      collection: snapshot,
      hasValidData: snapshot?.groups.some(isDisplayable) ?? false,
      recoveringKeys,
      activities,
      admissions,
    };
    onState(published);
  }

  function cancelGroup(state: GroupState) {
    clearTimeout(state.recovery?.timer);
    state.recovery = undefined;
  }

  function anchor(state: GroupState, group: VoiceCollectionGroup) {
    const same = sameRevision(cursor(state.group), cursor(group));
    if (!same || compareDecimalU64(group.sequence, state.activityWatermark) > 0) {
      state.activityWatermark = group.sequence;
    }
    state.group = group;
    state.activities = [];
    if (state.recovery) state.recovery.canReplay = true;
  }

  function newGroup(group: VoiceCollectionGroup, admittedAt: string, admission?: string): GroupState {
    return { group, admission, admittedAt, activityWatermark: group.sequence, activities: [] };
  }

  function restart(delayed = false) {
    const current = ++generation;
    clearTimeout(pullTimer);
    clearTimeout(waitTimer);
    waitTimer = undefined;
    for (const state of groups.values()) cancelGroup(state);
    floor = observed;
    buffered = [];
    loading = true;
    publish();
    if (!listening || disposed) return;
    if (delayed) {
      const delay = Math.min(5000, 250 * 2 ** attempt++);
      pullTimer = setTimeout(() => pull(current), delay);
    } else {
      pull(current);
    }
  }

  function pull(current: number) {
    pullTimer = setTimeout(() => restart(true), RECOVERY_TIMEOUT_MS);
    void transport.getCollection().then((snapshot) => {
      if (disposed || current !== generation) return;
      clearTimeout(pullTimer);
      if (!validVersion(snapshot) || snapshot.groups.some((group) => !validCursor(cursor(group)))) {
        restart(true);
        return;
      }
      const minVersion = floor ?? collection;
      if (minVersion && compareVoiceCollectionVersion(snapshot, minVersion) < 0) {
        restart(true);
        return;
      }
      const byKey = new Map(snapshot.groups.map((group) => [connectionKeyId(group.key), group]));
      const regressed = collection?.viewEpoch === snapshot.viewEpoch && [...byKey].some(([id, group]) => {
        const previous = groups.get(id);
        const removal = removals.get(id);
        return (previous && compareVoiceGroupCursor(cursor(group), cursor(previous.group)) < 0) ||
          (removal && compareDecimalU64(snapshot.collectionRevision, removal.removalCollectionRevision) <= 0);
      });
      if (regressed) {
        restart(true);
        return;
      }
      groups.clear();
      removals.clear(); // 权威全集覆盖旧移除版本，旧局部请求已取消。
      for (const [id, group] of byKey) groups.set(id, newGroup(group, snapshot.collectionRevision));
      collection = snapshot;
      observe(snapshot);
      loading = false;
      drain(true);
      if (!loading) {
        attempt = 0;
      }
    }).catch((error: unknown) => {
      if (!disposed && current === generation) {
        onError(error);
        restart(true);
      }
    });
  }

  function observe(version: VoiceCollectionVersion) {
    if (!observed || compareVoiceCollectionVersion(version, observed) > 0) {
      observed = { viewEpoch: version.viewEpoch, collectionRevision: version.collectionRevision };
    }
  }

  function installStructure(event: VoiceCollectionEvent): boolean {
    const nextKeys = new Set(event.keys.map(connectionKeyId));
    const removed = [...groups.keys()].filter((id) => !nextKeys.has(id));
    const added = new Map(event.addedGroups.map((group) => [connectionKeyId(group.key), group]));
    if (
      removals.size + removed.filter((id) => !removals.has(id)).length > MAX_REMOVAL_BARRIERS ||
      [...nextKeys].some((id) => !groups.has(id) && !added.has(id))
    ) return false;

    for (const id of removed) {
      const state = groups.get(id)!;
      cancelGroup(state);
      removals.set(id, {
        viewEpoch: event.viewEpoch,
        key: state.group.key,
        removalCollectionRevision: event.collectionRevision,
      });
      groups.delete(id);
    }
    for (const [id, group] of added) {
      if (nextKeys.has(id) && !groups.has(id)) {
        groups.set(id, newGroup(group, event.collectionRevision, event.collectionRevision));
      }
    }
    for (const group of event.updatedGroups) {
      const state = groups.get(connectionKeyId(group.key));
      if (state && compareVoiceGroupCursor(cursor(group), cursor(state.group)) >= 0) {
        anchor(state, group);
      }
    }
    if (collection?.layout.activityFeedEnabled !== event.layout.activityFeedEnabled) {
      for (const state of groups.values()) {
        state.activities = [];
        if (compareDecimalU64(state.group.sequence, state.activityWatermark) > 0) {
          state.activityWatermark = state.group.sequence;
        }
      }
    }
    collection = {
      viewEpoch: event.viewEpoch,
      collectionRevision: event.collectionRevision,
      layout: event.layout,
      groups: event.keys.map((key) => groups.get(connectionKeyId(key))!.group),
    };
    return true;
  }

  function recover(state: GroupState, version: VoiceCollectionVersion) {
    const key = state.group.key;
    const request = state.admission === undefined ? undefined : {
      ...version,
      token: String(++nextToken),
      key,
      admission: state.admission,
      knownCursor: cursor(state.group),
    };
    const recovery: Recovery = {
      timer: setTimeout(() => restart(), RECOVERY_TIMEOUT_MS),
      version,
      request,
      canReplay: false,
    };
    state.recovery = recovery;
    state.activities = [];
    void transport.getGroup(key, request).then((reply) => {
      if (disposed || state.recovery !== recovery || recovery.canReplay) return;
      if (!validVersion(reply) || (reply.group && !validCursor(cursor(reply.group)))) return;
      recovery.reply = reply;
      observe(reply);
      drain();
    }).catch((error: unknown) => {
      if (!disposed && state.recovery === recovery && !recovery.canReplay) onError(error);
      // 保留断序缓冲到原截止，期间仍可由推送基线补齐。
    });
  }

  function acceptRecovery(id: string, state: GroupState, version: VoiceCollectionVersion): boolean {
    const recovery = state.recovery;
    const reply = recovery?.reply;
    if (!recovery || !reply || recovery.canReplay) return true;
    const { request } = recovery;
    const tagged = reply as Partial<VoiceGroupRecoveryResponse>;
    if (
      reply.viewEpoch !== version.viewEpoch ||
      compareVoiceCollectionVersion(reply, recovery.version) < 0 ||
      (request && (tagged.token !== request.token || tagged.admission !== request.admission ||
        !tagged.key || connectionKeyId(tagged.key) !== id))
    ) return false;
    if (compareVoiceCollectionVersion(reply, version) > 0) return true;
    if (!reply.group || connectionKeyId(reply.group.key) !== id) return false;
    if (compareVoiceGroupCursor(cursor(reply.group), cursor(state.group)) >= 0) {
      anchor(state, reply.group);
    }
    return true;
  }

  function applyDelta(state: GroupState, delta: MeasuredCollectionDelta, silent: boolean) {
    const group = state.group;
    const snapshot = group.snapshot;
    const members = delta.kind === "group_updated"
      ? snapshot.members : applyMemberDelta(snapshot.members, { ...delta, kind: delta.kind });
    state.group = {
      ...group,
      sequence: delta.sequence,
      micEvidence: delta.kind === "group_updated" ? normalizeMicEvidence(delta.micEvidence) : group.micEvidence,
      snapshot: { ...snapshot, members, updatedAtMs: delta.timestampMs },
    };
    if (!silent && !isPaused() && !state.recovery) tagCollectionTalkFrames(state.group, group, delta);
  }

  function drain(silent = false) {
    if (loading || !collection) return;
    if (observed && compareDecimalU64(observed.viewEpoch, collection.viewEpoch) > 0) {
      restart();
      return;
    }
    const structures = buffered.filter((event) => event.kind === "collection")
      .sort((a, b) => compareVoiceCollectionVersion(a.payload, b.payload));
    let changed = silent;
    for (const { payload } of structures) {
      if (compareVoiceCollectionVersion(payload, collection) <= 0) continue;
      if (!isSuccessor(payload.collectionRevision, collection.collectionRevision) || !installStructure(payload)) {
        restart();
        return;
      }
      changed = true;
    }

    const version = collection;
    const deferred: CollectionEvent[] = [];
    const deltas: MeasuredCollectionDelta[] = [];
    const activities: Extract<CollectionEvent, { kind: "activity" }>[] = [];
    for (const event of buffered) {
      if (event.kind === "collection" || event.payload.viewEpoch !== version.viewEpoch) continue;
      const id = groupId(event);
      const state = groups.get(id);
      const removal = removals.get(id);
      const revision = event.payload.collectionRevision;
      if (removal && compareDecimalU64(revision, removal.removalCollectionRevision) <= 0) continue;
      if (compareDecimalU64(revision, version.collectionRevision) > 0) {
        deferred.push(event.kind === "activity" && isPaused() && version.layout.multiServer.enabled
          ? { ...event, silent: true } : event);
        continue;
      }
      if (!state || compareDecimalU64(revision, state.admittedAt) < 0) continue;
      if (event.kind === "snapshot") {
        if (compareVoiceGroupCursor(cursor(event.payload.group), cursor(state.group)) > 0) {
          anchor(state, event.payload.group);
          changed = true;
        }
      } else if (event.kind === "delta") {
        deltas.push(event.payload);
      } else {
        activities.push(event);
      }
    }

    for (const [id, state] of groups) {
      const previous = state.group;
      if (!acceptRecovery(id, state, version)) {
        restart();
        return;
      }
      changed ||= previous !== state.group;
    }
    const blocked = new Set<GroupState>();
    for (const delta of deltas.sort(compareVoiceGroupCursor)) {
      const state = groups.get(connectionKeyId(delta.key))!;
      const groupCursor = cursor(state.group);
      if (compareVoiceGroupCursor(delta, groupCursor) <= 0) continue;
      if (!state.recovery || state.recovery.canReplay) {
        if (sameRevision(delta, groupCursor) && isSuccessor(delta.sequence, groupCursor.sequence)) {
          applyDelta(state, delta, silent);
          changed = true;
          continue;
        }
        if (!state.recovery) {
          recover(state, version);
          changed = true;
        }
      }
      blocked.add(state);
      deferred.push({ kind: "delta", payload: delta });
    }

    for (const event of activities.sort((a, b) => compareVoiceGroupCursor(a.payload, b.payload))) {
      const activity = event.payload;
      const state = groups.get(groupId(event))!;
      const groupCursor = cursor(state.group);
      if (compareVoiceGroupCursor(activity, groupCursor) > 0) {
        deferred.push({
          ...event,
          silent: event.silent || silent || !!state.recovery || (isPaused() && version.layout.multiServer.enabled),
        });
        continue;
      }
      if (!sameRevision(activity, groupCursor) ||
        compareDecimalU64(activity.sequence, state.activityWatermark) <= 0) continue;
      state.activityWatermark = activity.sequence;
      if (!silent && !event.silent && !state.recovery && isDisplayable(state.group) &&
        !state.group.reconnecting && version.layout.activityFeedEnabled) {
        state.activities = [...state.activities.slice(-2), activity];
        changed = true;
      }
    }
    for (const state of groups.values()) {
      if (silent || state.recovery?.canReplay) {
        if (compareDecimalU64(state.group.sequence, state.activityWatermark) > 0) {
          state.activityWatermark = state.group.sequence;
        }
      }
      if (state.recovery?.canReplay && !blocked.has(state)) {
        cancelGroup(state);
        changed = true;
      }
    }

    buffered = deferred;
    const waiting = deferred.some((event) =>
      compareVoiceCollectionVersion(event.payload, version) > 0 || event.kind === "activity");
    if (waiting && waitTimer === undefined) {
      waitTimer = setTimeout(() => restart(), RECOVERY_TIMEOUT_MS);
    } else if (!waiting) {
      clearTimeout(waitTimer);
      waitTimer = undefined;
    }
    if (changed) publish();
    if (!loading && !buffered.length && ![...groups.values()].some((state) => state.recovery)) {
      resolveInitialized();
    }
  }

  function receive(event: CollectionEvent) {
    if (disposed) return;
    const { payload } = event;
    if (!validVersion(payload)) return;
    if (event.kind === "snapshot" && !validCursor(cursor(event.payload.group))) return;
    if ((event.kind === "delta" || event.kind === "activity") && !validCursor(event.payload)) return;
    if (event.kind === "collection" &&
      [...event.payload.addedGroups, ...event.payload.updatedGroups].some((group) => !validCursor(cursor(group)))) return;
    if (collection && compareDecimalU64(payload.viewEpoch, collection.viewEpoch) < 0) return;
    const newerEpoch = observed && compareDecimalU64(payload.viewEpoch, observed.viewEpoch) > 0;
    observe(payload);
    if (loading && listening && newerEpoch) {
      restart();
      return;
    }
    if (buffered.length >= MAX_COLLECTION_BUFFER) {
      restart();
      return;
    }
    buffered.push(event);
    drain();
  }

  function dispose() {
    disposed = true;
    clearTimeout(pullTimer);
    clearTimeout(waitTimer);
    for (const state of groups.values()) cancelGroup(state);
    for (const stop of stops.splice(0)) stop();
    buffered = [];
    resolveInitialized();
  }

  async function listen<K extends keyof Payloads>(name: K, handler: (payload: Payloads[K]) => void) {
    const stop = await transport.listen(name, handler);
    if (disposed) stop();
    else stops.push(stop);
  }

  const ready = Promise.all([
    listen(collectionVoiceEvents.collection, (payload) => receive({ kind: "collection", payload })),
    listen(collectionVoiceEvents.snapshot, (payload) => {
      if ("group" in payload) receive({ kind: "snapshot", payload });
    }),
    listen(collectionVoiceEvents.delta, (payload) => {
      if ("key" in payload) {
        // A delta queued while hidden must not become a sample after resume.
        const delta = payload.perfFrame && isPaused() ? { ...payload, perfFrame: undefined } : payload;
        receive({ kind: "delta", payload: delta });
      }
    }),
    listen(collectionVoiceEvents.activity, (payload) => {
      if ("key" in payload) {
        const silent = loading || !!groups.get(connectionKeyId(payload.key))?.recovery;
        receive({ kind: "activity", payload, silent });
      }
    }),
  ]).catch((error: unknown) => {
    if (!disposed) onError(error);
    dispose();
    throw error;
  }).then(() => {
    if (!disposed) {
      listening = true;
      if (generation > 0) floor = observed;
      pull(generation);
    }
    return initialized;
  });

  return { ready, retry: () => ready, dispose };
}
