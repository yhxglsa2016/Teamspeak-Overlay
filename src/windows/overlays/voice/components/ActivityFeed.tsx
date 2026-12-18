import { useEffect, useRef, useState } from "react";
import type { OverlayAlign } from "../../../../types/config";
import type { ActivityFeedDirection, ActivityFeedItem } from "../activityFeed";
import { sanitizeDisplayText } from "./textSanitizer";

const ACTIVITY_EXIT_DURATION_MS = 160;

export interface ActivityFeedProps {
  items: readonly ActivityFeedItem[];
  direction?: ActivityFeedDirection;
  align?: OverlayAlign;
  /** 悬浮窗隐藏时暂停前端动画，避免后台 GPU/CPU 消耗 */
  paused?: boolean;
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * 进出频道临时动态条（docs/UI_SPEC.md §3.1 / §2.3）。
 * 纯文本渲染昵称，最多由上层控制在 3 条，支持上下展开与左右镜像。
 */
export function ActivityFeed({
  items,
  direction = "above",
  align = "left",
  paused = false,
}: ActivityFeedProps) {
  const [leavingItems, setLeavingItems] = useState<readonly ActivityFeedItem[]>([]);
  const previousItemsRef = useRef<readonly ActivityFeedItem[]>([]);
  const timersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());

  useEffect(() => {
    const previous = previousItemsRef.current;
    previousItemsRef.current = items;

    if (paused || prefersReducedMotion()) {
      setLeavingItems([]);
      return;
    }

    const currentIds = new Set(items.map((item) => item.eventId));
    const removed = previous.filter((item) => !currentIds.has(item.eventId));
    if (removed.length === 0) return;

    setLeavingItems((existing) => {
      const known = new Set(existing.map((item) => item.eventId));
      const merged = [...existing, ...removed.filter((item) => !known.has(item.eventId))];
      return merged;
    });

    const timer = setTimeout(() => {
      timersRef.current.delete(timer);
      setLeavingItems((existing) =>
        existing.filter((item) => !removed.some((gone) => gone.eventId === item.eventId)),
      );
    }, ACTIVITY_EXIT_DURATION_MS);
    timersRef.current.add(timer);
  }, [items, paused]);

  useEffect(() => {
    if (!paused) return;
    for (const timer of timersRef.current) clearTimeout(timer);
    timersRef.current.clear();
    setLeavingItems([]);
  }, [paused]);

  useEffect(() => {
    const timers = timersRef.current;
    return () => {
      for (const timer of timers) clearTimeout(timer);
      timers.clear();
    };
  }, []);

  const leavingIds = new Set(leavingItems.map((item) => item.eventId));
  const rendered: Array<{ item: ActivityFeedItem; leaving: boolean }> = [
    ...leavingItems.map((item) => ({ item, leaving: true })),
    ...items
      .filter((item) => !leavingIds.has(item.eventId))
      .map((item) => ({ item, leaving: false })),
  ];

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
        const sign = item.kind === "join" ? "+" : "-";
        const action = item.kind === "join" ? "进入频道" : "离开频道";
        const nickname = sanitizeDisplayText(item.nickname);
        const text = `${nickname} ${action}`;
        return (
          <div
            key={item.eventId}
            className="voice-activity-item"
            data-kind={item.kind}
            data-leaving={leaving ? "true" : undefined}
            title={`${sign} ${text}`}
          >
            <span aria-hidden="true" className="voice-activity-sign">
              {sign}
            </span>
            <span className="voice-activity-text">{text}</span>
          </div>
        );
      })}
    </div>
  );
}
