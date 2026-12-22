import { expect, test } from "vitest";

import { createDefaultConfig, type AppConfig, type AppConfigPatch, type VoiceOverlayConfig } from "../../types/config";
import type { MockRuntimeState } from "../../types/mock";
import type { VoiceOverlayRuntimeState } from "../../types/overlay";
import type { SourceStatus, Ts6AuthState } from "../../types/voice";
import {
  ACCENT_PRESETS,
  CONFIG_PATCH_DEBOUNCE_MS,
  ConfigPatchScheduler,
  DATA_SOURCE_MODE_OPTIONS,
  MOCK_MANUAL_ACTIONS,
  MOCK_PRESET_BUTTONS,
  MOCK_SCRIPT_BUTTONS,
  PREFERRED_SOURCE_OPTIONS,
  TS6_AUTH_LABELS,
  TS6_REPAIR_AWAITING_HINT,
  TS6_REPAIR_BUSY_LABEL,
  TS6_REPAIR_BUTTON_LABEL,
  TS6_REVOKE_GUIDANCE,
  accentCssVariables,
  applyConfigPatch,
  clampActivityFeedDurationSec,
  clampBgOpacity,
  clampMaxVisibleUsers,
  clampScale,
  createDataSourcePatch,
  createVoicePatch,
  deriveNavBadges,
  deriveSharedOverlayStatus,
  describeActiveSource,
  describeMockState,
  describeTs6Status,
  hexToRgb,
  mergeConfigPatch,
  mockStatusPill,
  normalizeHexColor,
  parseOptionalSeed,
  describeTs3Status,
  ts6StatusPill,
  validatePorts,
  validatePortText,
  withDataSourceMode,
  withPorts,
  withPreferredSource,
  withVoicePatch,
} from "./settingsModel";

type SourceStatusOverrides = Partial<Omit<SourceStatus, "ts6" | "ts3">> & {
  ts6?: Partial<SourceStatus["ts6"]>;
  ts3?: Partial<SourceStatus["ts3"]>;
};

function makeSourceStatus(overrides: SourceStatusOverrides = {}): SourceStatus {
  const base: SourceStatus = {
    mode: "auto",
    activeSource: "none",
    activeSources: overrides.activeSource && overrides.activeSource !== "none" ? [overrides.activeSource] : [],
    ts6: {
      authState: "disconnected",
      inServer: false,
      ready: false,
      readyConnectionCount: 0,
      syncing: false,
      lastError: null,
    },
    ts3: {
      port: 23579,
      syncing: false,
      serverListening: false,
      pluginConnected: false,
      pluginAuthenticated: false,
      inServer: false,
      ready: false,
      readyConnectionCount: 0,
      pluginVersion: null,
      bridgeProtocolVersion: null,
      lastError: null,
    },
    mockEnabled: false,
  };
  const { ts6, ts3, ...rest } = overrides;
  return {
    ...base,
    ...rest,
    ts6: { ...base.ts6, ...ts6 },
    ts3: { ...base.ts3, ...ts3 },
  };
}

function makeMockState(overrides: Partial<MockRuntimeState> = {}): MockRuntimeState {
  return {
    enabled: false,
    activePreset: null,
    activeScript: null,
    scriptRunning: false,
    randomRunning: false,
    randomSeed: null,
    sessionId: null,
    scripts: [
      { id: "s01", name: "S01 · 12 人快速轮流插话", description: "", stepCount: 8 },
      { id: "showcase", name: "综合演示剧本", description: "", stepCount: 20 },
    ],
    ...overrides,
  };
}

function makeOverlay(
  overrides: Partial<VoiceOverlayRuntimeState> = {},
): VoiceOverlayRuntimeState {
  return {
    ready: true,
    locked: true,
    userVisible: true,
    actuallyVisible: false,
    hasValidData: false,
    monitorId: null,
    logicalX: 24,
    logicalY: 24,
    physicalX: 32,
    physicalY: 32,
    width: 120,
    height: 80,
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
    previousForegroundPreserved: null,
    recoveries: { show: 0, foreground: 0, display: 0, dpi: 0, resume: 0, manual: 0 },
    lastRecoveryError: null,
    exStyle: "0x0",
    transparent: true,
    layered: true,
    toolWindow: true,
    appWindow: false,
    noActivate: true,
    topmost: true,
    ...overrides,
  };
}

test("normalizes and validates #RRGGBB accent colors", () => {
  expect(normalizeHexColor("#22c55e")).toEqual({ ok: true, value: "#22C55E" });
  expect(normalizeHexColor("  #aBc123  ")).toEqual({ ok: true, value: "#ABC123" });
  for (const invalid of ["", "#FFF", "22C55E", "#GGGGGG", "#1234567", "rgb(1,2,3)"]) {
    const result = normalizeHexColor(invalid);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error).toContain("RRGGBB");
  }
  expect(hexToRgb("#38BDF8")).toEqual({ r: 56, g: 189, b: 248 });
  expect(hexToRgb("bad")).toBeNull();
  expect(accentCssVariables("#38bdf8")).toEqual({
    accent: "#38BDF8",
    accentRgb: "56, 189, 248",
  });
  expect(accentCssVariables("bad")).toEqual({
    accent: "#22C55E",
    accentRgb: "34, 197, 94",
  });
});

test("clamps numeric settings into backend-valid ranges", () => {
  expect(clampMaxVisibleUsers(1)).toBe(3);
  expect(clampMaxVisibleUsers(99)).toBe(20);
  expect(clampMaxVisibleUsers(8.4)).toBe(8);
  expect(clampMaxVisibleUsers(Number.NaN)).toBe(8);

  expect(clampBgOpacity(-1)).toBe(0);
  expect(clampBgOpacity(1.5)).toBe(0.9);
  expect(clampBgOpacity(0.584)).toBe(0.58);

  expect(clampScale(0.1)).toBe(0.75);
  expect(clampScale(3)).toBe(1.5);
  expect(clampScale(1.234)).toBe(1.23);

  expect(clampActivityFeedDurationSec(1)).toBe(2);
  expect(clampActivityFeedDurationSec(11)).toBe(10);
  expect(clampActivityFeedDurationSec(4.6)).toBe(5);
});

test("validates ports including range and cross-field conflict", () => {
  expect(validatePortText(" 5899 ")).toEqual({ ok: true, value: 5899 });
  expect(validatePortText("1024")).toEqual({ ok: true, value: 1024 });
  expect(validatePortText("65535")).toEqual({ ok: true, value: 65535 });

  expect(validatePortText("1023").ok).toBe(false);
  expect(validatePortText("65536").ok).toBe(false);
  expect(validatePortText("").ok).toBe(false);
  expect(validatePortText("12ab").ok).toBe(false);
  expect(validatePortText("5899.5").ok).toBe(false);

  expect(validatePorts("5899", "23579")).toEqual({
    ok: true,
    ts6Port: 5899,
    ts3Port: 23579,
  });
  const conflict = validatePorts("23579", "23579");
  expect(conflict).toEqual({ ok: false, error: "TS6 端口与 TS3 Bridge 端口不能相同" });
  const badTs6 = validatePorts("80", "23579");
  expect(badTs6.ok).toBe(false);
  if (!badTs6.ok) expect(badTs6.error).toContain("TS6 端口无效");
  const badTs3 = validatePorts("5899", "70000");
  expect(badTs3.ok).toBe(false);
  if (!badTs3.ok) expect(badTs3.error).toContain("TS3 Bridge 端口无效");
});

test("parses optional deterministic random seeds", () => {
  expect(parseOptionalSeed("")).toEqual({ ok: true, value: null });
  expect(parseOptionalSeed("  42 ")).toEqual({ ok: true, value: 42 });
  expect(parseOptionalSeed("0")).toEqual({ ok: true, value: 0 });
  expect(parseOptionalSeed("-1").ok).toBe(false);
  expect(parseOptionalSeed("abc").ok).toBe(false);
  expect(parseOptionalSeed("999999999999999999999").ok).toBe(false);
});

test("builds immutable AppConfig patches without dropping unrelated fields", () => {
  const base = createDefaultConfig();
  const snapshot = JSON.stringify(base);

  const withMode = withDataSourceMode(base, "ts6");
  expect(withMode.dataSource.mode).toBe("ts6");
  expect(base.dataSource.mode).toBe("auto");

  const withPreferred = withPreferredSource(base, "ts3");
  expect(withPreferred.dataSource.defaultPreferred).toBe("ts3");

  const withNewPorts = withPorts(base, 6000, 24000);
  expect(withNewPorts.dataSource).toEqual({
    ...base.dataSource,
    ts6Port: 6000,
    ts3BridgePort: 24000,
  });

  const withVoice = withVoicePatch(base, {
    maxVisibleUsers: 10,
    accentColor: "#A78BFA",
    align: "right",
  });
  expect(withVoice.overlays.voice.maxVisibleUsers).toBe(10);
  expect(withVoice.overlays.voice.accentColor).toBe("#A78BFA");
  expect(withVoice.overlays.voice.align).toBe("right");
  expect(withVoice.overlays.lyrics).toEqual(base.overlays.lyrics);
  expect(withVoice.system).toEqual(base.system);
  expect(withVoice.schemaVersion).toBe(base.schemaVersion);

  expect(JSON.stringify(base)).toBe(snapshot);
  expect(withVoice.overlays.voice).not.toBe(base.overlays.voice);
});

test("builds whitelisted field patches without runtime position or visibility fields", () => {
  const base = createDefaultConfig();
  const snapshot = JSON.stringify(base);

  const voiceFromPage = createVoicePatch({
    bgOpacity: 0.42,
    visible: false,
    x: 999,
    y: -200,
    monitorId: "secondary",
    locked: true,
  } as Partial<VoiceOverlayConfig> & { locked?: boolean });
  expect(voiceFromPage).toEqual({ overlays: { voice: { bgOpacity: 0.42 } } });
  expect(voiceFromPage.overlays?.voice).not.toHaveProperty("visible");
  expect(voiceFromPage.overlays?.voice).not.toHaveProperty("x");
  expect(voiceFromPage.overlays?.voice).not.toHaveProperty("y");
  expect(voiceFromPage.overlays?.voice).not.toHaveProperty("monitorId");
  expect(voiceFromPage.overlays?.voice).not.toHaveProperty("locked");

  const legacyFields = {
    mode: "ts6" as const,
    ts6Port: 6000,
    ts3BridgePort: 24000,
  };
  const dataSourcePatch = createDataSourcePatch(legacyFields);
  expect(dataSourcePatch).toEqual({
    dataSource: { mode: "ts6", ts6Port: 6000 },
  });

  const merged = mergeConfigPatch(voiceFromPage, dataSourcePatch);
  expect(merged).toEqual({
    dataSource: { mode: "ts6", ts6Port: 6000 },
    overlays: { voice: { bgOpacity: 0.42 } },
  });

  const applied = applyConfigPatch(base, merged);
  expect(applied.dataSource.mode).toBe("ts6");
  expect(applied.dataSource.ts6Port).toBe(6000);
  expect(applied.dataSource.ts3BridgePort).toBe(base.dataSource.ts3BridgePort);
  expect(applied.overlays.voice.bgOpacity).toBe(0.42);
  // 未出现在补丁中的运行态字段（含托盘/拖拽最新状态）保持不变。
  expect(applied.overlays.voice.visible).toBe(base.overlays.voice.visible);
  expect(applied.overlays.voice.x).toBe(base.overlays.voice.x);
  expect(applied.overlays.voice.y).toBe(base.overlays.voice.y);
  expect(applied.overlays.voice.monitorId).toBe(base.overlays.voice.monitorId);
  expect(applied.overlays.lyrics).toEqual(base.overlays.lyrics);
  expect(JSON.stringify(base)).toBe(snapshot);
});

test("coalesces continuous slider patches within the debounce window and submits once", async () => {
  const scheduled: { id: number; callback: () => void; delayMs: number; cleared: boolean }[] = [];
  let nextId = 1;
  const submitted: unknown[] = [];
  const scheduler = new ConfigPatchScheduler({
    delayMs: CONFIG_PATCH_DEBOUNCE_MS,
    submit: (patch) => {
      submitted.push(patch);
    },
    setTimeout: (callback, delayMs) => {
      const entry = { id: nextId++, callback, delayMs, cleared: false };
      scheduled.push(entry);
      return entry.id;
    },
    clearTimeout: (handle) => {
      const entry = scheduled.find((item) => item.id === handle);
      if (entry) entry.cleared = true;
    },
  });

  scheduler.enqueue(createVoicePatch({ bgOpacity: 0.5 }));
  scheduler.enqueue(createVoicePatch({ bgOpacity: 0.6 }));
  scheduler.enqueue(createVoicePatch({ scale: 1.1 }));
  scheduler.enqueue(createVoicePatch({ maxVisibleUsers: 12 }));

  expect(CONFIG_PATCH_DEBOUNCE_MS).toBe(120);
  expect(submitted).toEqual([]);
  expect(scheduled).toHaveLength(1);
  expect(scheduled[0].delayMs).toBe(120);

  scheduled[0].callback();
  await scheduler.whenIdle();

  expect(submitted).toEqual([
    {
      overlays: {
        voice: { bgOpacity: 0.6, scale: 1.1, maxVisibleUsers: 12 },
      },
    },
  ]);
  const submittedVoice = (submitted[0] as { overlays: { voice: Record<string, unknown> } })
    .overlays.voice;
  expect(submittedVoice).not.toHaveProperty("visible");
  expect(submittedVoice).not.toHaveProperty("x");
  expect(submittedVoice).not.toHaveProperty("y");
  expect(submittedVoice).not.toHaveProperty("monitorId");
  expect(scheduler.peekUnconfirmed()).toBeNull();

  // 连续两次提交按顺序串行，且等待前一次提交完成后再执行下一次。
  const order: string[] = [];
  const orderedTimers: (() => void)[] = [];
  const releaseHolder: { release: () => void } = { release: () => undefined };
  const ordered = new ConfigPatchScheduler({
    delayMs: 10,
    submit: (patch) => {
      order.push(JSON.stringify(patch));
      if (order.length === 1) {
        return new Promise<void>((resolve) => {
          releaseHolder.release = resolve;
        });
      }
    },
    setTimeout: (callback) => {
      orderedTimers.push(callback);
      return orderedTimers.length;
    },
    clearTimeout: () => undefined,
  });
  ordered.enqueue(createDataSourcePatch({ mode: "ts3" }));
  orderedTimers[0]();
  await Promise.resolve();
  expect(order).toEqual([JSON.stringify({ dataSource: { mode: "ts3" } })]);

  ordered.enqueue(createVoicePatch({ align: "right" }));
  orderedTimers[1]();
  await Promise.resolve();
  expect(order).toHaveLength(1);

  releaseHolder.release();
  await ordered.whenIdle();
  expect(order).toEqual([
    JSON.stringify({ dataSource: { mode: "ts3" } }),
    JSON.stringify({ overlays: { voice: { align: "right" } } }),
  ]);
});

test("歌词模式保存时不重新叠加先前写入失败的补丁", async () => {
  const pending: (AppConfigPatch | null)[] = [];
  const scheduler = new ConfigPatchScheduler({
    submit: (patch) => {
      pending.push(scheduler.peekUnconfirmed());
      if (patch.dataSource) throw new Error("写入失败");
    },
  });
  scheduler.enqueue(createDataSourcePatch({ mode: "ts3" }));
  const transition = scheduler.enqueue({ overlays: { lyrics: { enabled: true } } });
  const later = createVoicePatch({ scale: 1.25 });
  scheduler.enqueue(later);
  scheduler.flush();
  await transition;
  await scheduler.whenIdle();
  expect(pending).toEqual([later, later, null]);
});

test("hands the unsent settings patch to shutdown while allowing older saves to finish", async () => {
  const submitted: AppConfigPatch[] = [];
  const releaseHolder = { release: () => {} };
  const scheduler = new ConfigPatchScheduler({
    submit: (patch) => {
      submitted.push(patch);
      return new Promise<void>((resolve) => { releaseHolder.release = resolve; });
    },
    setTimeout: () => 1,
    clearTimeout: () => {},
  });
  scheduler.enqueue(createVoicePatch({ scale: 1.1 }));
  scheduler.flush();
  await Promise.resolve();
  scheduler.enqueue(createVoicePatch({ scale: 1.25 }));
  scheduler.enqueue(createDataSourcePatch({ mode: "ts3" }));
  expect(scheduler.takePendingForExit()).toEqual({
    overlays: { voice: { scale: 1.25 } },
    dataSource: { mode: "ts3" },
  });
  scheduler.enqueue(createVoicePatch({ scale: 1.5 }));
  expect(scheduler.takePendingForExit()).toBeNull();
  releaseHolder.release();
  await scheduler.whenIdle();
  expect(submitted).toEqual([{ overlays: { voice: { scale: 1.1 } } }]);
});

test("derives status pills for TS6, TS3 and Mock from real source state", () => {
  const disconnected = makeSourceStatus();
  expect(ts6StatusPill(disconnected)).toEqual({ label: "未连接", tone: "off" });
  expect(describeTs3Status(disconnected).pill).toEqual({ label: "未监听", tone: "off" });

  expect(
    ts6StatusPill(
      makeSourceStatus({
        ts6: { authState: "awaiting_approval", inServer: false, ready: false, lastError: null },
      }),
    ),
  ).toEqual({ label: "等待授权", tone: "wait" });
  expect(
    ts6StatusPill(
      makeSourceStatus({
        ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
      }),
    ),
  ).toEqual({ label: "已连接", tone: "ok" });
  expect(
    ts6StatusPill(
      makeSourceStatus({
        ts6: { authState: "rejected", inServer: false, ready: false, lastError: null },
      }),
    ),
  ).toEqual({ label: "授权被拒绝", tone: "error" });
  expect(
    ts6StatusPill(
      makeSourceStatus({
        ts6: { authState: "disconnected", inServer: false, ready: false, lastError: "超时" },
      }),
    ),
  ).toEqual({ label: "未连接", tone: "off" });
  expect(
    ts6StatusPill(
      makeSourceStatus({
        ts6: { authState: "ready", inServer: false, ready: false, lastError: null },
      }),
    ),
  ).toEqual({ label: "已授权 · 等待加入服务器", tone: "wait" });

  expect(
    describeTs3Status(
      makeSourceStatus({
        ts3: {
          port: 23579,
          syncing: false,
          serverListening: true,
          pluginConnected: false,
          pluginAuthenticated: false,
          inServer: false,
          ready: false,
          pluginVersion: null,
          lastError: null,
        },
      }),
    ).pill,
  ).toEqual({ label: "等待插件连接", tone: "wait" });
  expect(
    describeTs3Status(
      makeSourceStatus({
        ts3: {
          port: 23579,
          syncing: false,
          serverListening: true,
          pluginConnected: true,
          pluginAuthenticated: true,
          inServer: true,
          ready: true,
          pluginVersion: "1.0.0",
          lastError: null,
        },
      }),
    ).pill,
  ).toEqual({ label: "已就绪", tone: "ok" });

  expect(mockStatusPill(makeMockState())).toEqual({ label: "未启用", tone: "off" });
  expect(mockStatusPill(makeMockState({ enabled: true }))).toEqual({
    label: "运行中",
    tone: "ok",
  });
});

test("describes all nine TS6 auth states with badges guidance and repair state", () => {
  const cases: {
    authState: Ts6AuthState;
    inServer: boolean;
    ready: boolean;
    label: string;
    tone: "ok" | "wait" | "off" | "error";
    keyword: string;
  }[] = [
    {
      authState: "disconnected",
      inServer: false,
      ready: false,
      label: "未连接",
      tone: "off",
      keyword: "Remote Apps",
    },
    {
      authState: "connecting",
      inServer: false,
      ready: false,
      label: "连接中",
      tone: "wait",
      keyword: "Settings → Remote Apps",
    },
    {
      authState: "authenticating",
      inServer: false,
      ready: false,
      label: "认证中",
      tone: "wait",
      keyword: "正在验证 TS6 连接",
    },
    {
      authState: "awaiting_approval",
      inServer: false,
      ready: false,
      label: "等待授权",
      tone: "wait",
      keyword: "「允许」",
    },
    {
      authState: "authenticated",
      inServer: false,
      ready: false,
      label: "已授权",
      tone: "wait",
      keyword: "授权成功",
    },
    {
      authState: "synchronizing",
      inServer: true,
      ready: false,
      label: "同步中",
      tone: "wait",
      keyword: "同步",
    },
    {
      authState: "ready",
      inServer: true,
      ready: true,
      label: "已连接",
      tone: "ok",
      keyword: "同步完成",
    },
    {
      authState: "rejected",
      inServer: false,
      ready: false,
      label: "授权被拒绝",
      tone: "error",
      keyword: "已停止自动重试",
    },
    {
      authState: "incompatible",
      inServer: false,
      ready: false,
      label: "协议不兼容",
      tone: "error",
      keyword: "不兼容",
    },
  ];

  for (const item of cases) {
    const status = makeSourceStatus({
      activeSource: item.ready ? "ts6" : "none",
      ts6: {
        authState: item.authState,
        inServer: item.inServer,
        ready: item.ready,
        lastError: null,
      },
    });
    const details = describeTs6Status(status);
    expect(details.pill).toEqual({ label: item.label, tone: item.tone });
    expect(details.guidance).toContain(item.keyword);
    expect(details.inServer).toBe(item.inServer);
    expect(details.ready).toBe(item.ready);
    expect(details.lastError).toBeNull();
    const isAwaiting = item.authState === "awaiting_approval";
    expect(details.repair).toEqual({
      label: TS6_REPAIR_BUTTON_LABEL,
      disabled: isAwaiting,
      disabledReason: isAwaiting ? TS6_REPAIR_AWAITING_HINT : null,
      showRevokeHint: item.authState === "rejected",
    });
  }

  const awaiting = describeTs6Status(
    makeSourceStatus({
      ts6: { authState: "awaiting_approval", inServer: false, ready: false, lastError: null },
    }),
  );
  expect(awaiting.repair.disabled).toBe(true);
  expect(awaiting.repair.disabledReason).toContain("请先在 TS6 弹窗中处理当前授权请求");

  const readyDriving = describeTs6Status(
    makeSourceStatus({
      activeSource: "ts6",
      ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
    }),
  );
  expect(readyDriving.guidance).toContain("语音悬浮窗正在使用 TS6");

  const readyUnderMock = describeTs6Status(
    makeSourceStatus({
      activeSource: "mock",
      mockEnabled: true,
      ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
    }),
  );
  expect(readyUnderMock.guidance).toContain("完成，悬浮窗正在显示模拟数据");

  const readyInactiveTs3 = describeTs6Status(
    makeSourceStatus({
      activeSource: "ts3",
      ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
    }),
  );
  expect(readyInactiveTs3.guidance).toContain("完成，悬浮窗当前未使用 TS6");

  const readyManualLockedOut = describeTs6Status(
    makeSourceStatus({
      mode: "ts3",
      activeSource: "none",
      ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
    }),
  );
  expect(readyManualLockedOut.guidance).toContain("已暂停 TS6 连接");

  const readySyncing = describeTs6Status(
    makeSourceStatus({
      ts6: { authState: "ready", inServer: true, ready: false, lastError: null },
    }),
  );
  expect(readySyncing.pill).toEqual({ label: "已授权 · 同步中", tone: "wait" });

  const rejected = describeTs6Status(
    makeSourceStatus({
      ts6: {
        authState: "rejected",
        inServer: false,
        ready: false,
        lastError: "授权被撤销",
      },
    }),
    true,
  );
  expect(rejected.lastError).toBe("授权被撤销");
  expect(rejected.repair).toEqual({
    label: TS6_REPAIR_BUSY_LABEL,
    disabled: true,
    disabledReason: null,
    showRevokeHint: true,
  });
  expect(TS6_REVOKE_GUIDANCE).toContain("Settings → Remote Apps");

  const loading = describeTs6Status(null);
  expect(loading.pill).toEqual({ label: "读取中", tone: "off" });
  expect(loading.inServer).toBeNull();
  expect(loading.ready).toBeNull();
  expect(loading.repair).toEqual({
    label: TS6_REPAIR_BUTTON_LABEL,
    disabled: true,
    disabledReason: null,
    showRevokeHint: false,
  });
});

test("TS6 自动重连只切换徽章，指引不随错误信息变化", () => {
  const offline = describeTs6Status(makeSourceStatus());
  const retry = describeTs6Status(makeSourceStatus({
    ts6: { authState: "connecting", lastError: "连接超时" },
  }));
  expect(retry.guidance).toBe(offline.guidance);
  expect(retry.pill.label).not.toBe(offline.pill.label);
  expect(retry.lastError).toBe("连接超时");
  expect(retry.guidance).not.toContain("连接超时");
});

test("客户端设置使用中文授权状态，已授权和频道同步分开显示", () => {
  expect(TS6_AUTH_LABELS.disconnected).toBe("未连接");
  expect(TS6_AUTH_LABELS.awaiting_approval).toBe("等待确认");
  expect(TS6_AUTH_LABELS.synchronizing).toBe("已授权");
  expect(TS6_AUTH_LABELS.ready).toBe("已授权");
});

test("describes active data source independently from TS6 auth state", () => {
  expect(describeActiveSource(null)).toMatchObject({
    kind: "none",
    label: "读取中",
    tone: "off",
  });
  expect(
    describeActiveSource(makeSourceStatus({ activeSource: "ts6" })),
  ).toMatchObject({ kind: "ts6", label: "TS6", tone: "ok" });
  expect(
    describeActiveSource(makeSourceStatus({ activeSource: "ts3" })),
  ).toMatchObject({ kind: "ts3", label: "TS3", tone: "ok" });
  expect(
    describeActiveSource(makeSourceStatus({ activeSource: "mock", mockEnabled: true })),
  ).toMatchObject({ kind: "mock", label: "Mock 模拟预览", tone: "ok" });
  const none = describeActiveSource(
    makeSourceStatus({
      activeSource: "none",
      mode: "ts3",
      ts6: { authState: "ready", inServer: true, ready: true, lastError: null },
    }),
  );
  expect(none).toMatchObject({ kind: "none", label: "未连接", tone: "off" });
  expect(none.detail).toContain("不会自动切换");
  expect(none.detail).toContain("正在等待 TS3");
  expect(describeActiveSource(makeSourceStatus({ mode: "ts6", activeSource: "none" })).detail)
    .toContain("正在等待 TS6");
});

test("歌词模式逐次提交，失败的切换不影响后续操作范围", async () => {
  const submitted: string[] = [];
  const scheduler = new ConfigPatchScheduler({
    submit: async (patch) => {
      const mode = patch.overlays?.lyrics?.lockMode;
      if (mode) submitted.push(mode);
      if (mode === "linked") throw new Error("写入失败");
    },
  });
  const first = scheduler.enqueue({ overlays: { lyrics: { lockMode: "linked" } } });
  const second = scheduler.enqueue({ overlays: { lyrics: { lockMode: "independent" } } });
  expect(first).toBeInstanceOf(Promise);
  expect(scheduler.peekUnconfirmed()).toBeNull();
  await second;
  expect(submitted).toEqual(["linked", "independent"]);
});

test("describes mock runtime state including script, preset and session", () => {
  const empty = describeMockState(null);
  expect(empty.badge).toEqual({ label: "读取中", tone: "off" });
  expect(empty.sessionLabel).toBe("—");

  const runningScript = describeMockState(
    makeMockState({
      enabled: true,
      activePreset: "preset12",
      activeScript: "s01",
      scriptRunning: true,
      sessionId: "7",
    }),
  );
  expect(runningScript.badge).toEqual({ label: "运行中", tone: "ok" });
  expect(runningScript.presetLabel).toBe("12 人频道");
  expect(runningScript.scriptLabel).toContain("S01");
  expect(runningScript.modeLabel).toBe("固定剧本运行中");
  expect(runningScript.sessionLabel).toBe("7");

  const random = describeMockState(
    makeMockState({ enabled: true, activePreset: "preset12", randomRunning: true, randomSeed: 99 }),
  );
  expect(random.modeLabel).toContain("99");
  expect(describeMockState(makeMockState()).modeLabel).toBe("未启用");
});

test("derives navigation badges from shared runtime state", () => {
  const badges = deriveNavBadges(makeSourceStatus(), makeMockState(), makeOverlay());
  expect(badges.connections).toEqual({ label: "未连接", tone: "off" });
  expect(badges.voice).toEqual({ label: "隐藏", tone: "off" });
  expect(badges.extensions).toEqual({ label: "未启用", tone: "off" });
  expect(deriveNavBadges(null, null, null, true).extensions).toEqual({ label: "已启用", tone: "ok" });

  const mockBadges = deriveNavBadges(
    makeSourceStatus({ activeSource: "mock", mockEnabled: true }),
    makeMockState({ enabled: true }),
    makeOverlay({ locked: false }),
  );
  expect(mockBadges.connections).toEqual({ label: "Mock", tone: "ok" });
  expect(mockBadges.voice).toEqual({ label: "编辑", tone: "wait" });

  const connectedBadges = deriveNavBadges(
    makeSourceStatus({ activeSource: "ts6" }),
    makeMockState(),
    makeOverlay({ actuallyVisible: true, hasValidData: true }),
  );
  expect(connectedBadges.connections).toEqual({ label: "已连接", tone: "ok" });
  expect(connectedBadges.voice).toEqual({ label: "显示中", tone: "ok" });

  expect(deriveNavBadges(null, null, null).voice).toEqual({ label: "等待就绪", tone: "off" });
});

test("merges overlay snapshot and config into a single shared status model", () => {
  const config = withVoicePatch(createDefaultConfig(), {
    accentColor: "#22C55E",
    visible: false,
  });

  const fallback = deriveSharedOverlayStatus(null, config);
  expect(fallback.locked).toBe(true);
  expect(fallback.userVisible).toBe(false);
  expect(fallback.accentColor).toBe("#22C55E");
  expect(fallback.status.tone).toBe("off");

  const snapshot = deriveSharedOverlayStatus(
    makeOverlay({
      locked: false,
      userVisible: false,
      accentColor: "#38BDF8",
      actuallyVisible: true,
    }),
    config,
  );
  expect(snapshot.editing).toBe(true);
  expect(snapshot.userVisible).toBe(false);
  expect(snapshot.accentColor).toBe("#38BDF8");
  expect(snapshot.accentRgb).toBe("56, 189, 248");
  expect(snapshot.status.label).toContain("编辑模式");

  const manuallyHidden = deriveSharedOverlayStatus(
    makeOverlay({ locked: true, userVisible: false, actuallyVisible: false }),
    config,
  );
  expect(manuallyHidden.status.label).toBe("已隐藏");
  const hidden = deriveSharedOverlayStatus(
    makeOverlay({ locked: true, actuallyVisible: false }),
    config,
  );
  expect(hidden.status.label).toContain("自动隐藏");
  const visible = deriveSharedOverlayStatus(
    makeOverlay({ locked: true, actuallyVisible: true }),
    config,
  );
  expect(visible.status).toEqual({ label: "已锁定 · 显示中", tone: "ok" });
});

test("exposes complete accent presets and Mock control catalogs", () => {
  expect(ACCENT_PRESETS.map((item) => item.color)).toEqual([
    "#22C55E",
    "#38BDF8",
    "#A78BFA",
    "#FB7185",
    "#FACC15",
  ]);
  expect(DATA_SOURCE_MODE_OPTIONS.map((item) => item.value)).toEqual(["auto", "ts6", "ts3"]);
  expect(PREFERRED_SOURCE_OPTIONS.map((item) => item.value)).toEqual(["ts6", "ts3"]);
  expect(MOCK_PRESET_BUTTONS.map((item) => item.preset)).toEqual(["preset5", "preset12"]);
  expect(MOCK_SCRIPT_BUTTONS.map((item) => item.id)).toEqual([
    "s01",
    "s02",
    "s03",
    "showcase",
  ]);
  expect(MOCK_MANUAL_ACTIONS.map((item) => item.action.type)).toEqual([
    "member11Interrupt",
    "tenTalkingWithPriority",
    "toggleWhisper",
    "memberJoin",
    "memberLeave",
    "toggleInputMuted",
    "toggleOutputMuted",
    "toggleHardwareDisabled",
    "toggleAway",
    "toggleRecording",
    "togglePrioritySpeaker",
    "reset",
  ]);
  const config: AppConfig = createDefaultConfig();
  expect(config.overlays.voice.maxVisibleUsers).toBe(8);
});


test("multi-server edits merge while preserving sibling settings", () => {
  const config = createDefaultConfig();
  const enabled = createVoicePatch({ multiServer: { enabled: true } });
  const servers = createVoicePatch({ multiServer: { maxVisibleServers: 5 } });
  const limits = createVoicePatch({ multiServer: { maxVisibleUsersPerGroup: 10, maxVisibleUsersTotal: 4 } });
  const merged = mergeConfigPatch(mergeConfigPatch(enabled, servers), limits);
  expect(applyConfigPatch(config, merged).overlays.voice.multiServer).toEqual({
    enabled: true,
    maxVisibleServers: 5,
    maxVisibleUsersPerGroup: 10,
    maxVisibleUsersTotal: 4,
  });
  expect(applyConfigPatch(config, servers).overlays.voice.multiServer).toEqual({
    ...config.overlays.voice.multiServer,
    maxVisibleServers: 5,
  });
});

test("activeSources takes precedence over the legacy projection", () => {
  const mixed = makeSourceStatus({ activeSource: "ts6", activeSources: ["ts6", "ts3"] });
  expect(describeActiveSource(mixed).label).toBe("TS6 + TS3");
  expect(deriveNavBadges(mixed, null, null).connections.label).toBe("TS6 + TS3");
  expect(describeActiveSource({ ...mixed, activeSources: ["ts3"] }).label).toBe("TS3");
  expect(describeActiveSource({ ...mixed, activeSources: ["ts6"] }).label).toBe("TS6");
  expect(describeActiveSource({ ...mixed, activeSources: [] })).toMatchObject({
    kind: "none", label: "未连接", tone: "off",
  });
});

test("手动模式优先显示暂停，隐藏另一端的旧错误和配对操作", () => {
  const status = makeSourceStatus({
    ts6: { authState: "rejected", lastError: "授权被拒绝" },
    ts3: { lastError: "监听失败" },
  });
  const ts6 = describeTs6Status(status, false, "ts3");
  expect(ts6.pill).toEqual({ label: "已暂停", tone: "off" });
  expect(ts6.lastError).toBeNull();
  expect(ts6.repair.disabled).toBe(true);
  expect(describeTs3Status(status, "ts6").pill).toEqual({ label: "已暂停", tone: "off" });
  expect(describeTs3Status(status, "auto").pill.label).toBe("监听异常");
  expect(describeTs6Status(null, false, "ts3").pill.label).toBe("已暂停");
});
