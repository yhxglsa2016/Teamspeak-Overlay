import type { OverlayAlign } from "../../../types/config";
import type { MultiLayoutGeometry } from "../../../types/overlay";
import {
  compareDecimalU64,
  type ConnectionKey,
  type DataSourceKind,
  type MicEvidence,
  type SyncState,
  type VoiceCollectionSnapshot,
  type VoiceSnapshot,
} from "../../../types/voice";
import {
  DEFAULT_ACTIVITY_TOP_THRESHOLD_PX,
  MAX_ACTIVITY_ITEMS,
  applyActivityEvent,
  getNextActivityExpiryAtMs,
  initialActivityFeedState,
  pruneActivityFeed,
  resolveActivityFeedDirection,
  syncActivityFeed,
  type ActivityFeedDirection,
  type ActivityFeedItem,
  type ActivityFeedState,
} from "./activityFeed";
import {
  allocateSeats,
  clampMaxVisibleUsers,
  type AllocatedSeat,
  type SeatAllocatorPreviousState,
} from "./seatAllocator";
import { requiredActivityHeightPx } from "./activityFeedView";
import { EDIT_SURFACE_PADDING_PX } from "./voiceOverlayLayout";
import {
  initialVoiceState,
  subscribeVoice,
  type VoiceSubscription,
  type VoiceSyncState,
  type VoiceTransport,
} from "./voiceSync";

import {
  connectionKeyId,
  subscribeVoiceCollection,
  type VoiceCollectionState,
  type VoiceCollectionTransport,
} from "./voiceCollectionSync";
import {
  computeGroupRowsHeightPx,
  computeMultiServerLayout,
  type MultiServerLayoutResult,
} from "./multiServerLayout";
import {
  applyMultiServerActivityEvent,
  clearConnectionActivity,
  getNextMultiActivityExpiryAtMs,
  initialMultiServerActivityState,
  pruneMultiActivityItems,
  syncMultiActivityEnabled,
  type MultiServerActivityState,
} from "./multiServerActivity";
import { resolveServerLabel } from "./serverLabels";
import {
  collectionTalkFrames,
  discardCollectionTalkFrames,
  type CollectionTalkFrame,
} from "./voicePerf";

export const MEMBER_ROW_HEIGHT_PX = 26;
export const MEMBER_ROW_GAP_PX = 2;
export const OVERFLOW_BADGE_HEIGHT_PX = 20;
export const OVERFLOW_BADGE_GAP_PX = 2;
export const DEFAULT_WORK_AREA_LOGICAL_HEIGHT = 1040;

export interface VoiceOverlaySettings {
  locked: boolean;
  actuallyVisible: boolean;
  hasValidData: boolean;
  logicalY: number;
  workAreaLogicalHeight: number;
  multiLayoutGeometry?: MultiLayoutGeometry;
  maxVisibleUsers: number;
  activityFeedEnabled: boolean;
  activityFeedDurationSec: number;
  accentColor: string;
  align: OverlayAlign;
  bgOpacity: number;
  scale: number;
}

export const DEFAULT_VOICE_OVERLAY_SETTINGS: VoiceOverlaySettings = {
  locked: true,
  actuallyVisible: true,
  hasValidData: false,
  logicalY: 24,
  workAreaLogicalHeight: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
  maxVisibleUsers: 8,
  activityFeedEnabled: true,
  activityFeedDurationSec: 4,
  accentColor: "#22C55E",
  align: "left",
  bgOpacity: 0.58,
  scale: 1,
};

export interface VoiceGroupViewState {
  key: ConnectionKey;
  keyId: string;
  source: ConnectionKey["source"];
  serverName: string | null;
  /** 标头纯文本，如 "TS6·主服" */
  label: string;
  /** 动态条前缀，如 "[TS6·主服]" */
  activityPrefix: string;
  micEvidence: MicEvidence;
  reconnecting: boolean;
  capacity: number;
  slots: readonly AllocatedSeat[];
  hiddenCount: number;
  hiddenTalkingCount: number;
  /** 占位或固定槽位预留高度（按有效容量计算） */
  reservedRowsHeightPx: number;
  sessionId: string | null;
  syncState: SyncState | null;
}

export interface VoiceOverlayViewState {
  nowMs: number;
  /** 悬浮窗不可见时为 true：停止动画与到期刷新 */
  paused: boolean;
  collectionFrames?: readonly CollectionTalkFrame[];
  ready: boolean;
  sessionId: string | null;
  source: DataSourceKind | null;
  syncState: SyncState | null;
  snapshot: VoiceSnapshot | null;
  slots: readonly AllocatedSeat[];
  hiddenCount: number;
  hiddenTalkingCount: number;
  activityItems: readonly ActivityFeedItem[];
  activityDirection: ActivityFeedDirection;
  /** 席位分配器给出的下一个时间边界 */
  nextRecomputeAtMs: number | null;
  /** 动态条下一个到期时刻 */
  nextActivityExpiryAtMs: number | null;
  /** 单次到期计时器实际计划的时刻（取席位与动态条最早值） */
  nextTimerAtMs: number | null;
  /** v1.1 多服同屏是否启用 */
  multiServer: boolean;
  layoutGeneration?: number;
  /** 多服分组视图（单服模式为空数组，沿用既有渲染路径） */
  groups: readonly VoiceGroupViewState[];
  /** 额外服务器摘要角标数量（0 表示不显示） */
  overflowServerCount: number;
  reserveEmptySummary?: boolean;
  /** 极端降级时隐藏动态条 */
  showActivityFeed: boolean;
  /** 极端降级态（仅保留最高优先级组标头与 1 行） */
  extreme: boolean;
  /** 动态条退场状态重置标识（多服按连接清理时静默清退场） */
  feedSessionId: string | null;
}

export type TimerHandle = unknown;

interface VoiceOverlayControllerCallbacks {
  settings?: Partial<VoiceOverlaySettings>;
  now?: () => number;
  setTimeout?: (callback: () => void, delayMs: number) => TimerHandle;
  clearTimeout?: (handle: TimerHandle) => void;
  onState: (state: VoiceOverlayViewState) => void;
  onError?: (error: unknown) => void;
}

export type VoiceOverlayControllerOptions = VoiceOverlayControllerCallbacks & (
  | { transport: VoiceTransport; collectionTransport?: never }
  | { transport?: never; collectionTransport: VoiceCollectionTransport;
      onCollectionState?: (state: VoiceCollectionState) => void }
);

const SETTINGS_KEYS: readonly (keyof VoiceOverlaySettings)[] = [
  "locked",
  "actuallyVisible",
  "hasValidData",
  "logicalY",
  "workAreaLogicalHeight",
  "maxVisibleUsers",
  "activityFeedEnabled",
  "activityFeedDurationSec",
  "accentColor",
  "align",
  "bgOpacity",
  "scale",
];

function defaultSetTimeout(callback: () => void, delayMs: number): TimerHandle {
  return globalThis.setTimeout(callback, delayMs);
}

function defaultClearTimeout(handle: TimerHandle): void {
  globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>);
}

export function requiredMemberHeightPx(
  slotCount: number,
  hasOverflow: boolean,
): number {
  if (slotCount <= 0) return 0;
  const rows =
    slotCount * MEMBER_ROW_HEIGHT_PX + (slotCount - 1) * MEMBER_ROW_GAP_PX;
  return rows + (hasOverflow ? OVERFLOW_BADGE_HEIGHT_PX + OVERFLOW_BADGE_GAP_PX : 0);
}

function sanitizeScale(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 1;
}

/**
 * 语音悬浮窗渲染控制器（纯 TS，零 DOM/Tauri 绑定）：
 * - 消费 subscribeVoice（监听、缓冲、拉取快照、断序重拉）；
 * - 驱动 allocateSeats 动态席位与稳定行位；
 * - 驱动进出频道动态条（3 条上限、停留秒数、会话清理）；
 * - 使用轻量单次 setTimeout 计时器在无新事件时精确推进 250ms/1500ms/15s 与动态条到期；
 * - 隐藏时停止计时与渲染刷新，重新可见后立即以当前时间重算最新状态。
 */
export class VoiceOverlayController {
  private readonly options: VoiceOverlayControllerOptions;
  private projectionKey: string | null = null;
  private readonly nowFn: () => number;
  private readonly setTimeoutFn: (callback: () => void, delayMs: number) => TimerHandle;
  private readonly clearTimeoutFn: (handle: TimerHandle) => void;
  private readonly onState: (state: VoiceOverlayViewState) => void;
  private readonly onError?: (error: unknown) => void;

  private settings: VoiceOverlaySettings;
  private voiceState: VoiceSyncState = initialVoiceState;
  private activityFeed: ActivityFeedState = initialActivityFeedState;
  private previousSeatState: SeatAllocatorPreviousState | undefined;
  private seatSessionKey: string | null = null;

  private collectionState: VoiceCollectionState | null = null;
  private wasMulti = false;
  private multiEpoch: string | null = null;
  private readonly groupSeats = new Map<
    string,
    { sessionKey: string | null; previousState?: SeatAllocatorPreviousState }
  >();
  private readonly groupCursors = new Map<
    string,
    { sessionId: string; revision: string; admission: string; consumed?: string; syncState: SyncState; reconnecting: boolean }
  >();
  private knownGroupIds = new Set<string>();
  private multiFeed: MultiServerActivityState = initialMultiServerActivityState;
  private feedResetCounter = 0;
  private frozenMulti: {
    viewEpoch: string;
    keysSignature: string;
    configSignature: string;
    geometrySignature: string;
    prioritySignature: string;
    result: MultiServerLayoutResult;
  } | null = null;
  private lastMultiResult: MultiServerLayoutResult | null = null;

  private timerHandle: TimerHandle = null;
  private hasTimer = false;
  private paused: boolean;
  private subscription: VoiceSubscription | null = null;
  private readyPromise: Promise<void> = Promise.resolve();
  private started = false;
  private disposed = false;
  private viewState: VoiceOverlayViewState | null = null;

  constructor(options: VoiceOverlayControllerOptions) {
    this.options = options;
    this.settings = {
      ...DEFAULT_VOICE_OVERLAY_SETTINGS,
      ...options.settings,
    };
    this.paused = !this.settings.actuallyVisible;
    this.nowFn = options.now ?? (() => Date.now());
    this.setTimeoutFn = options.setTimeout ?? defaultSetTimeout;
    this.clearTimeoutFn = options.clearTimeout ?? defaultClearTimeout;
    this.onState = options.onState;
    this.onError = options.onError;
  }

  /** 开始订阅语音通道；返回初始快照恢复完成的 promise（失败时清理订阅以便安全重试） */
  start(): Promise<void> {
    if (this.disposed) return Promise.resolve();
    if (this.started && this.subscription) {
      return this.readyPromise;
    }
    this.started = true;
    const onError = (error: unknown) => {
      if (!this.disposed) this.onError?.(error);
    };
    const subscription = this.options.collectionTransport
      ? subscribeVoiceCollection(
        this.options.collectionTransport,
        (state) => this.handleCollectionState(state),
        onError,
        () => this.paused,
      )
      : subscribeVoice(this.options.transport, (state) => this.handleVoiceState(state), onError);
    this.subscription = subscription;
    const ready = subscription.ready.catch((error: unknown) => {
      if (this.subscription === subscription) {
        subscription.dispose();
        this.subscription = null;
        this.started = false;
      }
      throw error;
    });
    this.readyPromise = ready;
    return ready;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clearTimer();
    this.subscription?.dispose();
    this.subscription = null;
    this.started = false;
  }

  /** 更新悬浮窗运行态设置（来自 overlay://state 或 overlay_ready） */
  setOverlayState(patch: Partial<VoiceOverlaySettings>): void {
    if (this.disposed) return;
    const previous = this.settings;
    const next: VoiceOverlaySettings = {
      ...previous,
      ...patch,
      // 防御非法配置值
      maxVisibleUsers: clampMaxVisibleUsers(
        patch.maxVisibleUsers ?? previous.maxVisibleUsers,
      ),
    };
    const geometryChanged =
      previous.multiLayoutGeometry?.generation !== next.multiLayoutGeometry?.generation;
    const changed = geometryChanged || SETTINGS_KEYS.some((key) => previous[key] !== next[key]);
    if (!changed) return;
    this.settings = next;

    const nowMs = this.nowFn();
    if (!next.actuallyVisible) {
      const wasVisible = previous.actuallyVisible;
      this.paused = true;
      for (const group of this.collectionState?.collection?.groups ?? []) discardCollectionTalkFrames(group);
      this.clearTimer();
      if (this.isMultiActive()) {
        if (next.multiLayoutGeometry && geometryChanged) {
          this.recomputeMultiAndPublish();
          return;
        }
        this.syncMultiFeedOnly(nowMs);
      } else {
        this.syncActivityFeedOnly(nowMs);
      }
      if (wasVisible) {
        const pausedView: VoiceOverlayViewState = this.viewState
          ? {
              ...this.viewState, paused: true, nowMs,
              activityItems: [], nextActivityExpiryAtMs: null, nextTimerAtMs: null,
              ...(this.viewState.multiServer ? {
                feedSessionId: this.multiFeedSessionId(),
              } : {}),
            }
          : this.createEmptyViewState(nowMs, true);
        this.viewState = pausedView;
        this.onState(pausedView);
      }
      return;
    }

    const wasPaused = this.paused;
    this.paused = false;
    if (this.isMultiActive()) {
      this.recomputeAndPublish();
    } else if (this.voiceState.snapshot) {
      this.recomputeAndPublish();
    } else if (wasPaused && this.options.collectionTransport) {
      this.recomputeAndPublish();
    } else if (wasPaused && this.viewState) {
      const visibleView: VoiceOverlayViewState = {
        ...this.viewState,
        paused: false,
        nowMs,
      };
      this.viewState = visibleView;
      this.onState(visibleView);
    }
  }

  getViewState(): VoiceOverlayViewState | null {
    return this.viewState;
  }

  private isMultiActive(): boolean {
    return (
      this.collectionState?.collection?.layout.multiServer.enabled === true &&
      this.collectionState.collection !== null
    );
  }

  private resetMultiRuntime(): void {
    this.groupSeats.clear();
    this.groupCursors.clear();
    this.knownGroupIds = new Set();
    this.multiFeed = initialMultiServerActivityState;
    this.frozenMulti = null;
    this.lastMultiResult = null;
    this.feedResetCounter = 0;
  }

  private handleCollectionState(state: VoiceCollectionState): void {
    if (this.disposed) return;
    this.collectionState = state;
    const collection = state.collection;
    if (collection?.layout.multiServer.enabled) {
      if (this.multiEpoch !== collection.viewEpoch) {
        this.multiEpoch = collection.viewEpoch;
        this.resetMultiRuntime();
        this.seatSessionKey = null;
        this.previousSeatState = undefined;
        this.activityFeed = initialActivityFeedState;
      }
      this.wasMulti = true;
      if (this.paused && !this.settings.multiLayoutGeometry) {
        this.syncMultiFeedOnly(this.nowFn());
      } else {
        this.recomputeAndPublish();
      }
      if (this.options.collectionTransport) this.options.onCollectionState?.(state);
      return;
    }

    if (this.wasMulti) {
      this.wasMulti = false;
      this.multiEpoch = null;
      this.resetMultiRuntime();
    }
    const group = collection?.groups[0];
    const key = group ? connectionKeyId(group.key) : null;
    const identity = key ? `${collection?.viewEpoch}:${key}` : null;
    if (identity !== this.projectionKey) {
      this.projectionKey = identity;
      this.seatSessionKey = null;
      this.activityFeed = initialActivityFeedState;
    }
    // 旧视图的数字字段仅供显示，集合排序始终使用原始十进制游标。
    this.handleVoiceState(group && key ? {
      snapshot: { ...group.snapshot, revision: Number(group.snapshot.revision) },
      sequence: Number(group.sequence),
      activities: state.activities.get(key)?.map((event) => ({
        ...event, connectionKey: event.key, serverLabel: event.serverLabel ?? undefined,
      })) ?? [],
    } : initialVoiceState);
    if (this.options.collectionTransport) this.options.onCollectionState?.(state);
  }

  private handleVoiceState(state: VoiceSyncState): void {
    if (this.disposed) return;
    const previous = this.voiceState;
    const resyncReset =
      isSameReadySession(previous.snapshot, state.snapshot) &&
      previous.activities.length > 0 &&
      state.activities.length === 0;
    this.voiceState = state;
    if (resyncReset) {
      // subscribeVoice 检测到 sequence 断层时清空 activities 并重拉快照；
      // 此时同步清空旧动态条，避免重同步期间残留旧进出提示。
      this.activityFeed = { ...this.activityFeed, items: [] };
    }
    if (this.paused) {
      // 隐藏时仅保留底层最新语音状态，不触发渲染刷新与计时器
      this.syncActivityFeedOnly(this.nowFn());
      return;
    }
    this.recomputeAndPublish();
  }

  private syncActivityFeedOnly(nowMs: number): void {
    const snapshot = this.voiceState.snapshot;
    const enabled = !this.paused && this.settings.activityFeedEnabled;
    let feed = syncActivityFeed(this.activityFeed, snapshot, { enabled });
    feed = pruneActivityFeed(feed, nowMs);
    for (const event of this.voiceState.activities) {
      feed = applyActivityEvent(feed, event, {
        nowMs,
        durationSec: this.settings.activityFeedDurationSec,
        enabled,
      });
    }
    this.activityFeed = feed;
  }

  private recomputeAndPublish(): void {
    if (this.disposed) return;
    if (this.isMultiActive()) {
      this.recomputeMultiAndPublish();
      return;
    }
    const nowMs = this.nowFn();
    const snapshot = this.voiceState.snapshot;
    const ready = snapshot?.syncState === "ready";

    let slots: readonly AllocatedSeat[] = [];
    let hiddenCount = 0;
    let hiddenTalkingCount = 0;
    let nextRecomputeAtMs: number | null = null;

    if (ready && snapshot) {
      const sessionKey = `${snapshot.source}:${snapshot.sessionId}`;
      if (this.seatSessionKey !== sessionKey) {
        this.seatSessionKey = sessionKey;
        this.previousSeatState = undefined;
      }
      const seatResult = allocateSeats({
        members: snapshot.members,
        maxVisibleUsers: this.settings.maxVisibleUsers,
        nowMs,
        previousState: this.previousSeatState,
      });
      this.previousSeatState = seatResult.nextState;
      slots = seatResult.slots;
      hiddenCount = seatResult.hiddenCount;
      hiddenTalkingCount = seatResult.hiddenTalkingCount;
      nextRecomputeAtMs = seatResult.nextRecomputeAtMs;
    } else {
      this.seatSessionKey = null;
      this.previousSeatState = undefined;
    }

    this.syncActivityFeedOnly(nowMs);
    const feed = this.activityFeed;
    const activityItems = feed.items;
    const projectedGroup = this.collectionState?.collection?.groups[0];
    const recovering = this.collectionState?.recoveringKeys.some(
      (key) => projectedGroup && connectionKeyId(key) === connectionKeyId(projectedGroup.key),
    );
    const collectionFrames = projectedGroup && !recovering
      ? collectionTalkFrames(projectedGroup, slots) : undefined;
    const nextActivityExpiryAtMs = getNextActivityExpiryAtMs(feed);
    const activityDirection = this.computeActivityDirection(
      slots.length,
      hiddenCount > 0,
    );

    const nextTimerAtMs = minNullable(nextRecomputeAtMs, nextActivityExpiryAtMs);
    const view: VoiceOverlayViewState = {
      nowMs,
      paused: false,
      collectionFrames,
      ready,
      sessionId: ready && snapshot ? snapshot.sessionId : null,
      source: ready && snapshot ? snapshot.source : null,
      syncState: snapshot?.syncState ?? null,
      snapshot: snapshot ?? null,
      slots,
      hiddenCount,
      hiddenTalkingCount,
      activityItems,
      activityDirection,
      nextRecomputeAtMs,
      nextActivityExpiryAtMs,
      nextTimerAtMs,
      multiServer: false,
      groups: [],
      overflowServerCount: 0,
      showActivityFeed: true,
      extreme: false,
      feedSessionId: ready && snapshot ? snapshot.sessionId : null,
    };
    this.viewState = view;
    this.scheduleTimer(nowMs, nextTimerAtMs);
    this.onState(view);
  }

  private resolveMultiLayout(
    collection: VoiceCollectionSnapshot,
  ): MultiServerLayoutResult {
    const config = collection.layout.multiServer;
    const effectiveFeedEnabled =
      collection.layout.activityFeedEnabled && this.settings.activityFeedEnabled;
    const keysSignature = collection.groups
      .map((entry) => connectionKeyId(entry.key))
      .join("|");
    const configSignature = [
      config.enabled,
      config.maxVisibleServers,
      config.maxVisibleUsersPerGroup,
      config.maxVisibleUsersTotal,
      collection.layout.overflowServerCount,
      effectiveFeedEnabled,
    ].join("|");
    const geometrySignature = [
      this.settings.logicalY,
      this.settings.workAreaLogicalHeight,
      this.settings.scale,
      this.settings.multiLayoutGeometry?.generation,
    ].join("|");
    const prioritySignature = collection.layout.heightPriorityKeys
      .map(connectionKeyId)
      .join("|");
    const statusChanged = collection.groups.some((entry) => {
      const previous = this.groupCursors.get(connectionKeyId(entry.key));
      return previous !== undefined && previous.reconnecting !== entry.reconnecting;
    });

    const frozen = this.frozenMulti;
    if (
      frozen &&
      frozen.viewEpoch === collection.viewEpoch &&
      frozen.keysSignature === keysSignature &&
      frozen.configSignature === configSignature &&
      frozen.geometrySignature === geometrySignature &&
      (statusChanged || frozen.prioritySignature === prioritySignature)
    ) {
      const statusByKey = new Map(
        collection.groups.map((entry) => [connectionKeyId(entry.key), entry.reconnecting]),
      );
      const result: MultiServerLayoutResult = {
        ...frozen.result,
        groups: frozen.result.groups.map((entry) => ({
          ...entry,
          reconnecting: statusByKey.get(entry.keyId) ?? entry.reconnecting,
        })),
      };
      this.frozenMulti = { ...frozen, prioritySignature, result };
      this.lastMultiResult = result;
      return result;
    }

    const frozenCapacities = new Map<string, number>();
    if (this.lastMultiResult) {
      for (const entry of this.lastMultiResult.groups) {
        frozenCapacities.set(entry.keyId, entry.capacity);
      }
    }
    const result = computeMultiServerLayout({
      groups: collection.groups.map((entry) => ({
        key: entry.key,
        reconnecting: entry.reconnecting,
      })),
      layout: {
        ...collection.layout,
        activityFeedEnabled: effectiveFeedEnabled,
      },
      geometry: {
        logicalY: this.settings.logicalY,
        workAreaLogicalHeight: this.settings.workAreaLogicalHeight,
        scale: this.settings.scale,
        target: this.settings.multiLayoutGeometry,
      },
      frozenCapacities,
    });
    this.frozenMulti = {
      viewEpoch: collection.viewEpoch,
      keysSignature,
      configSignature,
      geometrySignature,
      prioritySignature,
      result,
    };
    this.lastMultiResult = result;
    return result;
  }

  private multiFeedSessionId(): string {
    return `${this.multiEpoch}:${this.feedResetCounter}`;
  }

  private syncMultiActivity(
    collection: VoiceCollectionSnapshot,
    result: MultiServerLayoutResult,
    state: VoiceCollectionState,
    nowMs: number,
  ): void {
    const groupsById = new Map(
      collection.groups.map((entry) => [connectionKeyId(entry.key), entry]),
    );
    const recovering = new Set(state.recoveringKeys.map(connectionKeyId));
    const currentIds = new Set(groupsById.keys());
    const displayedIds = new Set(result.groups.map((entry) => entry.keyId));
    let feed = this.multiFeed;
    let clearedAny = false;

    for (const previousId of this.knownGroupIds) {
      if (currentIds.has(previousId)) continue;
      const next = clearConnectionActivity(feed, previousId);
      if (next !== feed) {
        feed = next;
        clearedAny = true;
      }
    }

    for (const [id, group] of groupsById) {
      const previous = this.groupCursors.get(id);
      const cursor = {
        sessionId: group.snapshot.sessionId,
        revision: group.snapshot.revision,
        admission: state.admissions.get(id)!,
        syncState: group.snapshot.syncState,
        reconnecting: group.reconnecting,
      };
      const unready =
        group.reconnecting ||
        group.snapshot.syncState !== "ready" ||
        recovering.has(id) ||
        !displayedIds.has(id);
      const scopeChanged =
        previous !== undefined &&
        (previous.sessionId !== cursor.sessionId ||
          previous.revision !== cursor.revision ||
          previous.admission !== cursor.admission);
      if (unready || scopeChanged) {
        const next = clearConnectionActivity(feed, id);
        if (next !== feed) {
          feed = next;
          clearedAny = true;
        }
      }
      this.groupCursors.set(id, { ...cursor, consumed: scopeChanged ? undefined : previous?.consumed });
    }
    for (const id of [...this.groupCursors.keys()]) {
      if (!currentIds.has(id)) this.groupCursors.delete(id);
    }
    this.knownGroupIds = currentIds;

    const feedEnabled =
      !this.paused &&
      collection.layout.activityFeedEnabled &&
      this.settings.activityFeedEnabled &&
      result.showActivityFeed;
    const previousEnabled = feed.enabled;
    feed = syncMultiActivityEnabled(feed, feedEnabled);
    if (previousEnabled && !feedEnabled) clearedAny = true;
    feed = pruneMultiActivityItems(feed, nowMs);

    for (const [keyId, events] of state.activities) {
      const group = groupsById.get(keyId);
      if (!group) continue;
      const resolved = resolveServerLabel(
        group.key,
        group.snapshot.serverName,
      );
      const visible =
        feedEnabled &&
        displayedIds.has(keyId) &&
        !group.reconnecting &&
        group.snapshot.syncState === "ready" &&
        !recovering.has(keyId);
      const cursor = this.groupCursors.get(keyId)!;
      for (const event of events) {
        if (cursor.consumed !== undefined && compareDecimalU64(event.sequence, cursor.consumed) <= 0) continue;
        cursor.consumed = event.sequence;
        feed = applyMultiServerActivityEvent(
          feed,
          {
            eventId: event.eventId,
            sessionId: event.sessionId,
            source: event.source,
            kind: event.kind,
            memberId: event.memberId,
            nickname: event.nickname,
            timestampMs: event.timestampMs,
            connectionKeyId: keyId,
            serverLabel: resolved.headerLabel,
          },
          {
            nowMs,
            durationSec: this.settings.activityFeedDurationSec,
            enabled: feedEnabled,
            visible,
          },
        );
      }
    }
    this.multiFeed = feed;
    if (clearedAny) this.feedResetCounter += 1;
  }

  private syncMultiFeedOnly(nowMs: number): void {
    const state = this.collectionState;
    const collection = state?.collection;
    if (!state || !collection) return;
    const result = this.resolveMultiLayout(collection);
    this.syncMultiActivity(collection, result, state, nowMs);
  }

  private recomputeMultiAndPublish(): void {
    const state = this.collectionState;
    const collection = state?.collection;
    if (!state || !collection) return;
    const nowMs = this.nowFn();
    const result = this.resolveMultiLayout(collection);
    this.syncMultiActivity(collection, result, state, nowMs);

    const groupsById = new Map(
      collection.groups.map((entry) => [connectionKeyId(entry.key), entry]),
    );
    const currentIds = new Set(groupsById.keys());
    for (const id of [...this.groupSeats.keys()]) {
      if (!currentIds.has(id)) this.groupSeats.delete(id);
    }

    const groupViews: VoiceGroupViewState[] = [];
    let collectionFrames: CollectionTalkFrame[] | undefined;
    let nextRecomputeAtMs: number | null = null;
    let firstAliveView: VoiceGroupViewState | null = null;

    for (const layoutGroup of result.groups) {
      const group = groupsById.get(layoutGroup.keyId);
      if (!group) continue;
      const resolved = resolveServerLabel(
        group.key,
        group.snapshot.serverName,
      );
      let slots: readonly AllocatedSeat[] = [];
      let hiddenCount = 0;
      let hiddenTalkingCount = 0;

      if (group.reconnecting) {
        this.groupSeats.delete(layoutGroup.keyId);
      } else if (group.snapshot.syncState === "ready") {
        const sessionKey = `${layoutGroup.keyId}:${group.snapshot.sessionId}`;
        let runtime = this.groupSeats.get(layoutGroup.keyId);
        if (!runtime || runtime.sessionKey !== sessionKey) {
          runtime = { sessionKey, previousState: undefined };
          this.groupSeats.set(layoutGroup.keyId, runtime);
        }
        const seatResult = allocateSeats({
          members: group.snapshot.members,
          maxVisibleUsers: layoutGroup.capacity,
          minimumCapacity: 1,
          nowMs,
          previousState: runtime.previousState,
        });
        runtime.previousState = seatResult.nextState;
        slots = seatResult.slots;
        hiddenCount = seatResult.hiddenCount;
        hiddenTalkingCount = seatResult.hiddenTalkingCount;
        nextRecomputeAtMs = minNullable(
          nextRecomputeAtMs,
          seatResult.nextRecomputeAtMs,
        );
      } else {
        this.groupSeats.delete(layoutGroup.keyId);
      }

      const view: VoiceGroupViewState = {
        key: group.key,
        keyId: layoutGroup.keyId,
        source: group.key.source,
        serverName: group.snapshot.serverName,
        label: resolved.headerLabel,
        activityPrefix: resolved.activityPrefix,
        micEvidence: group.reconnecting ? "none" : group.micEvidence,
        reconnecting: group.reconnecting,
        capacity: layoutGroup.capacity,
        slots,
        hiddenCount,
        hiddenTalkingCount,
        reservedRowsHeightPx: computeGroupRowsHeightPx(layoutGroup.capacity),
        sessionId: group.snapshot.sessionId,
        syncState: group.snapshot.syncState,
      };
      groupViews.push(view);
      if (!state.recoveringKeys.some((key) => connectionKeyId(key) === layoutGroup.keyId)) {
        const frames = collectionTalkFrames(group, slots);
        if (frames) (collectionFrames ??= []).push(...frames);
      }
      if (
        !firstAliveView &&
        !group.reconnecting &&
        group.snapshot.syncState === "ready"
      ) {
        firstAliveView = view;
      }
    }

    // Freeze the summary slot, but count only live groups outside the visible rows.
    const overflowServerCount = result.extreme || !result.groups.length
      ? 0
      : collection.layout.overflowServerCount + collection.groups.filter(
          (group) => !group.reconnecting && !groupViews.some(
            (view) => view.keyId === connectionKeyId(group.key),
          ),
        ).length;
    const firstAliveGroup = firstAliveView
      ? groupsById.get(firstAliveView.keyId)
      : null;
    const legacySnapshot: VoiceSnapshot | null = firstAliveGroup
      ? {
          ...firstAliveGroup.snapshot,
          revision: Number(firstAliveGroup.snapshot.revision),
        }
      : null;
    const feed = this.multiFeed;
    const activityItems = feed.items;
    const nextActivityExpiryAtMs = getNextMultiActivityExpiryAtMs(feed);
    const nextTimerAtMs = minNullable(nextRecomputeAtMs, nextActivityExpiryAtMs);

    const view: VoiceOverlayViewState = {
      nowMs,
      paused: this.paused,
      collectionFrames,
      ready: legacySnapshot?.syncState === "ready",
      sessionId: legacySnapshot?.sessionId ?? null,
      source: legacySnapshot?.source ?? null,
      syncState: legacySnapshot?.syncState ?? null,
      snapshot: legacySnapshot,
      slots: firstAliveView?.slots ?? [],
      hiddenCount: firstAliveView?.hiddenCount ?? 0,
      hiddenTalkingCount: firstAliveView?.hiddenTalkingCount ?? 0,
      activityItems,
      activityDirection: result.direction,
      nextRecomputeAtMs,
      nextActivityExpiryAtMs,
      nextTimerAtMs,
      multiServer: true,
      layoutGeneration: this.settings.multiLayoutGeometry?.generation,
      groups: groupViews,
      overflowServerCount,
      reserveEmptySummary: result.overflowSummaryCount > 0 && overflowServerCount === 0,
      showActivityFeed: result.showActivityFeed,
      extreme: result.extreme,
      feedSessionId: this.multiFeedSessionId(),
    };
    this.viewState = view;
    this.scheduleTimer(nowMs, nextTimerAtMs);
    this.onState(view);
  }

  private scheduleTimer(nowMs: number, nextTimerAtMs: number | null): void {
    this.clearTimer();
    if (this.paused || nextTimerAtMs === null) return;
    const delayMs = Math.max(0, nextTimerAtMs - nowMs);
    this.hasTimer = true;
    this.timerHandle = this.setTimeoutFn(() => {
      if (this.disposed) return;
      this.hasTimer = false;
      this.timerHandle = null;
      if (this.paused) return;
      this.recomputeAndPublish();
    }, delayMs);
  }

  private clearTimer(): void {
    if (!this.hasTimer) return;
    this.hasTimer = false;
    const handle = this.timerHandle;
    this.timerHandle = null;
    this.clearTimeoutFn(handle);
  }

  private computeActivityDirection(
    slotCount: number,
    hasOverflow: boolean,
  ): ActivityFeedDirection {
    const scale = sanitizeScale(this.settings.scale);
    const maxScaledActivityHeight =
      requiredActivityHeightPx(MAX_ACTIVITY_ITEMS) * scale;
    const scaledMemberHeight =
      requiredMemberHeightPx(slotCount, hasOverflow) * scale;
    const availableTopPx = Math.max(
      0,
      this.settings.logicalY - EDIT_SURFACE_PADDING_PX * scale,
    );
    const availableBottomPx = Math.max(
      0,
      this.settings.workAreaLogicalHeight -
        (this.settings.logicalY + scaledMemberHeight),
    );
    return resolveActivityFeedDirection({
      logicalY: this.settings.logicalY,
      availableTopPx,
      availableBottomPx,
      requiredHeightPx: maxScaledActivityHeight,
      topThresholdPx: DEFAULT_ACTIVITY_TOP_THRESHOLD_PX * scale,
    });
  }

  private createEmptyViewState(nowMs: number, paused: boolean): VoiceOverlayViewState {
    return {
      nowMs,
      paused,
      ready: false,
      sessionId: null,
      source: null,
      syncState: null,
      snapshot: null,
      slots: [],
      hiddenCount: 0,
      hiddenTalkingCount: 0,
      activityItems: [],
      activityDirection: this.computeActivityDirection(0, false),
      nextRecomputeAtMs: null,
      nextActivityExpiryAtMs: null,
      nextTimerAtMs: null,
      multiServer: false,
      groups: [],
      overflowServerCount: 0,
      showActivityFeed: true,
      extreme: false,
      feedSessionId: null,
    };
  }
}

function minNullable(a: number | null, b: number | null): number | null {
  if (a === null) return b;
  if (b === null) return a;
  return Math.min(a, b);
}

function isSameReadySession(
  previous: VoiceSnapshot | null,
  current: VoiceSnapshot | null,
): boolean {
  return (
    previous !== null &&
    current !== null &&
    previous.syncState === "ready" &&
    current.syncState === "ready" &&
    previous.sessionId === current.sessionId &&
    previous.source === current.source
  );
}
