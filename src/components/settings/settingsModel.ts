import { getLocale, t } from "../../i18n";
import {
  CONFIG_RANGES,
  type AppConfig,
  type AppConfigPatch,
  type DataSourceConfigPatch,
  type DataSourceMode,
  type OverlayAlign,
  type PreferredSource,
  type VoiceOverlayConfig,
  type VoiceOverlayConfigPatch,
} from "../../types/config";
import type { MockAction, MockPreset, MockRuntimeState, MockScriptId } from "../../types/mock";
import type { VoiceOverlayRuntimeState } from "../../types/overlay";
import type { SourceStatus } from "../../types/voice";

export type StatusTone = "ok" | "wait" | "off" | "error";

export interface StatusPillModel {
  label: string;
  tone: StatusTone;
}

export type ValidationResult<T> =
  | { ok: true; value: T }
  | { ok: false; error: string };

export type PortsValidation =
  | { ok: true; ts6Port: number; ts3Port: number }
  | { ok: false; error: string };

export const DEFAULT_ACCENT_COLOR = "#22C55E";

export const ACCENT_PRESETS: readonly { label: string; color: string }[] = [
  { label: "翡翠绿", color: "#22C55E" },
  { label: "天青蓝", color: "#38BDF8" },
  { label: "罗兰紫", color: "#A78BFA" },
  { label: "玫瑰花红", color: "#FB7185" },
  { label: "琥珀黄", color: "#FACC15" },
];

export const MOCK_PRESET_BUTTONS: readonly { preset: MockPreset; label: string }[] = [
  { preset: "preset5", label: "加载 5 人频道" },
  { preset: "preset12", label: "加载 12 人频道" },
];

export const MOCK_SCRIPT_BUTTONS: readonly { id: MockScriptId; label: string }[] = [
  { id: "s01", label: "S01 快速轮流插话" },
  { id: "s02", label: "S02 十人同说 + 指挥官插话" },
  { id: "s03", label: "S03 跨越 N 阈值进出" },
  { id: "showcase", label: "Showcase 综合演示" },
];

export const MOCK_MANUAL_ACTIONS: readonly { label: string; action: MockAction }[] = [
  { label: "第 11 人插话", action: { type: "member11Interrupt" } },
  { label: "10 人同时发言", action: { type: "tenTalkingWithPriority" } },
  { label: "切换耳语", action: { type: "toggleWhisper" } },
  { label: "成员进入频道", action: { type: "memberJoin" } },
  { label: "成员离开频道", action: { type: "memberLeave" } },
  { label: "切换闭麦", action: { type: "toggleInputMuted" } },
  { label: "切换闭耳", action: { type: "toggleOutputMuted" } },
  { label: "切换硬件无麦", action: { type: "toggleHardwareDisabled" } },
  { label: "切换 Away", action: { type: "toggleAway" } },
  { label: "切换录音", action: { type: "toggleRecording" } },
  { label: "切换优先发言者", action: { type: "togglePrioritySpeaker" } },
  { label: "重置会话", action: { type: "reset" } },
];

export const ALIGN_OPTIONS: readonly { value: OverlayAlign; label: string }[] = [
  { value: "left", label: "左对齐" },
  { value: "right", label: "右对齐" },
];

export const DATA_SOURCE_MODE_OPTIONS: readonly { value: DataSourceMode; label: string }[] = [
  { value: "auto", label: "自动" },
  { value: "ts6", label: "仅 TS6" },
  { value: "ts3", label: "仅 TS3" },
];

export const PREFERRED_SOURCE_OPTIONS: readonly { value: PreferredSource; label: string }[] = [
  { value: "ts6", label: "TS6" },
  { value: "ts3", label: "TS3" },
];

export function normalizeHexColor(input: string): ValidationResult<string> {
  const trimmed = input.trim();
  if (!/^#[0-9a-fA-F]{6}$/.test(trimmed)) {
    return {
      ok: false,
      error: t("请输入 #RRGGBB 格式的十六进制颜色值（例如 #22C55E）"),
    };
  }
  return { ok: true, value: trimmed.toUpperCase() };
}

export function hexToRgb(hex: string): { r: number; g: number; b: number } | null {
  const normalized = normalizeHexColor(hex);
  if (!normalized.ok) return null;
  const value = normalized.value.slice(1);
  return {
    r: Number.parseInt(value.slice(0, 2), 16),
    g: Number.parseInt(value.slice(2, 4), 16),
    b: Number.parseInt(value.slice(4, 6), 16),
  };
}

export function accentCssVariables(hex: string): { accent: string; accentRgb: string } {
  const normalized = normalizeHexColor(hex);
  const accent = normalized.ok ? normalized.value : DEFAULT_ACCENT_COLOR;
  const rgb = hexToRgb(accent) ?? { r: 34, g: 197, b: 94 };
  return {
    accent,
    accentRgb: `${rgb.r}, ${rgb.g}, ${rgb.b}`,
  };
}

function roundTo(value: number, decimals: number): number {
  const factor = 10 ** decimals;
  return Math.round(value * factor) / factor;
}

export function clampMaxVisibleUsers(value: number): number {
  if (!Number.isFinite(value)) return 8;
  const { min, max } = CONFIG_RANGES.maxVisibleUsers;
  return Math.min(max, Math.max(min, Math.round(value)));
}

export function clampBgOpacity(value: number): number {
  if (!Number.isFinite(value)) return 0.58;
  const { min, max } = CONFIG_RANGES.bgOpacity;
  return roundTo(Math.min(max, Math.max(min, value)), 2);
}

export function clampScale(value: number): number {
  if (!Number.isFinite(value)) return 1;
  const { min, max } = CONFIG_RANGES.scale;
  return roundTo(Math.min(max, Math.max(min, value)), 2);
}

export function clampActivityFeedDurationSec(value: number): number {
  if (!Number.isFinite(value)) return 4;
  const { min, max } = CONFIG_RANGES.activityFeedDurationSec;
  return Math.min(max, Math.max(min, Math.round(value)));
}

export function validatePortText(raw: string): ValidationResult<number> {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: false, error: t("请输入端口号") };
  if (!/^\d+$/.test(trimmed)) return { ok: false, error: t("端口号必须为整数") };
  const value = Number(trimmed);
  const { min, max } = CONFIG_RANGES.port;
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    return { ok: false, error: t("端口号必须在 {0} ~ {1} 之间", { 0: min, 1: max }) };
  }
  return { ok: true, value };
}

export function validatePorts(ts6Text: string, ts3Text: string): PortsValidation {
  const ts6 = validatePortText(ts6Text);
  if (!ts6.ok) return { ok: false, error: t("TS6 端口无效：{0}", { 0: ts6.error }) };
  const ts3 = validatePortText(ts3Text);
  if (!ts3.ok) return { ok: false, error: t("TS3 Bridge 端口无效：{0}", { 0: ts3.error }) };
  if (ts6.value === ts3.value) {
    return { ok: false, error: t("TS6 端口与 TS3 Bridge 端口不能相同") };
  }
  return { ok: true, ts6Port: ts6.value, ts3Port: ts3.value };
}

export function parseOptionalSeed(raw: string): ValidationResult<number | null> {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: true, value: null };
  if (!/^\d+$/.test(trimmed)) {
    return { ok: false, error: t("随机种子必须是非负整数") };
  }
  const value = Number(trimmed);
  if (!Number.isSafeInteger(value)) {
    return { ok: false, error: t("随机种子超出安全整数范围") };
  }
  return { ok: true, value };
}

export function withDataSourceMode(config: AppConfig, mode: DataSourceMode): AppConfig {
  return {
    ...config,
    dataSource: { ...config.dataSource, mode },
  };
}

export function withPreferredSource(config: AppConfig, defaultPreferred: PreferredSource): AppConfig {
  return {
    ...config,
    dataSource: { ...config.dataSource, defaultPreferred },
  };
}

export function withPorts(config: AppConfig, ts6Port: number, ts3BridgePort: number): AppConfig {
  return {
    ...config,
    dataSource: { ...config.dataSource, ts6Port, ts3BridgePort },
  };
}

export function withVoicePatch(
  config: AppConfig,
  patch: Partial<VoiceOverlayConfig>,
): AppConfig {
  return {
    ...config,
    overlays: {
      ...config.overlays,
      voice: { ...config.overlays.voice, ...patch },
    },
  };
}

export const CONFIG_PATCH_DEBOUNCE_MS = 120;

type VoiceOverlayPatchSource = {
  maxVisibleUsers?: number;
  bgOpacity?: number;
  scale?: number;
  accentColor?: string;
  align?: OverlayAlign;
  activityFeedEnabled?: boolean;
  activityFeedDurationSec?: number;
  multiServer?: VoiceOverlayConfigPatch["multiServer"];
};

/** 仅保留可经 `patch_config` 提交的白名单字段，绝不携带 visible/x/y/monitorId/locked。 */
export function pickVoiceOverlayPatch(
  patch: VoiceOverlayPatchSource,
): VoiceOverlayConfigPatch {
  const result: VoiceOverlayConfigPatch = {};
  if (patch.maxVisibleUsers !== undefined) result.maxVisibleUsers = patch.maxVisibleUsers;
  if (patch.bgOpacity !== undefined) result.bgOpacity = patch.bgOpacity;
  if (patch.scale !== undefined) result.scale = patch.scale;
  if (patch.accentColor !== undefined) result.accentColor = patch.accentColor;
  if (patch.align !== undefined) result.align = patch.align;
  if (patch.activityFeedEnabled !== undefined) {
    result.activityFeedEnabled = patch.activityFeedEnabled;
  }
  if (patch.activityFeedDurationSec !== undefined) {
    result.activityFeedDurationSec = patch.activityFeedDurationSec;
  }
  if (patch.multiServer && Object.keys(patch.multiServer).length > 0) {
    result.multiServer = patch.multiServer;
  }
  return result;
}

function pickDataSourcePatch(patch: DataSourceConfigPatch): DataSourceConfigPatch {
  const result: DataSourceConfigPatch = {};
  if (patch.mode !== undefined) result.mode = patch.mode;
  if (patch.defaultPreferred !== undefined) {
    result.defaultPreferred = patch.defaultPreferred;
  }
  if (patch.ts6Port !== undefined) result.ts6Port = patch.ts6Port;
  return result;
}

export function createDataSourcePatch(patch: DataSourceConfigPatch): AppConfigPatch {
  const dataSource = pickDataSourcePatch(patch);
  return Object.keys(dataSource).length > 0 ? { dataSource } : {};
}

export function createVoicePatch(patch: VoiceOverlayConfigPatch): AppConfigPatch {
  const voice = pickVoiceOverlayPatch(patch);
  return Object.keys(voice).length > 0 ? { overlays: { voice } } : {};
}

function isEmptyConfigPatch(patch: AppConfigPatch | null | undefined): boolean {
  if (!patch) return true;
  return (
    Object.keys(patch.dataSource ?? {}).length === 0 &&
    Object.keys(patch.overlays?.voice ?? {}).length === 0 &&
    Object.keys(patch.overlays?.lyrics ?? {}).length === 0
  );
}

export function mergeConfigPatch(
  current: AppConfigPatch | null | undefined,
  next: AppConfigPatch,
): AppConfigPatch {
  const dataSource = pickDataSourcePatch({
    ...(current?.dataSource ?? {}),
    ...(next.dataSource ?? {}),
  });
  const voice = pickVoiceOverlayPatch({
    ...(current?.overlays?.voice ?? {}),
    ...(next.overlays?.voice ?? {}),
    multiServer: { ...current?.overlays?.voice?.multiServer, ...next.overlays?.voice?.multiServer },
  });
  const merged: AppConfigPatch = {};
  if (Object.keys(dataSource).length > 0) merged.dataSource = dataSource;
  if (Object.keys(voice).length > 0) merged.overlays = { voice };
  const lyrics = { ...current?.overlays?.lyrics, ...next.overlays?.lyrics };
  if (Object.keys(lyrics).length > 0) merged.overlays = { ...merged.overlays, lyrics };
  return merged;
}

export function applyConfigPatch(config: AppConfig, patch: AppConfigPatch): AppConfig {
  if (isEmptyConfigPatch(patch)) return config;
  const dataSource = pickDataSourcePatch(patch.dataSource ?? {});
  const voice = pickVoiceOverlayPatch(patch.overlays?.voice ?? {});
  const hasDataSource = Object.keys(dataSource).length > 0;
  const hasVoice = Object.keys(voice).length > 0;
  const lyrics = patch.overlays?.lyrics;
  return {
    ...config,
    dataSource: hasDataSource
      ? { ...config.dataSource, ...dataSource }
      : config.dataSource,
    overlays: {
      voice: hasVoice ? {
        ...config.overlays.voice,
        ...voice,
        multiServer: { ...config.overlays.voice.multiServer, ...voice.multiServer },
      } : config.overlays.voice,
      lyrics: lyrics ? { ...config.overlays.lyrics, ...lyrics } : config.overlays.lyrics,
    },
  };
}

export interface ConfigPatchSchedulerOptions {
  delayMs?: number;
  submit: (patch: AppConfigPatch) => Promise<void> | void;
  setTimeout?: (callback: () => void, delayMs: number) => unknown;
  clearTimeout?: (handle: unknown) => void;
}

function defaultSetTimeout(callback: () => void, delayMs: number): unknown {
  return globalThis.setTimeout(callback, delayMs);
}

function defaultClearTimeout(handle: unknown): void {
  globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>);
}

/**
 * 连续字段补丁合并与防抖队列：
 * - 同一时间窗口内多次输入（如连续拖动滑块）合并为单个最新补丁；
 * - 通过 Promise 链串行提交，避免前一次写盘尚未返回时覆盖后续输入；
 * - `peekUnconfirmed()` 暴露当前提交之后排队的乐观补丁，供响应返回时叠加乐观状态。
 */
export class ConfigPatchScheduler {
  private readonly delayMs: number;
  private readonly submit: (patch: AppConfigPatch) => Promise<void> | void;
  private readonly setTimeoutFn: (callback: () => void, delayMs: number) => unknown;
  private readonly clearTimeoutFn: (handle: unknown) => void;
  private pending: AppConfigPatch | null = null;
  private readonly queued: AppConfigPatch[] = [];
  private timer: unknown = null;
  private chain: Promise<void> = Promise.resolve();
  private disposed = false;

  constructor(options: ConfigPatchSchedulerOptions) {
    this.delayMs = options.delayMs ?? CONFIG_PATCH_DEBOUNCE_MS;
    this.submit = options.submit;
    this.setTimeoutFn = options.setTimeout ?? defaultSetTimeout;
    this.clearTimeoutFn = options.clearTimeout ?? defaultClearTimeout;
  }

  enqueue(patch: AppConfigPatch): Promise<void> | undefined {
    if (this.disposed || isEmptyConfigPatch(patch)) return;
    const normalized = mergeConfigPatch(null, patch);
    const lyrics = normalized.overlays?.lyrics;
    // 每次切换都可能同步锁定状态，不能合并或提前显示尚未保存的控制范围。
    if (lyrics?.enabled !== undefined || lyrics?.lockMode !== undefined) {
      this.flush();
      this.schedule(normalized, false);
      return this.whenIdle();
    }
    this.pending = mergeConfigPatch(this.pending, normalized);
    if (this.timer === null) {
      this.timer = this.setTimeoutFn(() => {
        this.timer = null;
        this.flush();
      }, this.delayMs);
    }
  }

  flush(): void {
    if (this.timer !== null) {
      this.clearTimeoutFn(this.timer);
      this.timer = null;
    }
    const patch = this.pending;
    this.pending = null;
    if (!patch || this.disposed) return;
    this.schedule(patch, true);
  }

  private schedule(patch: AppConfigPatch, optimistic: boolean): void {
    if (optimistic) this.queued.push(patch);
    this.chain = this.chain.then(async () => {
      // 当前提交的结果以服务端响应为准，后续响应也不能重新叠加失败的补丁。
      if (optimistic) this.queued.shift();
      try {
        await this.submit(patch);
      } catch {
        // submit 负责错误提示与配置刷新，队列继续处理后续补丁
      }
    });
  }

  peekUnconfirmed(): AppConfigPatch | null {
    const queued = this.queued.reduce<AppConfigPatch | null>(mergeConfigPatch, null);
    return this.pending ? mergeConfigPatch(queued, this.pending) : queued;
  }

  whenIdle(): Promise<void> {
    return this.chain;
  }

  takePendingForExit(): AppConfigPatch | null {
    const pending = this.pending;
    this.dispose();
    return pending;
  }

  dispose(): void {
    this.disposed = true;
    if (this.timer !== null) {
      this.clearTimeoutFn(this.timer);
      this.timer = null;
    }
    this.pending = null;
    this.queued.length = 0;
  }
}

export const TS6_REPAIR_BUTTON_LABEL = "重新配对";
export const TS6_REPAIR_BUSY_LABEL = "配对中…";
export const TS6_REPAIR_AWAITING_HINT =
  "请先在 TS6 弹窗中处理当前授权请求。";
export const TS6_REVOKE_GUIDANCE =
  "请在 TS6 的 Settings → Remote Apps 中撤销旧授权，再点击「重新配对」。";

export interface Ts6StatusDetails {
  pill: StatusPillModel;
  guidance: string;
  inServer: boolean | null;
  ready: boolean | null;
  lastError: string | null;
  repair: {
    label: string;
    disabled: boolean;
    disabledReason: string | null;
    showRevokeHint: boolean;
  };
}

export const TS6_AUTH_LABELS: Record<SourceStatus["ts6"]["authState"], string> = {
  disconnected: "未连接",
  connecting: "连接中",
  authenticating: "验证中",
  awaiting_approval: "等待确认",
  authenticated: "已授权",
  synchronizing: "已授权",
  ready: "已授权",
  rejected: "授权被拒绝",
  incompatible: "版本不兼容",
};

export function ts6StatusPill(status: SourceStatus): StatusPillModel {
  switch (status.ts6.authState) {
    case "disconnected":
      return { label: t("未连接"), tone: "off" };
    case "connecting":
      return { label: t("连接中"), tone: "wait" };
    case "authenticating":
      return { label: t("认证中"), tone: "wait" };
    case "awaiting_approval":
      return { label: t("等待授权"), tone: "wait" };
    case "authenticated":
      return { label: t("已授权"), tone: "wait" };
    case "synchronizing":
      return { label: t("同步中"), tone: "wait" };
    case "ready":
      if (status.ts6.ready) return { label: t("已连接"), tone: "ok" };
      if (status.ts6.inServer) return { label: t("已授权 · 同步中"), tone: "wait" };
      return { label: t("已授权 · 等待加入服务器"), tone: "wait" };
    case "rejected":
      return { label: t("授权被拒绝"), tone: "error" };
    case "incompatible":
      return { label: t("协议不兼容"), tone: "error" };
  }
}

export function ts6StatusGuidance(status: SourceStatus): string {
  const { authState, inServer, ready } = status.ts6;
  switch (authState) {
    case "disconnected":
      return t("请在 TS6 的 Settings → Remote Apps 中启用本地连接，并确认两边的端口一致。");
    case "connecting":
      return t("正在连接 TS6。请确认客户端已启动，并在 Settings → Remote Apps 中启用了本地连接。");
    case "authenticating":
      return t("正在验证 TS6 连接，请稍候。");
    case "awaiting_approval":
      return t("请在 TS6 弹窗中点击「允许」，完成授权。");
    case "authenticated":
      return t("授权成功。加入 TS6 服务器后，悬浮窗会自动同步频道成员。");
    case "synchronizing":
      return t("正在同步频道成员和发言状态。同步完成后才会显示进出提示。");
    case "ready":
      if (ready) {
        if (activeSources(status).includes("ts6")) {
          return t("TS6 频道同步完成，语音悬浮窗正在使用 TS6。");
        }
        if (activeSources(status).includes("mock")) {
          return t("TS6 频道同步完成，悬浮窗正在显示模拟数据。停止模拟后恢复真实数据。");
        }
        return t("TS6 频道同步完成，悬浮窗当前未使用 TS6。");
      }
      if (inServer) {
        return t("已授权并进入服务器，正在等待当前频道成员同步完成。");
      }
      return t("请在 TS6 中加入服务器，随后会自动同步频道成员。");
    case "rejected":
      return t("授权被拒绝或已撤销，已停止自动重试。请点击「重新配对」。");
    case "incompatible":
      return t("当前 TS6 版本或返回的数据不兼容。请更新 TS6 后重新配对。");
  }
}

export function describeTs6Status(
  status: SourceStatus | null,
  busy = false,
  mode = status?.mode,
): Ts6StatusDetails {
  const paused = mode === "ts3";
  if (paused || !status) {
    return {
      pill: { label: paused ? t("已暂停") : t("读取中"), tone: "off" },
      guidance: paused
        ? t("当前选择「仅 TS3」，已暂停 TS6 连接。已有配对信息和端口设置会保留。")
        : t("正在读取 TS6 Remote Apps 状态…"),
      inServer: null,
      ready: null,
      lastError: null,
      repair: {
        label: TS6_REPAIR_BUTTON_LABEL,
        disabled: true,
        disabledReason: null,
        showRevokeHint: false,
      },
    };
  }
  const ts6 = status.ts6;
  const awaitingApproval = ts6.authState === "awaiting_approval";
  return {
    pill: ts6StatusPill(status),
    guidance: ts6StatusGuidance(status),
    inServer: ts6.inServer,
    ready: ts6.ready,
    lastError: ts6.lastError,
    repair: {
      label: busy ? TS6_REPAIR_BUSY_LABEL : TS6_REPAIR_BUTTON_LABEL,
      disabled: busy || awaitingApproval,
      disabledReason: awaitingApproval ? TS6_REPAIR_AWAITING_HINT : null,
      showRevokeHint: ts6.authState === "rejected",
    },
  };
}

export interface ActiveSourceModel {
  kind: SourceStatus["activeSource"];
  label: string;
  detail: string;
  tone: StatusTone;
}

function activeSources(status: SourceStatus) {
  // 兼容尚未提供集合字段的旧状态载荷。
  return status.activeSources ?? (status.activeSource === "none" ? [] : [status.activeSource]);
}

export function describeActiveSource(status: SourceStatus | null): ActiveSourceModel {
  if (!status) {
    return {
      kind: "none",
      label: t("读取中"),
      detail: t("正在检查客户端连接…"),
      tone: "off",
    };
  }
  const sources = activeSources(status);
  if (sources.includes("ts6") && sources.includes("ts3")) {
    return { kind: "ts6", label: "TS6 + TS3", detail: t("悬浮窗正在同时显示 TS6 和 TS3 的频道。"), tone: "ok" };
  }
  switch (sources.at(0) ?? "none") {
    case "ts6":
      return {
        kind: "ts6",
        label: "TS6",
        detail: t("悬浮窗正在显示 TS6 的频道和发言状态。"),
        tone: "ok",
      };
    case "ts3":
      return {
        kind: "ts3",
        label: "TS3",
        detail: t("悬浮窗正在显示 TS3 的频道和发言状态。"),
        tone: "ok",
      };
    case "mock":
      return {
        kind: "mock",
        label: t("Mock 模拟预览"),
        detail: t("Mock 已临时接管语音数据，真实数据源将在关闭 Mock 后恢复。"),
        tone: "ok",
      };
    case "none":
      if (status.mode !== "auto" && !status[status.mode].ready) {
        return {
          kind: "none", label: t("未连接"), tone: "off",
          detail: t("正在等待 {0} 就绪。手动模式不会自动切换客户端。", { 0: status.mode.toUpperCase() }),
        };
      }
      return {
        kind: "none",
        label: t("未连接"),
        detail: status.ts6.ready || status.ts3.ready
          ? t("客户端已就绪，暂无可显示的频道。请检查连接列表中的显示设置。")
          : t("暂无可显示的频道。请在「客户端设置」中检查连接，并在客户端加入服务器。"),
        tone: "off",
      };
  }
}

export function describeTs3Status(status: SourceStatus | null, mode = status?.mode): {
  pill: StatusPillModel;
  guidance: string;
} {
  if (mode === "ts6") return {
    pill: { label: t("已暂停"), tone: "off" },
    guidance: t("当前选择「仅 TS6」，已暂停 TS3 监听。切回「自动」或「仅 TS3」后恢复监听。"),
  };
  if (!status) return { pill: { label: t("读取中"), tone: "off" }, guidance: t("正在读取 Bridge 状态。") };
  const ts3 = status.ts3;
  if (ts3.lastError) return { pill: { label: t("监听异常"), tone: "error" }, guidance: t("检查端口占用后保存端口，或改用其他端口。") };
  if (ts3.ready) return {
    pill: { label: t("已就绪"), tone: "ok" },
    guidance: activeSources(status).includes("ts3")
      ? t("频道同步完成，语音悬浮窗正在使用 TS3。")
      : t("已同步当前频道，正在后台更新。"),
  };
  if (ts3.syncing) return { pill: { label: t("同步中"), tone: "wait" }, guidance: t("正在同步频道成员列表。") };
  if (ts3.pluginAuthenticated) return { pill: { label: t("已验证 · 等待加入服务器"), tone: "wait" }, guidance: t("请在 TS3 客户端加入服务器。") };
  if (ts3.pluginConnected) return { pill: { label: t("正在验证插件"), tone: "wait" }, guidance: t("正在验证本地插件连接。") };
  if (ts3.serverListening) return { pill: { label: t("等待插件连接"), tone: "wait" }, guidance: t("请在 TS3 客户端安装并启用桥接插件。") };
  return { pill: { label: t("未监听"), tone: "off" }, guidance: t("TS3 Bridge 当前未监听。") };
}

export function mockStatusPill(state: MockRuntimeState): StatusPillModel {
  return state.enabled ? { label: t("运行中"), tone: "ok" } : { label: t("未启用"), tone: "off" };
}

export interface MockSummaryModel {
  badge: StatusPillModel;
  presetLabel: string;
  scriptLabel: string;
  modeLabel: string;
  sessionLabel: string;
}

export function describeMockState(state: MockRuntimeState | null): MockSummaryModel {
  if (!state) {
    return {
      badge: { label: t("读取中"), tone: "off" },
      presetLabel: "—",
      scriptLabel: "—",
      modeLabel: t("读取中"),
      sessionLabel: "—",
    };
  }
  const script = state.activeScript
    ? state.scripts.find((info) => info.id === state.activeScript)
    : undefined;
  const presetLabel =
    state.activePreset === "preset5"
      ? t("5 人频道")
      : state.activePreset === "preset12"
        ? t("12 人频道")
        : t("无");
  const scriptLabel = script?.name ?? state.activeScript ?? t("无");
  let modeLabel: string;
  if (!state.enabled) {
    modeLabel = t("未启用");
  } else if (state.randomRunning) {
    modeLabel = t("可控随机（seed {0}）", { 0: state.randomSeed ?? t("自动") });
  } else if (state.scriptRunning) {
    modeLabel = t("固定剧本运行中");
  } else if (state.activeScript) {
    modeLabel = t("固定剧本已运行");
  } else {
    modeLabel = t("静态预设预览");
  }
  return {
    badge: mockStatusPill(state),
    presetLabel,
    scriptLabel,
    modeLabel,
    sessionLabel: state.sessionId ?? "—",
  };
}

export interface NavBadges {
  connections: StatusPillModel;
  voice: StatusPillModel;
  extensions: StatusPillModel;
}

export function deriveNavBadges(
  sourceStatus: SourceStatus | null,
  mockState: MockRuntimeState | null,
  overlay: VoiceOverlayRuntimeState | null,
  lyricsEnabled = false,
): NavBadges {
  const mockActive = Boolean(
    mockState?.enabled || sourceStatus?.mockEnabled || sourceStatus?.activeSource === "mock",
  );
  let connections: StatusPillModel;
  if (mockActive) {
    connections = { label: "Mock", tone: "ok" };
  } else if (sourceStatus && activeSources(sourceStatus).length > 0) {
    connections = { label: activeSources(sourceStatus).length > 1 ? "TS6 + TS3" : t("已连接"), tone: "ok" };
  } else {
    connections = { label: t("未连接"), tone: "off" };
  }

  let voice: StatusPillModel;
  if (!overlay || !overlay.ready) {
    voice = { label: t("等待就绪"), tone: "off" };
  } else if (!overlay.locked) {
    voice = { label: t("编辑"), tone: "wait" };
  } else if (overlay.actuallyVisible) {
    voice = { label: t("显示中"), tone: "ok" };
  } else {
    voice = { label: getLocale() === "en-US" ? t("已隐藏") : t("隐藏"), tone: "off" };
  }

  return {
    connections,
    voice,
    extensions: lyricsEnabled ? { label: t("已启用"), tone: "ok" } : { label: t("未启用"), tone: "off" },
  };
}

export interface SharedOverlayStatus {
  locked: boolean;
  userVisible: boolean;
  actuallyVisible: boolean;
  editing: boolean;
  accentColor: string;
  accentRgb: string;
  status: StatusPillModel;
}

export function deriveSharedOverlayStatus(
  overlay: VoiceOverlayRuntimeState | null,
  config: AppConfig,
): SharedOverlayStatus {
  const configured = config.overlays.voice;
  const locked = overlay ? overlay.locked : true;
  const userVisible = overlay ? overlay.userVisible : configured.visible;
  const actuallyVisible = overlay ? overlay.actuallyVisible : false;
  const rawAccent = overlay ? overlay.accentColor : configured.accentColor;
  const css = accentCssVariables(rawAccent);

  let status: StatusPillModel;
  if (!overlay || !overlay.ready) {
    status = { label: t("正在加载悬浮窗"), tone: "off" };
  } else if (!userVisible && !actuallyVisible) {
    status = { label: t("已隐藏"), tone: "off" };
  } else if (!locked) {
    status = { label: t("编辑模式 · 可拖动"), tone: "wait" };
  } else if (actuallyVisible) {
    status = { label: t("已锁定 · 显示中"), tone: "ok" };
  } else {
    status = { label: t("暂无数据，自动隐藏"), tone: "off" };
  }

  return {
    locked,
    userVisible,
    actuallyVisible,
    editing: !locked,
    accentColor: css.accent,
    accentRgb: css.accentRgb,
    status,
  };
}
