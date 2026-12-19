import { expect, test } from "vitest";

import {
  ACTIVE_SOURCE_ORDER,
  RECONNECTING_PLACEHOLDER_TTL_MS,
  canonicalActiveSources,
  compareDecimalU64,
  compareVoiceCollectionVersion,
  compareVoiceGroupCursor,
  isVoiceGroupCursorNewer,
  normalizeMicEvidence,
  parseDecimalU64,
  projectLegacyActiveSource,
} from "./voice";
import type {
  ChannelActivityEvent,
  ChannelMember,
  ConnectionKey,
  MicEvidence,
  SetVoiceConnectionHiddenRequest,
  SourceStatus,
  VoiceActivityEvent,
  VoiceCollectionDeltaEvent,
  VoiceCollectionEvent,
  VoiceCollectionGroup,
  VoiceCollectionGroupSnapshot,
  VoiceCollectionLayout,
  VoiceCollectionRemovalBarrier,
  VoiceCollectionSnapshot,
  VoiceConnectionStatus,
  VoiceConnectionsSnapshot,
  VoiceDeltaEvent,
  VoiceGroupRecoveryRequest,
  VoiceGroupRecoveryResponse,
  VoiceSnapshot,
  VoiceVersionCounters,
} from "./voice";

function member(id: string, isSelf: boolean): ChannelMember {
  return {
    id,
    nickname: id,
    isSelf,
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
  };
}

function connectionKey(source: ConnectionKey["source"], connectionId: string): ConnectionKey {
  return { source, connectionId };
}

test("activeSources uses the fixed TS6 -> TS3 -> Mock order and legacy projection", () => {
  expect(ACTIVE_SOURCE_ORDER).toEqual(["ts6", "ts3", "mock"]);
  expect(
    canonicalActiveSources(["mock", "none", "ts3", "ts6", "ts3", "mock", "none"]),
  ).toEqual(["ts6", "ts3", "mock"]);
  expect(canonicalActiveSources(["none"])).toEqual([]);
  expect(projectLegacyActiveSource(["ts3", "mock"])).toBe("ts3");
  expect(projectLegacyActiveSource([])).toBe("none");
  expect(projectLegacyActiveSource(["none"])).toBe("none");
});

test("decimal u64 helpers reject non-canonical values and compare numerically", () => {
  expect(parseDecimalU64("0")).toBe(0n);
  expect(parseDecimalU64("10")).toBe(10n);
  expect(parseDecimalU64("18446744073709551615")).toBe(18446744073709551615n);
  for (const invalid of [
    "",
    "00",
    "01",
    "+1",
    "-1",
    "1.0",
    " 1",
    "18446744073709551616",
    "9007199254740993.0",
  ]) {
    expect(parseDecimalU64(invalid), invalid).toBeNull();
  }
  // 字典序下 "10" < "9"，数值比较必须相反
  expect(compareDecimalU64("10", "9")).toBeGreaterThan(0);
  expect(compareDecimalU64("9007199254740993", "9007199254740992")).toBeGreaterThan(0);
  expect(compareDecimalU64("18446744073709551615", "18446744073709551615")).toBe(0);
  expect(compareDecimalU64("2", "10")).toBeLessThan(0);
  expect(() => compareDecimalU64("01", "2")).toThrow(RangeError);
  expect(() => compareDecimalU64("2", "+3")).toThrow(RangeError);

  expect(
    compareVoiceCollectionVersion(
      { viewEpoch: "10", collectionRevision: "0" },
      { viewEpoch: "9", collectionRevision: "18446744073709551615" },
    ),
  ).toBeGreaterThan(0);
  expect(
    compareVoiceGroupCursor(
      { sessionId: "9007199254740993", revision: "1", sequence: "1" },
      { sessionId: "9007199254740992", revision: "9", sequence: "9" },
    ),
  ).toBeGreaterThan(0);
  const current = { sessionId: "10", revision: "2", sequence: "8" };
  const newer = { sessionId: "10", revision: "2", sequence: "10" };
  expect(compareVoiceGroupCursor(newer, current)).toBeGreaterThan(0);
  expect(isVoiceGroupCursorNewer(newer, current)).toBe(true);
  expect(isVoiceGroupCursorNewer(current, newer)).toBe(false);
});

test("mic evidence defaults missing or invalid values to none and never true", () => {
  const cases: unknown[] = [undefined, null, true, false, 1, 0, "", "unknown", {}];
  for (const value of cases) {
    const evidence: MicEvidence = normalizeMicEvidence(value);
    expect(evidence).toBe("none");
    expect(evidence === ("high" as string)).toBe(false);
  }
  expect(normalizeMicEvidence("high")).toBe("high");
  expect(normalizeMicEvidence("medium")).toBe("medium");
  expect(normalizeMicEvidence("none")).toBe("none");
  expect(RECONNECTING_PLACEHOLDER_TTL_MS).toBe(2000);
});

test("SourceStatus wire shape supports mixed sources and distinct TS3 versions", () => {
  const status: SourceStatus = {
    mode: "auto",
    activeSource: "ts6",
    activeSources: ["ts6", "ts3"],
    ts6: {
      authState: "ready",
      inServer: true,
      ready: true,
      readyConnectionCount: 2,
      syncing: true,
      lastError: null,
    },
    ts3: {
      port: 23579,
      serverListening: true,
      pluginConnected: true,
      pluginAuthenticated: true,
      inServer: true,
      syncing: true,
      ready: true,
      readyConnectionCount: 1,
      pluginVersion: "1.4.2",
      bridgeProtocolVersion: 2,
      lastError: null,
    },
    mockEnabled: false,
  };
  const wire = JSON.parse(JSON.stringify(status)) as SourceStatus;
  expect(wire).toEqual(status);
  expect(wire.activeSources).toEqual(["ts6", "ts3"]);
  expect(wire.activeSource).toBe(projectLegacyActiveSource(wire.activeSources));
  expect(wire.ts6.readyConnectionCount).toBe(2);
  expect(wire.ts6.ready).toBe(true);
  expect(wire.ts6.syncing).toBe(true);
  expect(wire.ts3.readyConnectionCount).toBe(1);
  expect(wire.ts3.pluginVersion).toBe("1.4.2");
  expect(wire.ts3.bridgeProtocolVersion).toBe(2);
  const legacyProjection: SourceStatus = { ...status, activeSources: [], activeSource: "none" };
  expect(legacyProjection.activeSource).toBe("none");
});

test("collection snapshot encodes all five versions as decimal strings with camelCase fields", () => {
  const ts6Key = connectionKey("ts6", "9007199254740993");
  const ts3Key = connectionKey("ts3", "11");
  const readySnapshot: VoiceCollectionGroupSnapshot = {
    sessionId: "18446744073709551615",
    source: "ts6",
    connectionId: ts6Key.connectionId,
    selfClientId: "42",
    syncState: "ready",
    revision: "9007199254740995",
    serverName: "Main",
    channelId: "100",
    channelName: "Lobby",
    members: [member("ts6:9007199254740993:42", true)],
    updatedAtMs: 1000,
  };
  const placeholderSnapshot: VoiceCollectionGroupSnapshot = {
    sessionId: "8",
    source: "ts3",
    connectionId: ts3Key.connectionId,
    selfClientId: null,
    syncState: "invalidated",
    revision: "1",
    serverName: null,
    channelId: null,
    channelName: null,
    members: [],
    updatedAtMs: 2000,
  };
  const groups: VoiceCollectionGroup[] = [
    {
      key: ts6Key,
      snapshot: readySnapshot,
      sequence: "7007199254740997",
      micEvidence: "high",
      reconnecting: false,
    },
    {
      key: ts3Key,
      snapshot: placeholderSnapshot,
      sequence: "0",
      micEvidence: "none",
      reconnecting: true,
    },
  ];
  const layout: VoiceCollectionLayout = {
    multiServer: {
      enabled: true,
      maxVisibleServers: 3,
      maxVisibleUsersPerGroup: 5,
      maxVisibleUsersTotal: 12,
    },
    maxVisibleUsers: 8,
    scale: 1,
    activityFeedEnabled: true,
    overflowServerCount: 1,
    heightPriorityKeys: [ts6Key, ts3Key],
  };
  const collection: VoiceCollectionSnapshot = {
    viewEpoch: "3",
    collectionRevision: "12",
    groups,
    layout,
  };
  const wire = JSON.parse(JSON.stringify(collection)) as VoiceCollectionSnapshot;
  expect(wire).toEqual(collection);
  expect(wire.viewEpoch).toBe("3");
  expect(wire.collectionRevision).toBe("12");
  expect(wire.groups[0].snapshot.sessionId).toBe("18446744073709551615");
  expect(wire.groups[0].snapshot.revision).toBe("9007199254740995");
  expect(wire.groups[0].sequence).toBe("7007199254740997");
  expect(wire.groups[0].key.connectionId).toBe("9007199254740993");
  expect(wire.groups[0].micEvidence).toBe("high");
  expect(wire.groups[0].reconnecting).toBe(false);
  expect(wire.groups[1].snapshot.syncState).toBe("invalidated");
  expect(wire.groups[1].snapshot.members).toEqual([]);
  expect(wire.groups[1].micEvidence).toBe("none");
  expect(wire.groups[1].reconnecting).toBe(true);
  expect(wire.layout.multiServer.maxVisibleUsersTotal).toBe(12);
  expect(wire.layout.overflowServerCount).toBe(1);
  expect(wire.layout.heightPriorityKeys.map((key) => key.connectionId)).toEqual([
    "9007199254740993",
    "11",
  ]);
  for (const snake of [
    "view_epoch",
    "collection_revision",
    "mic_evidence",
    "overflow_server_count",
    "height_priority_keys",
  ]) {
    expect(wire).not.toHaveProperty(snake);
  }

  const event: VoiceCollectionEvent = {
    viewEpoch: wire.viewEpoch,
    collectionRevision: wire.collectionRevision,
    keys: wire.groups.map((group) => group.key),
    addedGroups: [],
    updatedGroups: [wire.groups[1]],
    layout: wire.layout,
  };
  expect(JSON.parse(JSON.stringify(event))).toEqual(event);
});

test("collection delta, activity routing and v1.0 structures stay compatible", () => {
  const key = connectionKey("ts6", "2");
  const counters: VoiceVersionCounters = {
    viewEpoch: "1",
    collectionRevision: "2",
    sessionId: "3",
    revision: "4",
    sequence: "5",
  };
  expect(Object.keys(counters)).toEqual([
    "viewEpoch",
    "collectionRevision",
    "sessionId",
    "revision",
    "sequence",
  ]);

  const delta: VoiceCollectionDeltaEvent = {
    viewEpoch: "1",
    collectionRevision: "2",
    key,
    sessionId: "3",
    revision: "4",
    sequence: "5",
    kind: "group_updated",
    source: "ts6",
    serverLabel: "主服",
    micEvidence: "medium",
    timestampMs: 6,
  };
  const deltaWire = JSON.parse(JSON.stringify(delta)) as VoiceCollectionDeltaEvent;
  expect(deltaWire.kind).toBe("group_updated");
  expect(deltaWire.key).toEqual({ source: "ts6", connectionId: "2" });
  expect(deltaWire).not.toHaveProperty("memberId");
  expect(deltaWire.micEvidence).toBe("medium");

  const legacySnapshot: VoiceSnapshot = {
    sessionId: "7",
    source: "ts6",
    connectionId: "2",
    selfClientId: "42",
    syncState: "ready",
    revision: 10,
    serverName: "Main",
    channelId: "100",
    channelName: "Lobby",
    members: [member("ts6:2:42", true)],
    updatedAtMs: 1,
  };
  expect(typeof legacySnapshot.revision).toBe("number");

  const legacyDelta: VoiceDeltaEvent = {
    sessionId: "7",
    revision: 10,
    sequence: 1,
    kind: "talk_changed",
    memberId: "ts6:2:42",
    patch: { talkStatus: "talking" },
    timestampMs: 2,
  };
  const routedDelta: VoiceDeltaEvent = {
    ...legacyDelta,
    viewEpoch: "1",
    collectionRevision: "2",
    connectionKey: key,
    source: "ts6",
    serverLabel: "主服",
  };
  expect(routedDelta.revision).toBe(10);
  expect(routedDelta.viewEpoch).toBe("1");
  expect(routedDelta.connectionKey).toEqual(key);
  expect(JSON.parse(JSON.stringify(legacyDelta))).toEqual(legacyDelta);

  const legacyActivity: VoiceActivityEvent = {
    eventId: "e1",
    sessionId: "7",
    source: "ts6",
    kind: "join",
    memberId: "ts6:2:42",
    nickname: "Alice",
    reason: "joined",
    timestampMs: 3,
  };
  const routedActivity: ChannelActivityEvent = {
    ...legacyActivity,
    viewEpoch: "1",
    collectionRevision: "2",
    connectionKey: key,
    revision: "4",
    sequence: "5",
    serverLabel: "主服",
  };
  expect(routedActivity.serverLabel).toBe("主服");
  expect(routedActivity.revision).toBe("4");
  expect(routedActivity.sequence).toBe("5");
  expect(JSON.parse(JSON.stringify(legacyActivity))).toEqual(legacyActivity);
});

test("recovery tokens, removal barriers and connection projection are read-only and secret-free", () => {
  const key = connectionKey("ts3", "11");
  const request: VoiceGroupRecoveryRequest = {
    token: "9",
    viewEpoch: "3",
    collectionRevision: "7",
    key,
    admission: "4",
    knownCursor: { sessionId: "10", revision: "2", sequence: "8" },
  };
  const response: VoiceGroupRecoveryResponse = {
    token: "9",
    viewEpoch: "3",
    collectionRevision: "7",
    key,
    admission: "4",
    group: null,
  };
  expect(request.key).toEqual({ source: "ts3", connectionId: "11" });
  expect(response.group).toBeNull();
  expect(
    compareVoiceGroupCursor(
      { sessionId: "11", revision: "0", sequence: "0" },
      request.knownCursor,
    ),
  ).toBeGreaterThan(0);

  const barrier: VoiceCollectionRemovalBarrier = {
    viewEpoch: "3",
    key,
    removalCollectionRevision: "8",
  };
  expect(JSON.parse(JSON.stringify(barrier))).toEqual(barrier);

  const connections: VoiceConnectionStatus[] = [
    {
      key: connectionKey("ts6", "10"),
      serverName: null,
      inServer: true,
      syncState: "ready",
      selected: true,
      hidden: false,
      reconnecting: false,
    },
    {
      key: connectionKey("ts3", "2"),
      serverName: "备用服",
      inServer: false,
      syncState: "invalidated",
      selected: false,
      hidden: true,
      reconnecting: true,
    },
  ];
  const snapshot: VoiceConnectionsSnapshot = { connections };
  const wire = JSON.parse(JSON.stringify(snapshot)) as VoiceConnectionsSnapshot;
  expect(wire).toEqual(snapshot);
  expect(wire.connections[0].serverName).toBeNull();
  const serialized = JSON.stringify(wire);
  for (const forbidden of ["serverUid", "server_uid", "address", "transportId"]) {
    expect(serialized).not.toContain(forbidden);
  }
  const hiddenRequest: SetVoiceConnectionHiddenRequest = {
    key: connectionKey("mock", "1"),
    hidden: true,
  };
  expect(hiddenRequest).toEqual({ key: { source: "mock", connectionId: "1" }, hidden: true });
});
