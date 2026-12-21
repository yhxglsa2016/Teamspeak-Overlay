import { bilingual } from "../../../i18n/locale";
import type {
  ChannelActivityEvent,
  DataSourceKind,
  SyncState,
  VoiceSnapshot,
} from "../../../types/voice";
import { sanitizeDisplayText } from "./components/textSanitizer";

/** 同时显示的最大动态条数量（docs/UI_SPEC.md §3.1） */
export const MAX_ACTIVITY_ITEMS = 3;
export const DEFAULT_ACTIVITY_DURATION_SEC = 4;
export const MIN_ACTIVITY_DURATION_SEC = 2;
export const MAX_ACTIVITY_DURATION_SEC = 10;
export const DEFAULT_ACTIVITY_TOP_THRESHOLD_PX = 84;

const MAX_SEEN_EVENT_IDS = 64;

export type ActivityFeedDirection = "above" | "below";

export interface ActivityFeedItem {
  eventId: string;
  sessionId: string;
  source: DataSourceKind;
  kind: ChannelActivityEvent["kind"];
  /** 已剥离控制字符与双向文本欺骗字符的纯文本昵称 */
  nickname: string;
  arrivedAtMs: number;
  expiresAtMs: number;
  /** v1.1 多服归属连接键（如 "ts6:1"） */
  connectionKeyId?: string;
  /** v1.1 多服来源服务器前缀（如 "TS6·主服"） */
  serverLabel?: string | null;
  /** v1.1 同窗口聚合计数（1 表示单条昵称文案） */
  aggregatedCount?: number;
}

export interface ActivityFeedState {
  sessionId: string | null;
  source: DataSourceKind | null;
  syncState: SyncState | null;
  enabled: boolean;
  items: readonly ActivityFeedItem[];
  seenEventIds: readonly string[];
}

export const initialActivityFeedState: ActivityFeedState = {
  sessionId: null,
  source: null,
  syncState: null,
  enabled: true,
  items: [],
  seenEventIds: [],
};

/** 将动态条停留秒数钳位到 2 ~ 10 秒，非法值回退默认 4 秒 */
export function clampActivityDurationSec(value: number | undefined): number {
  if (value === undefined || !Number.isFinite(value)) {
    return DEFAULT_ACTIVITY_DURATION_SEC;
  }
  return Math.min(
    MAX_ACTIVITY_DURATION_SEC,
    Math.max(MIN_ACTIVITY_DURATION_SEC, value),
  );
}

/**
 * 使动态条状态与当前语音快照对齐：
 * - 关闭动态条时清空现有条目且不再入队；
 * - 同步中/失效快照立即清空旧动态条，并忽略重同步期间的进出事件；
 * - sessionId 或数据源变化（会话重置、切换源、自己换频道、Mock 开关）立即清空旧条目。
 */
export function syncActivityFeed(
  state: ActivityFeedState,
  snapshot: VoiceSnapshot | null,
  options: { enabled?: boolean } = {},
): ActivityFeedState {
  const enabled = options.enabled ?? state.enabled;
  if (!snapshot) {
    if (
      state.items.length === 0 &&
      state.sessionId === null &&
      state.source === null &&
      state.syncState === null &&
      state.enabled === enabled
    ) {
      return state;
    }
    return {
      ...state,
      sessionId: null,
      source: null,
      syncState: null,
      enabled,
      items: [],
    };
  }

  const sessionChanged =
    snapshot.sessionId !== state.sessionId || snapshot.source !== state.source;
  const ready = snapshot.syncState === "ready";

  if (!enabled) {
    if (
      state.items.length === 0 &&
      state.sessionId === snapshot.sessionId &&
      state.source === snapshot.source &&
      state.syncState === snapshot.syncState &&
      state.enabled === false &&
      (!sessionChanged || state.seenEventIds.length === 0)
    ) {
      return state;
    }
    return {
      ...state,
      sessionId: snapshot.sessionId,
      source: snapshot.source,
      syncState: snapshot.syncState,
      enabled: false,
      items: [],
      seenEventIds: sessionChanged ? [] : state.seenEventIds,
    };
  }

  if (!ready) {
    const nextItems: readonly ActivityFeedItem[] = [];
    const nextSeen = sessionChanged ? [] : state.seenEventIds;
    if (
      state.items.length === 0 &&
      state.seenEventIds === nextSeen &&
      state.sessionId === snapshot.sessionId &&
      state.source === snapshot.source &&
      state.syncState === snapshot.syncState &&
      state.enabled === true
    ) {
      return state;
    }
    return {
      ...state,
      sessionId: snapshot.sessionId,
      source: snapshot.source,
      syncState: snapshot.syncState,
      enabled: true,
      items: nextItems,
      seenEventIds: nextSeen,
    };
  }

  if (!sessionChanged && state.syncState === "ready" && state.enabled === true) {
    return state;
  }

  return {
    ...state,
    sessionId: snapshot.sessionId,
    source: snapshot.source,
    syncState: "ready",
    enabled: true,
    // 同步期/会话切换后已有动态条已被清空；仅同会话持续就绪时保留
    items: sessionChanged ? [] : state.items,
    seenEventIds: sessionChanged ? [] : state.seenEventIds,
  };
}

/** 移除所有已过期动态条（expiresAtMs <= nowMs） */
export function pruneActivityFeed(state: ActivityFeedState, nowMs: number): ActivityFeedState {
  if (state.items.length === 0) return state;
  const remaining = state.items.filter((item) => item.expiresAtMs > nowMs);
  if (remaining.length === state.items.length) return state;
  return { ...state, items: remaining };
}

/** 最近一条动态条的到期时间；无条目时返回 null */
export function getNextActivityExpiryAtMs(state: ActivityFeedState): number | null {
  let next: number | null = null;
  for (const item of state.items) {
    if (next === null || item.expiresAtMs < next) next = item.expiresAtMs;
  }
  return next;
}

export interface ApplyActivityOptions {
  nowMs: number;
  durationSec?: number;
  enabled?: boolean;
}

/**
 * 纯函数处理单条进出频道事件：
 * - 非当前会话事件、非 ready 快照与关闭状态一律忽略；
 * - 按 eventId 去重；
 * - 超出 3 条立即淘汰最早到达的一条。
 */
export function applyActivityEvent(
  state: ActivityFeedState,
  event: ChannelActivityEvent,
  options: ApplyActivityOptions,
): ActivityFeedState {
  const enabled = options.enabled ?? state.enabled;
  const pruned = pruneActivityFeed(state, options.nowMs);

  if (!enabled) {
    const belongsToReadySession =
      pruned.syncState === "ready" &&
      pruned.sessionId !== null &&
      event.sessionId === pruned.sessionId &&
      event.source === pruned.source;
    if (belongsToReadySession && !pruned.seenEventIds.includes(event.eventId)) {
      // 关闭期间仍需消费当前会话的事件，防止重新启用时重播缓存中的历史动态条。
      const seenEventIds = [...pruned.seenEventIds, event.eventId].slice(
        -MAX_SEEN_EVENT_IDS,
      );
      return { ...pruned, enabled: false, items: [], seenEventIds };
    }
    if (pruned.items.length === 0 && pruned.enabled === false) return pruned;
    return { ...pruned, enabled: false, items: [] };
  }

  if (pruned.syncState !== "ready" || pruned.sessionId === null) {
    if (pruned.items.length === 0) return pruned;
    return { ...pruned, items: [] };
  }

  if (event.sessionId !== pruned.sessionId || event.source !== pruned.source) {
    return pruned;
  }

  if (pruned.seenEventIds.includes(event.eventId)) {
    return pruned;
  }

  const durationMs =
    clampActivityDurationSec(options.durationSec ?? DEFAULT_ACTIVITY_DURATION_SEC) * 1000;
  const item: ActivityFeedItem = {
    eventId: event.eventId,
    sessionId: event.sessionId,
    source: event.source,
    kind: event.kind,
    nickname: sanitizeDisplayText(event.nickname),
    arrivedAtMs: options.nowMs,
    expiresAtMs: options.nowMs + durationMs,
  };

  const all = [...pruned.items, item];
  const items =
    all.length > MAX_ACTIVITY_ITEMS
      ? all.slice(all.length - MAX_ACTIVITY_ITEMS)
      : all;
  const seenEventIds = [...pruned.seenEventIds, event.eventId].slice(-MAX_SEEN_EVENT_IDS);

  return { ...pruned, enabled: true, items, seenEventIds };
}

export interface ActivityFeedItemTextModel {
  prefix: string | null;
  sign: "+" | "-";
  body: string;
  fullText: string;
  aggregated: boolean;
}

/** 统一计算单条动态的纯文本展示模型（单服沿用“进入频道/离开频道”，多服带来源前缀） */
export function formatActivityFeedItemText(
  item: ActivityFeedItem,
): ActivityFeedItemTextModel {
  const sign: "+" | "-" = item.kind === "join" ? "+" : "-";
  const isMultiServer = item.serverLabel !== undefined && item.serverLabel !== null;
  const action =
    item.kind === "join"
      ? isMultiServer
        ? "进入"
        : "进入频道"
      : isMultiServer
        ? "离开"
        : "离开频道";
  const nickname = sanitizeDisplayText(item.nickname);
  const count = Math.max(1, Math.trunc(item.aggregatedCount ?? 1));
  const verb = item.kind === "join" ? "joined" : "left";
  const body = bilingual(
    count > 1 ? `${count} 人${action}` : `${nickname} ${action}`,
    `${count > 1 ? `${count} people` : nickname} ${verb}${isMultiServer ? "" : " the channel"}`,
  );
  const prefix = isMultiServer && item.serverLabel ? `[${item.serverLabel}]` : null;
  const fullText = `${prefix ? `${prefix} ` : ""}${sign} ${body}`;
  return { prefix, sign, body, fullText, aggregated: count > 1 };
}

export interface ActivityFeedDirectionInput {
  /** 悬浮窗相对当前显示器工作区顶部的逻辑 Y 坐标 */
  logicalY?: number;
  /** 动态条整体所需逻辑高度 */
  requiredHeightPx: number;
  /** 显式给出的上方可用空间（优先于 logicalY） */
  availableTopPx?: number;
  /** 显式给出的下方可用空间 */
  availableBottomPx?: number;
  /** 顶部空间不足判定阈值，默认 84px */
  topThresholdPx?: number;
}

/**
 * 计算动态条自动展开方向（docs/PRD.md §5.3）：
 * 默认位于成员列表上方；上方空间不足时向下展开；上下都不足时向剩余空间更大一侧展开。
 */
export function resolveActivityFeedDirection(
  input: ActivityFeedDirectionInput,
): ActivityFeedDirection {
  const threshold = input.topThresholdPx ?? DEFAULT_ACTIVITY_TOP_THRESHOLD_PX;
  const topByY = input.logicalY;
  const topSpace =
    input.availableTopPx ?? topByY ?? Number.POSITIVE_INFINITY;
  const bottomSpace = input.availableBottomPx ?? Number.POSITIVE_INFINITY;

  const topInsufficientByY =
    topByY !== undefined && Number.isFinite(topByY) && topByY < threshold;
  const topInsufficientBySpace =
    Number.isFinite(topSpace) && topSpace < input.requiredHeightPx;

  if (!topInsufficientByY && !topInsufficientBySpace) {
    return "above";
  }

  const bottomInsufficient =
    Number.isFinite(bottomSpace) && bottomSpace < input.requiredHeightPx;
  if (!bottomInsufficient) {
    return "below";
  }

  return bottomSpace > topSpace ? "below" : "above";
}
