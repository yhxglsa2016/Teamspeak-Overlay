import type { OverlayAlign } from "../../../types/config";
import type {
  DataSourceKind,
  SyncState,
  VoiceSnapshot,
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

export interface VoiceOverlayViewState {
  nowMs: number;
  /** 悬浮窗不可见时为 true：停止动画与到期刷新 */
  paused: boolean;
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
    const changed = SETTINGS_KEYS.some((key) => previous[key] !== next[key]);
    if (!changed) return;
    this.settings = next;

    const nowMs = this.nowFn();
    if (!next.actuallyVisible) {
      const wasVisible = previous.actuallyVisible;
      this.paused = true;
      this.clearTimer();
      this.syncActivityFeedOnly(nowMs);
      if (wasVisible) {
        const pausedView: VoiceOverlayViewState = this.viewState
          ? { ...this.viewState, paused: true, nowMs }
          : this.createEmptyViewState(nowMs, true);
        this.viewState = pausedView;
        this.onState(pausedView);
      }
      return;
    }

    const wasPaused = this.paused;
    this.paused = false;
    if (this.voiceState.snapshot) {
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

  private handleCollectionState(state: VoiceCollectionState): void {
    if (this.disposed) return;
    const collection = state.collection;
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
    let feed = syncActivityFeed(this.activityFeed, snapshot, {
      enabled: this.settings.activityFeedEnabled,
    });
    feed = pruneActivityFeed(feed, nowMs);
    for (const event of this.voiceState.activities) {
      feed = applyActivityEvent(feed, event, {
        nowMs,
        durationSec: this.settings.activityFeedDurationSec,
        enabled: this.settings.activityFeedEnabled,
      });
    }
    this.activityFeed = feed;
  }

  private recomputeAndPublish(): void {
    if (this.disposed) return;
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
    const nextActivityExpiryAtMs = getNextActivityExpiryAtMs(feed);
    const activityDirection = this.computeActivityDirection(
      slots.length,
      hiddenCount > 0,
    );

    const nextTimerAtMs = minNullable(nextRecomputeAtMs, nextActivityExpiryAtMs);
    const view: VoiceOverlayViewState = {
      nowMs,
      paused: false,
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
