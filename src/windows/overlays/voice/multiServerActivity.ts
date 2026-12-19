import type {
  ActivityKind,
  DataSourceKind,
} from "../../../types/voice";
import {
  DEFAULT_ACTIVITY_DURATION_SEC,
  MAX_ACTIVITY_ITEMS,
  clampActivityDurationSec,
  type ActivityFeedItem,
} from "./activityFeed";
import { sanitizeDisplayText } from "./components/textSanitizer";

/** 同连接、同语音会话、同方向事件的固定聚合窗口（从首事件起算） */
export const ACTIVITY_AGGREGATION_WINDOW_MS = 500;
const MAX_SEEN_MULTI_EVENT_IDS = 1024;
const MAX_ACTIVITY_WINDOWS = 32;

export interface MultiActivityWindow {
  itemId: string;
  connectionKeyId: string;
  sessionId: string;
  kind: ActivityKind;
  startedAtMs: number;
  count: number;
}

export interface MultiServerActivityState {
  enabled: boolean;
  items: readonly ActivityFeedItem[];
  seenEventIds: readonly string[];
  windows: readonly MultiActivityWindow[];
}

export const initialMultiServerActivityState: MultiServerActivityState = {
  enabled: true,
  items: [],
  seenEventIds: [],
  windows: [],
};

export interface MultiActivityEventInput {
  eventId: string;
  sessionId: string;
  source: DataSourceKind;
  kind: ActivityKind;
  memberId: string;
  nickname: string;
  timestampMs: number;
  connectionKeyId: string;
  /** 标头形式服务器标签（如 "TS6·主服"），渲染时加方括号前缀 */
  serverLabel: string;
}

export interface ApplyMultiActivityOptions {
  nowMs: number;
  durationSec?: number;
  /** 动态条开关（关闭时仍消费事件 ID 防止重播） */
  enabled?: boolean;
  /** 本组当前是否可见并应产生动态条 */
  visible?: boolean;
}

export function syncMultiActivityEnabled(
  state: MultiServerActivityState,
  enabled: boolean,
): MultiServerActivityState {
  if (state.enabled === enabled && (enabled || (state.items.length === 0 && state.windows.length === 0))) {
    return state;
  }
  if (enabled) {
    return { ...state, enabled: true };
  }
  return {
    ...state,
    enabled: false,
    items: [],
    windows: [],
  };
}

/** 清理指定连接归属的动态条目与聚合窗口，不影响其他连接 */
export function clearConnectionActivity(
  state: MultiServerActivityState,
  connectionKeyId: string,
): MultiServerActivityState {
  const items = state.items.filter((item) => item.connectionKeyId !== connectionKeyId);
  const windows = state.windows.filter((window) => window.connectionKeyId !== connectionKeyId);
  if (items.length === state.items.length && windows.length === state.windows.length) {
    return state;
  }
  return { ...state, items, windows };
}

export function pruneMultiActivityItems(
  state: MultiServerActivityState,
  nowMs: number,
): MultiServerActivityState {
  if (state.items.length === 0) return state;
  const items = state.items.filter((item) => item.expiresAtMs > nowMs);
  if (items.length === state.items.length) return state;
  const itemIds = new Set(items.map((item) => item.eventId));
  const windows = state.windows.filter((window) => itemIds.has(window.itemId));
  return { ...state, items, windows };
}

export function getNextMultiActivityExpiryAtMs(
  state: MultiServerActivityState,
): number | null {
  let next: number | null = null;
  for (const item of state.items) {
    if (next === null || item.expiresAtMs < next) next = item.expiresAtMs;
  }
  return next;
}

export function applyMultiServerActivityEvent(
  state: MultiServerActivityState,
  event: MultiActivityEventInput,
  options: ApplyMultiActivityOptions,
): MultiServerActivityState {
  const pruned = pruneMultiActivityItems(state, options.nowMs);
  if (pruned.seenEventIds.includes(event.eventId)) return pruned;

  const seenEventIds = [...pruned.seenEventIds, event.eventId].slice(
    -MAX_SEEN_MULTI_EVENT_IDS,
  );
  const enabled = options.enabled ?? pruned.enabled;
  const visible = options.visible ?? true;

  if (!enabled) {
    return { ...pruned, enabled: false, items: [], windows: [], seenEventIds };
  }
  if (!visible) {
    return { ...pruned, seenEventIds };
  }

  const activeWindowIndex = findAggregationWindow(
    pruned,
    event,
    options.nowMs,
  );

  if (activeWindowIndex >= 0) {
    const window = pruned.windows[activeWindowIndex];
    const nextCount = window.count + 1;
    const windows = pruned.windows.map((entry, index) =>
      index === activeWindowIndex ? { ...entry, count: nextCount } : entry,
    );
    const items = pruned.items.map((item) =>
      item.eventId === window.itemId
        ? { ...item, aggregatedCount: nextCount }
        : item,
    );
    return { ...pruned, items, seenEventIds, windows };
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
    connectionKeyId: event.connectionKeyId,
    serverLabel: event.serverLabel,
    aggregatedCount: 1,
  };

  const allItems = [...pruned.items, item];
  const items =
    allItems.length > MAX_ACTIVITY_ITEMS
      ? allItems.slice(allItems.length - MAX_ACTIVITY_ITEMS)
      : allItems;
  const keptItemIds = new Set(items.map((entry) => entry.eventId));
  const windows = [
    ...pruned.windows.filter((window) => keptItemIds.has(window.itemId)),
    {
      itemId: event.eventId,
      connectionKeyId: event.connectionKeyId,
      sessionId: event.sessionId,
      kind: event.kind,
      startedAtMs: options.nowMs,
      count: 1,
    },
  ].slice(-MAX_ACTIVITY_WINDOWS);

  return { ...pruned, items, seenEventIds, windows };
}

function findAggregationWindow(
  state: MultiServerActivityState,
  event: MultiActivityEventInput,
  nowMs: number,
): number {
  const itemIds = new Set(state.items.map((item) => item.eventId));
  for (let index = state.windows.length - 1; index >= 0; index -= 1) {
    const window = state.windows[index];
    if (
      window.connectionKeyId === event.connectionKeyId &&
      window.sessionId === event.sessionId &&
      window.kind === event.kind &&
      itemIds.has(window.itemId) &&
      nowMs >= window.startedAtMs &&
      nowMs - window.startedAtMs < ACTIVITY_AGGREGATION_WINDOW_MS
    ) {
      return index;
    }
  }
  return -1;
}
