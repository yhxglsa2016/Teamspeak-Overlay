
import { describe, expect, it, vi } from "vitest";
import type { ChannelActivityEvent, ChannelMember, VoiceDeltaEvent, VoiceSnapshot } from "../../../types/voice";
import {
  initialVoiceState,
  receiveActivity,
  receiveDelta,
  receiveSnapshot,
  subscribeVoice,
  voiceEvents,
  type VoiceSyncState,
  type VoiceTransport,
} from "./voiceSync";

const member: ChannelMember = {
  id: "mock:1:42", nickname: "Alice", isSelf: false, talkStatus: "silent",
  inputMuted: true, outputMuted: true, inputHardwareDisabled: false, away: false,
  isRecording: false, prioritySpeaker: false, talkStartedAtMs: 1,
  lastTalkEndedAtMs: 2, avatarHash: "hash", avatarUrl: "avatar",
};
const snapshot: VoiceSnapshot = {
  sessionId: "9007199254740993", source: "mock", connectionId: "9007199254740997",
  selfClientId: "42", syncState: "ready", revision: 10, serverName: "Mock",
  channelId: "1", channelName: "Mock channel", members: [member], updatedAtMs: 1,
};
const delta: VoiceDeltaEvent = {
  sessionId: snapshot.sessionId, revision: snapshot.revision, sequence: 1,
  kind: "member_updated", memberId: member.id,
  patch: { inputMuted: false, talkStartedAtMs: null, avatarHash: null }, timestampMs: 3,
};
const activity: ChannelActivityEvent = {
  eventId: "1", sessionId: snapshot.sessionId, source: "mock", kind: "join",
  memberId: member.id, nickname: member.nickname, reason: "entered", timestampMs: 3,
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function harness() {
  type Checkpoint = Awaited<ReturnType<VoiceTransport["getSnapshot"]>>;
  const requests: ReturnType<typeof deferred<Checkpoint>>[] = [];
  const wire = new EventTarget();
  const registered: string[] = [];
  const stop = vi.fn();
  const transport: VoiceTransport = {
    async listen(name, handler) {
      registered.push(name);
      const listener = (event: Event) => {
        if (event instanceof CustomEvent) handler(event.detail);
      };
      wire.addEventListener(name, listener);
      return () => {
        wire.removeEventListener(name, listener);
        stop();
      };
    },
    getSnapshot: vi.fn(() => {
      const request = deferred<Checkpoint>();
      requests.push(request);
      return request.promise;
    }),
  };
  const states: VoiceSyncState[] = [];
  const onError = vi.fn();
  const subscription = subscribeVoice(transport, (state) => states.push(state), onError);
  const emit = (name: string, detail: unknown) => wire.dispatchEvent(new CustomEvent(name, { detail }));
  return { requests, registered, states, subscription, stop, onError, emit };
}

describe("voice sync", () => {
  it("registers listeners before querying and replays only newer buffered deltas", async () => {
    const h = harness();
    h.emit(voiceEvents.delta, delta);
    expect(h.requests).toHaveLength(0);
    await vi.waitFor(() => expect(h.requests).toHaveLength(1));
    expect(h.registered).toEqual(Object.values(voiceEvents));
    h.emit(voiceEvents.delta, { ...delta, sequence: 2, patch: { avatarUrl: null } });
    h.emit(voiceEvents.delta, { ...delta, sequence: 3, patch: { nickname: "Bob" } });
    h.requests[0].resolve({
      snapshot: { ...snapshot, members: [{ ...member, inputMuted: true, talkStartedAtMs: 12 }] },
      sequence: 1,
    });
    await h.subscription.ready;
    expect(h.states).toHaveLength(1);
    expect(h.states[0].sequence).toBe(3);
    expect(h.states[0].snapshot?.members).toEqual([
      { ...member, talkStartedAtMs: 12, avatarUrl: null, nickname: "Bob" },
    ]);
  });

  it("keeps the single-session subscriber isolated from collection IPC", async () => {
    const h = harness();
    await vi.waitFor(() => expect(h.requests).toHaveLength(1));
    h.requests[0].resolve({ snapshot, sequence: 0 });
    await h.subscription.ready;

    const key = { source: "mock", connectionId: "2" };
    const version = { viewEpoch: "1", collectionRevision: "3" };
    h.emit(voiceEvents.snapshot, { ...version, group: { key, snapshot, sequence: "0" } });
    h.emit(voiceEvents.delta, { ...delta, ...version, key, revision: "10", sequence: "1" });
    h.emit(voiceEvents.activity, { ...activity, ...version, key });
    expect(h.requests).toHaveLength(1);
    expect(h.states).toHaveLength(1);
    expect(h.onError).not.toHaveBeenCalled();

    h.emit(voiceEvents.delta, delta);
    h.emit(voiceEvents.activity, activity);
    expect(h.states.at(-1)?.sequence).toBe(1);
    expect(h.states.at(-1)?.activities).toEqual([activity]);
    h.subscription.dispose();
  });

  it("merges absence, false and null and ignores repeated or stale deltas", () => {
    const ready = receiveSnapshot(initialVoiceState, snapshot);
    const next = receiveDelta(ready, delta);
    expect(next?.snapshot?.members[0]).toEqual({
      ...member, inputMuted: false, talkStartedAtMs: null, avatarHash: null,
    });
    expect(next?.sequence).toBe(1);
    expect(receiveDelta(next!, { ...delta, patch: { inputMuted: true } })).toBe(next);
    expect(receiveDelta(next!, { ...delta, revision: 9, sequence: 3 })).toBe(next);
  });

  it("rejects old and duplicate snapshots without resetting sequence", () => {
    const next = receiveDelta(receiveSnapshot(initialVoiceState, snapshot), delta)!;
    expect(receiveSnapshot(next, snapshot)).toBe(next);
    expect(receiveSnapshot(next, { ...snapshot, revision: 9 })).toBe(next);
    const older = { ...snapshot, sessionId: "9007199254740992", revision: 100 };
    expect(receiveSnapshot(next, older)).toBe(next);
    expect(receiveDelta(next, { ...delta, sessionId: older.sessionId, revision: 100 })).toBe(next);
  });

  it("pulls immediately on a gap and merges buffered events in order without intermediate states", async () => {
    const h = harness();
    await vi.waitFor(() => expect(h.requests).toHaveLength(1));
    h.requests[0].resolve({ snapshot, sequence: 0 });
    await h.subscription.ready;
    h.emit(voiceEvents.activity, activity);
    h.emit(voiceEvents.delta, { ...delta, sequence: 3 });
    expect(h.requests).toHaveLength(2);
    h.emit(voiceEvents.activity, { ...activity, eventId: "recovery" });
    h.emit(voiceEvents.delta, { ...delta, sequence: 5, patch: { nickname: "Bob" } });
    h.emit(voiceEvents.delta, { ...delta, sequence: 4, patch: { outputMuted: false } });

    h.requests[1].resolve({
      snapshot: { ...snapshot, members: [{ ...member, inputMuted: false }] },
      sequence: 3,
    });
    await vi.waitFor(() => expect(h.states.at(-1)?.sequence).toBe(5));
    expect(h.states.at(-1)?.snapshot?.members[0]).toEqual({
      ...member, inputMuted: false, outputMuted: false, nickname: "Bob",
    });
    expect(h.states.at(-1)?.activities).toEqual([]);
    expect(h.states.map((state) => state.sequence)).toEqual([0, 0, 0, 5]);
  });

  it("keeps a newer pushed snapshot while a stale pull is in flight", async () => {
    const h = harness();
    const newer = { ...snapshot, sessionId: "9007199254740994", revision: 11 };
    await vi.waitFor(() => expect(h.requests).toHaveLength(1));
    h.emit(voiceEvents.snapshot, newer);
    h.emit(voiceEvents.delta, { ...delta, sessionId: newer.sessionId, revision: 11 });
    h.requests[0].resolve({ snapshot, sequence: 0 });
    await h.subscription.ready;
    expect(h.states[0].sequence).toBe(1);
    expect(h.states[0].snapshot?.sessionId).toBe(newer.sessionId);
  });

  it("clears old activity on a session change and mutes syncing and invalidated snapshots", () => {
    const ready = receiveSnapshot(initialVoiceState, snapshot);
    const active = receiveActivity(ready, activity);
    expect(active.activities).toEqual([activity]);
    expect(receiveActivity(active, activity)).toBe(active);
    for (const syncState of ["syncing", "invalidated"] as const) {
      const paused = receiveSnapshot(active, { ...snapshot, revision: 11, syncState });
      expect(paused.activities).toEqual([]);
      expect(receiveActivity(paused, activity)).toBe(paused);
    }
    const next = receiveSnapshot(active, { ...snapshot, sessionId: "9007199254740994", revision: 11 });
    expect(next.activities).toEqual([]);
    expect(receiveActivity(next, activity)).toBe(next);
    expect(receiveDelta(next, delta)).toBe(next);
  });

  it("unsubscribes even when disposed before listener setup completes", async () => {
    const h = harness();
    h.subscription.dispose();
    await h.subscription.ready;
    expect(h.stop).toHaveBeenCalledTimes(3);
    expect(h.requests).toHaveLength(0);
    expect(h.states).toEqual([]);
  });

  it("rejects ready when initial getSnapshot fails and recovers cleanly on retry", async () => {
    const h = harness();
    await vi.waitFor(() => expect(h.requests).toHaveLength(1));

    const failure = new Error("snapshot ipc failed");
    h.requests[0].reject(failure);

    await expect(h.subscription.ready).rejects.toBe(failure);
    expect(h.onError).toHaveBeenCalledWith(failure);
    expect(h.states).toEqual([]);
    expect(h.stop).not.toHaveBeenCalled();

    const retryPromise = h.subscription.retry();
    await vi.waitFor(() => expect(h.requests).toHaveLength(2));
    h.requests[1].resolve({ snapshot, sequence: 0 });
    await retryPromise;

    expect(h.states).toHaveLength(1);
    expect(h.states[0].snapshot?.sessionId).toBe(snapshot.sessionId);
    expect(h.states[0].sequence).toBe(0);
  });

  it("rejects ready and cleans up listeners when listener registration fails", async () => {
    const stopFirst = vi.fn();
    const listenFailure = new Error("listen failed");
    let count = 0;
    const transport: VoiceTransport = {
      async listen() {
        count += 1;
        if (count === 1) return stopFirst;
        throw listenFailure;
      },
      getSnapshot: vi.fn(),
    };
    const onError = vi.fn();
    const subscription = subscribeVoice(transport, vi.fn(), onError);

    await expect(subscription.ready).rejects.toBe(listenFailure);
    expect(onError).toHaveBeenCalledWith(listenFailure);
    expect(stopFirst).toHaveBeenCalledTimes(1);
    expect(transport.getSnapshot).not.toHaveBeenCalled();
  });
});
