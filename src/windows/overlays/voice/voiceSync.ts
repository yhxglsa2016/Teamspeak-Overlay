
import type {
  ChannelActivityEvent,
  ChannelMember,
  VoiceDeltaEvent,
  VoiceSnapshot,
} from "../../../types/voice";
import { tagTalkFrame, type MeasuredDelta } from "./voicePerf";

export interface VoiceSyncState {
  snapshot: VoiceSnapshot | null;
  sequence: number;
  activities: readonly ChannelActivityEvent[];
}

export const initialVoiceState: VoiceSyncState = {
  snapshot: null,
  sequence: 0,
  activities: [],
};

type Version = Pick<VoiceSnapshot, "sessionId" | "revision">;

export function compareVersion(left: Version, right: Version): number {
  const a = BigInt(left.sessionId);
  const b = BigInt(right.sessionId);
  return a === b ? left.revision - right.revision : a < b ? -1 : 1;
}

export function receiveSnapshot(state: VoiceSyncState, snapshot: VoiceSnapshot): VoiceSyncState {
  if (state.snapshot && compareVersion(snapshot, state.snapshot) <= 0) return state;
  return installSnapshot(state, snapshot, 0);
}

function installSnapshot(
  state: VoiceSyncState,
  snapshot: VoiceSnapshot,
  sequence: number,
): VoiceSyncState {
  const keepActivity =
    snapshot.syncState === "ready" && state.snapshot?.sessionId === snapshot.sessionId;
  return { snapshot, sequence, activities: keepActivity ? state.activities : [] };
}

export function receiveDelta(state: VoiceSyncState, delta: MeasuredDelta): VoiceSyncState | null {
  if (!state.snapshot) return null;
  const version = compareVersion(delta, state.snapshot);
  if (version < 0 || (version === 0 && delta.sequence <= state.sequence)) return state;
  if (version > 0 || delta.sequence !== state.sequence + 1) return null;

  const snapshot = {
    ...state.snapshot,
    updatedAtMs: delta.timestampMs,
    members: applyMemberDelta(state.snapshot.members, delta),
  };
  if (delta.perfFrame) tagTalkFrame(snapshot, state.snapshot, delta);
  return {
    ...state,
    sequence: delta.sequence,
    snapshot,
  };
}

export function applyMemberDelta(members: ChannelMember[], delta: Pick<VoiceDeltaEvent, "kind" | "patch" | "member"> & { memberId?: string }): ChannelMember[] {
  switch (delta.kind) {
    case "member_left":
      return members.filter((member) => member.id !== delta.memberId);
    case "member_joined": {
      const joined = delta.member;
      if (!joined) return members;
      return members.some((member) => member.id === delta.memberId)
        ? members
        : [...members, joined];
    }
    case "member_updated":
    case "talk_changed":
      return members.map((member) =>
        member.id === delta.memberId ? { ...member, ...delta.patch } : member,
      );
  }
}

export function receiveActivity(state: VoiceSyncState, event: ChannelActivityEvent): VoiceSyncState {
  if (
    state.snapshot?.syncState !== "ready" ||
    state.snapshot.sessionId !== event.sessionId ||
    state.snapshot.source !== event.source ||
    state.activities.some(({ eventId }) => eventId === event.eventId)
  ) {
    return state;
  }
  return { ...state, activities: [...state.activities.slice(-2), event] };
}

export const voiceEvents = {
  snapshot: "voice://snapshot",
  delta: "voice://delta",
  activity: "voice://activity",
} as const;

type Payloads = {
  [voiceEvents.snapshot]: VoiceSnapshot;
  [voiceEvents.delta]: VoiceDeltaEvent;
  [voiceEvents.activity]: ChannelActivityEvent;
};

export interface VoiceTransport {
  listen<K extends keyof Payloads>(
    name: K,
    handler: (payload: Payloads[K]) => void,
  ): Promise<() => void>;
  getSnapshot(): Promise<{ snapshot: VoiceSnapshot; sequence: number }>;
}

export interface VoiceSubscription {
  ready: Promise<void>;
  retry(): Promise<void>;
  dispose(): void;
}

export function subscribeVoice(
  transport: VoiceTransport,
  onState: (state: VoiceSyncState) => void,
  onError: (error: unknown) => void,
): VoiceSubscription {
  let state = initialVoiceState;
  let disposed = false;
  let listening = false;
  let recovering = true;
  let inFlightPull: Promise<void> | null = null;
  let pendingSnapshot: VoiceSnapshot | null = null;
  let pendingDeltas: VoiceDeltaEvent[] = [];
  const unlisten: (() => void)[] = [];

  function publish(next: VoiceSyncState) {
    if (next === state) return;
    state = next;
    onState(next);
  }

  function pull(): Promise<void> {
    if (!listening || disposed) return Promise.resolve();
    if (inFlightPull) return inFlightPull;

    const run = (async () => {
      try {
        while (recovering && !disposed) {
          const { snapshot, sequence } = await transport.getSnapshot();
          if (disposed) return;

          let next = state;
          if (pendingSnapshot) next = receiveSnapshot(next, pendingSnapshot);
          pendingSnapshot = null;
          if (!next.snapshot || compareVersion(snapshot, next.snapshot) >= 0) {
            next = installSnapshot(next, snapshot, sequence);
          }
          const deltas = pendingDeltas.sort(
            (a, b) => compareVersion(a, b) || a.sequence - b.sequence,
          );
          pendingDeltas = [];
          let gap = false;
          for (const delta of deltas) {
            const merged = receiveDelta(next, delta);
            if (!merged) {
              gap = true;
              break;
            }
            next = merged;
          }
          // The next pull covers all previously observed deltas, including any
          // missed before the first read. Publish only a complete recovery.
          if (!gap) {
            recovering = false;
            publish(next);
          }
        }
      } catch (error) {
        if (disposed) return;
        onError(error);
        throw error;
      } finally {
        inFlightPull = null;
      }
    })();

    inFlightPull = run;
    return run;
  }

  function triggerBackgroundPull() {
    void pull().catch(() => {
      // onError has already been notified inside pull(); swallow background rejection.
    });
  }

  function retry(): Promise<void> {
    if (disposed) return Promise.resolve();
    if (!listening) return ready;
    if (!recovering) return Promise.resolve();
    return pull();
  }

  function dispose() {
    disposed = true;
    for (const stop of unlisten.splice(0)) stop();
    pendingDeltas = [];
    pendingSnapshot = null;
  }

  async function register<K extends keyof Payloads>(
    name: K,
    handler: (payload: Payloads[K]) => void,
  ) {
    const stop = await transport.listen(name, (payload) => {
      // Collection IPC shares the event names with the single-session overlay.
      // This subscriber only consumes the legacy payloads during the transition.
      if (!disposed && !("group" in payload) && !("key" in payload)) handler(payload);
    });
    if (disposed) stop();
    else unlisten.push(stop);
  }

  const ready = Promise.all([
    register(voiceEvents.snapshot, (snapshot) => {
      if (!recovering) {
        publish(receiveSnapshot(state, snapshot));
        return;
      }
      if (!pendingSnapshot || compareVersion(snapshot, pendingSnapshot) > 0) {
        pendingSnapshot = snapshot;
      }
      triggerBackgroundPull();
    }),
    register(voiceEvents.delta, (delta) => {
      if (!recovering) {
        const next = receiveDelta(state, delta);
        if (next) {
          publish(next);
          return;
        }
        recovering = true;
        if (state.activities.length) publish({ ...state, activities: [] });
      }
      pendingDeltas.push(delta);
      triggerBackgroundPull();
    }),
    register(voiceEvents.activity, (event) => {
      if (!recovering) publish(receiveActivity(state, event));
    }),
  ])
    .catch((error: unknown) => {
      if (!disposed) onError(error);
      dispose();
      throw error;
    })
    .then(async () => {
      if (disposed) return;
      listening = true;
      await pull();
    });

  return { ready, retry, dispose };
}
