import { useEffect, useRef, useState } from "react";
import type { OverlayAlign } from "../../../../types/config";
import {
  formatActivityFeedItemText,
  type ActivityFeedDirection,
  type ActivityFeedItem,
} from "../activityFeed";
import {
  ACTIVITY_EXIT_DURATION_MS,
  buildActivityFeedRenderItems,
  computeActivityFeedLeaving,
  removeActivityFeedLeaving,
} from "../activityFeedView";

export interface ActivityFeedProps {
  items: readonly ActivityFeedItem[];
  direction?: ActivityFeedDirection;
  align?: OverlayAlign;
  /** 悬浮窗隐藏时暂停前端动画，避免后台 GPU/CPU 消耗 */
  paused?: boolean;
  /** 关闭动态条时立即清空退场状态 */
  enabled?: boolean;
  /** 会话标识变化时立即清空退场状态，避免旧会话提示残留 */
  sessionId?: string | null;
  /** 渲染条目总数（含退场中的条目）变化回调，供上层同步临时锚点偏移 */
  onRenderedCountChange?: (count: number) => void;
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * 进出频道临时动态条（docs/UI_SPEC.md §3.1 / §2.3）。
 * 纯文本渲染昵称，任意时刻最终渲染条目总数严格不超过 3 条，支持上下展开与左右镜像。
 */
export function ActivityFeed({
  items,
  direction = "above",
  align = "left",
  paused = false,
  enabled = true,
  sessionId,
  onRenderedCountChange,
}: ActivityFeedProps) {
  const [leavingItems, setLeavingItems] = useState<readonly ActivityFeedItem[]>([]);
  const leavingItemsRef = useRef<readonly ActivityFeedItem[]>([]);
  const previousItemsRef = useRef<readonly ActivityFeedItem[]>([]);
  const currentSessionId =
    sessionId !== undefined ? sessionId : (items[0]?.sessionId ?? null);
  const previousSessionRef = useRef<string | null>(currentSessionId);
  const timersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());

  const applyLeavingItems = (next: readonly ActivityFeedItem[]) => {
    leavingItemsRef.current = next;
    setLeavingItems(next);
  };

  const clearAllTimers = () => {
    for (const timer of timersRef.current) clearTimeout(timer);
    timersRef.current.clear();
  };

  useEffect(() => {
    const previousItems = previousItemsRef.current;
    previousItemsRef.current = items;
    const sessionChanged = previousSessionRef.current !== currentSessionId;
    previousSessionRef.current = currentSessionId;

    const immediateClear =
      paused || !enabled || sessionChanged || prefersReducedMotion();
    if (immediateClear) {
      clearAllTimers();
    }

    const result = computeActivityFeedLeaving(
      previousItems,
      items,
      leavingItemsRef.current,
      {
        paused,
        enabled,
        sessionChanged,
        reducedMotion: prefersReducedMotion(),
      },
    );

    const changed =
      result.leavingItems.length !== leavingItemsRef.current.length ||
      result.leavingItems.some(
        (item, index) => item.eventId !== leavingItemsRef.current[index]?.eventId,
      );
    if (changed) {
      applyLeavingItems(result.leavingItems);
    }

    if (result.newlyLeaving.length === 0) return;
    const expiredIds = new Set(result.newlyLeaving.map((item) => item.eventId));
    const timer = setTimeout(() => {
      timersRef.current.delete(timer);
      const next = removeActivityFeedLeaving(leavingItemsRef.current, expiredIds);
      if (next !== leavingItemsRef.current) {
        applyLeavingItems(next);
      }
    }, ACTIVITY_EXIT_DURATION_MS);
    timersRef.current.add(timer);
  }, [items, paused, enabled, currentSessionId]);

  useEffect(() => {
    const timers = timersRef.current;
    return () => {
      for (const timer of timers) clearTimeout(timer);
      timers.clear();
    };
  }, []);

  const visibleLeavingItems =
    paused || !enabled || prefersReducedMotion() ? [] : leavingItems;
  const rendered = buildActivityFeedRenderItems(items, visibleLeavingItems);

  useEffect(() => {
    onRenderedCountChange?.(rendered.length);
  }, [rendered.length, onRenderedCountChange]);

  useEffect(
    () => () => {
      onRenderedCountChange?.(0);
    },
    [onRenderedCountChange],
  );

  if (rendered.length === 0) return null;

  return (
    <div
      className="voice-activity-feed"
      data-direction={direction}
      data-align={align}
      data-paused={paused}
      role="log"
      aria-live="polite"
    >
      {rendered.map(({ item, leaving }) => {
        const { prefix, sign, body, fullText, aggregated } =
          formatActivityFeedItemText(item);
        return (
          <div
            key={item.eventId}
            className="voice-activity-item"
            data-kind={item.kind}
            data-leaving={leaving ? "true" : undefined}
            data-aggregated={aggregated ? "true" : undefined}
            title={fullText}
          >
            {prefix && (
              <span aria-hidden="true" className="voice-activity-prefix">
                {prefix}
              </span>
            )}
            <span aria-hidden="true" className="voice-activity-sign">
              {sign}
            </span>
            <span className="voice-activity-text">{body}</span>
          </div>
        );
      })}
    </div>
  );
}
