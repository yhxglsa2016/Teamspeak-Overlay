import { describe, expect, it, vi } from "vitest";
import type { OverlayStateSnapshot, VoiceOverlayRuntimeState } from "../../../types/overlay";
import type { VoiceSnapshot } from "../../../types/voice";
import { bootstrapVoiceOverlay } from "./voiceBootstrap";
import { VoiceOverlayController } from "./voiceOverlayController";
import {
  EDIT_BUTTON_HEIGHT_PX,
  EDIT_BUTTON_WIDTH_PX,
  EDIT_HEADER_HEIGHT_PX,
  EDIT_HEADER_WIDTH_PX,
  EDIT_QUICK_LOCK_BUTTON_RECT,
  EDIT_SURFACE_PADDING_PX,
  EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX,
  resolveEditSurfaceStyle,
} from "./voiceOverlayLayout";
import { type VoiceTransport } from "./voiceSync";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function makeRuntimeState(
  overrides: Partial<VoiceOverlayRuntimeState> = {},
): VoiceOverlayRuntimeState {
  return {
    ready: true,
    locked: true,
    userVisible: true,
    actuallyVisible: false,
    hasValidData: false,
    monitorId: "\\\\.\\DISPLAY1",
    logicalX: 24,
    logicalY: 24,
    physicalX: 24,
    physicalY: 24,
    width: 216,
    height: 188,
    dpi: 96,
    workAreaLogicalHeight: 1040,
    fellBackToPrimary: false,
    bgOpacity: 0.58,
    scale: 1,
    accentColor: "#22C55E",
    align: "left",
    maxVisibleUsers: 8,
    activityFeedEnabled: true,
    activityFeedDurationSec: 4,
    activations: 0,
    dragMoves: 0,
    previousForegroundPreserved: true,
    recoveries: { show: 0, foreground: 0, display: 0, dpi: 0, resume: 0, manual: 0 },
    lastRecoveryError: null,
    exStyle: "0x080800A0",
    transparent: true,
    layered: true,
    toolWindow: true,
    appWindow: false,
    noActivate: true,
    topmost: true,
    ...overrides,
  };
}

const emptySnapshot: VoiceSnapshot = {
  sessionId: "1",
  source: "none",
  connectionId: "0",
  selfClientId: null,
  syncState: "ready",
  revision: 1,
  serverName: null,
  channelId: null,
  channelName: null,
  members: [],
  updatedAtMs: 0,
};

function makeOverlaySnapshot(): OverlayStateSnapshot {
  return {
    voice: makeRuntimeState(),
    registry: [],
  };
}

describe("voice overlay bootstrap (PRD §4.1 strict ordering)", () => {
  it("never invokes overlay_ready before getSnapshot resolves and runs steps strictly in order", async () => {
    const steps: string[] = [];
    const snapshotRequest = deferred<{ snapshot: VoiceSnapshot; sequence: number }>();

    const transport: VoiceTransport = {
      async listen(name) {
        steps.push(`voice_listen:${name}`);
        return () => {};
      },
      getSnapshot: vi.fn(() => {
        steps.push("get_snapshot");
        return snapshotRequest.promise;
      }),
    };

    const controller = new VoiceOverlayController({
      transport,
      settings: { actuallyVisible: false },
      onState: vi.fn(),
      onError: vi.fn(),
    });

    const invokeOverlayReady = vi.fn(async () => {
      steps.push("overlay_ready");
      return makeOverlaySnapshot();
    });
    const onOverlayState = vi.fn();

    const handle = bootstrapVoiceOverlay({
      verifyTransparentSurface: () => {
        steps.push("verify_transparent");
      },
      listenOverlayState: async () => {
        steps.push("listen_overlay_state");
        return () => {};
      },
      startVoiceSync: () => controller.start(),
      invokeOverlayReady,
      onOverlayState,
    });

    await vi.waitFor(() => expect(transport.getSnapshot).toHaveBeenCalledTimes(1));
    // While getSnapshot is still pending, overlay_ready MUST NOT be invoked.
    expect(invokeOverlayReady).not.toHaveBeenCalled();

    snapshotRequest.resolve({ snapshot: emptySnapshot, sequence: 0 });
    await vi.waitFor(() => expect(invokeOverlayReady).toHaveBeenCalledTimes(1));

    expect(steps).toEqual([
      "verify_transparent",
      "listen_overlay_state",
      "voice_listen:voice://snapshot",
      "voice_listen:voice://delta",
      "voice_listen:voice://activity",
      "get_snapshot",
      "overlay_ready",
    ]);
    expect(onOverlayState).toHaveBeenCalledTimes(1);

    handle.dispose();
    controller.dispose();
  });

  it("defers overlay_ready on initial getSnapshot failure and retries with backoff until success", async () => {
    const requests: ReturnType<
      typeof deferred<{ snapshot: VoiceSnapshot; sequence: number }>
    >[] = [];
    const unlistenVoice = vi.fn();
    const listenOverlayState = vi.fn(async () => vi.fn());

    const transport: VoiceTransport = {
      async listen() {
        return unlistenVoice;
      },
      getSnapshot: vi.fn(() => {
        const req = deferred<{ snapshot: VoiceSnapshot; sequence: number }>();
        requests.push(req);
        return req.promise;
      }),
    };

    const controller = new VoiceOverlayController({
      transport,
      settings: { actuallyVisible: false },
      onState: vi.fn(),
      onError: vi.fn(),
    });

    const scheduled: { delayMs: number; callback: () => void }[] = [];
    const invokeOverlayReady = vi.fn(async () => makeOverlaySnapshot());
    const onError = vi.fn();

    const handle = bootstrapVoiceOverlay({
      verifyTransparentSurface: () => {},
      listenOverlayState,
      startVoiceSync: () => controller.start(),
      invokeOverlayReady,
      onOverlayState: vi.fn(),
      onError,
      initialRetryDelayMs: 100,
      maxRetryDelayMs: 400,
      setTimeout: (callback, delayMs) => {
        scheduled.push({ callback, delayMs });
        return scheduled.length;
      },
      clearTimeout: vi.fn(),
    });

    // Attempt 1 fails on getSnapshot.
    await vi.waitFor(() => expect(requests).toHaveLength(1));
    requests[0].reject(new Error("transient snapshot error"));

    await vi.waitFor(() => expect(scheduled).toHaveLength(1));
    expect(scheduled[0].delayMs).toBe(100);
    expect(invokeOverlayReady).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledWith("voice_sync", expect.any(Error));
    // Failed controller.start() cleans up the 3 voice listeners before retry.
    expect(unlistenVoice).toHaveBeenCalledTimes(3);

    // Attempt 2 fails too -> exponential backoff increases to 200ms.
    scheduled[0].callback();
    await vi.waitFor(() => expect(requests).toHaveLength(2));
    requests[1].reject(new Error("second error"));
    await vi.waitFor(() => expect(scheduled).toHaveLength(2));
    expect(scheduled[1].delayMs).toBe(200);
    expect(invokeOverlayReady).not.toHaveBeenCalled();

    // Attempt 3 succeeds -> overlay_ready is finally called, and overlay://state was registered only once.
    scheduled[1].callback();
    await vi.waitFor(() => expect(requests).toHaveLength(3));
    requests[2].resolve({ snapshot: emptySnapshot, sequence: 0 });
    await vi.waitFor(() => expect(invokeOverlayReady).toHaveBeenCalledTimes(1));
    expect(listenOverlayState).toHaveBeenCalledTimes(1);

    handle.dispose();
    controller.dispose();
  });

  it("cancels scheduled retry and skips overlay_ready when disposed mid-flight", async () => {
    const req = deferred<{ snapshot: VoiceSnapshot; sequence: number }>();
    const transport: VoiceTransport = {
      async listen() {
        return () => {};
      },
      getSnapshot: vi.fn(() => req.promise),
    };
    const controller = new VoiceOverlayController({
      transport,
      settings: { actuallyVisible: false },
      onState: vi.fn(),
    });
    const invokeOverlayReady = vi.fn(async () => makeOverlaySnapshot());
    const unlistenOverlay = vi.fn();

    const handle = bootstrapVoiceOverlay({
      verifyTransparentSurface: () => {},
      listenOverlayState: async () => unlistenOverlay,
      startVoiceSync: () => controller.start(),
      invokeOverlayReady,
      onOverlayState: vi.fn(),
    });

    await vi.waitFor(() => expect(transport.getSnapshot).toHaveBeenCalledTimes(1));
    handle.dispose();
    controller.dispose();
    req.resolve({ snapshot: emptySnapshot, sequence: 0 });

    await Promise.resolve();
    await Promise.resolve();
    expect(unlistenOverlay).toHaveBeenCalledTimes(1);
    expect(invokeOverlayReady).not.toHaveBeenCalled();
  });
});

describe("voice overlay edit layout constants & accent surface (P1-01 / P2-02)", () => {
  it("keeps deterministic quick-lock button geometry aligned 1:1 with Rust Win32 hit rect", () => {
    expect(EDIT_SURFACE_PADDING_PX).toBe(8);
    expect(EDIT_HEADER_WIDTH_PX).toBe(200);
    expect(EDIT_HEADER_HEIGHT_PX).toBe(24);
    expect(EDIT_BUTTON_WIDTH_PX).toBe(68);
    expect(EDIT_BUTTON_HEIGHT_PX).toBe(20);
    expect(EDIT_WINDOW_MIN_LOGICAL_WIDTH_PX).toBe(216);
    expect(EDIT_QUICK_LOCK_BUTTON_RECT).toEqual({
      x: 140,
      y: 10,
      width: 68,
      height: 20,
    });
  });

  it("derives edit surface backdrop and dashed outline from user accent color", () => {
    expect(resolveEditSurfaceStyle("#38BDF8")).toEqual({
      backgroundColor: "rgba(56, 189, 248, 0.05)",
      outline: "1.5px dashed rgba(56, 189, 248, 0.9)",
      outlineOffset: "-2px",
      borderRadius: "10px",
    });

    // Invalid hex falls back cleanly to default emerald accent.
    expect(resolveEditSurfaceStyle("invalid")).toEqual({
      backgroundColor: "rgba(34, 197, 94, 0.05)",
      outline: "1.5px dashed rgba(34, 197, 94, 0.9)",
      outlineOffset: "-2px",
      borderRadius: "10px",
    });
  });
});
