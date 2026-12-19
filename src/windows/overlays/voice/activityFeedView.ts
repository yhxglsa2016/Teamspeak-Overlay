import { MAX_ACTIVITY_ITEMS, type ActivityFeedItem } from "./activityFeed";

/** 动态条退场动画时长（docs/UI_SPEC.md §2.3） */
export const ACTIVITY_EXIT_DURATION_MS = 160;
const ACTIVITY_ITEM_HEIGHT_PX = 22;
const ACTIVITY_ITEM_GAP_PX = 3;
const ACTIVITY_MEMBER_GAP_PX = 4;

export function requiredActivityHeightPx(itemCount: number): number {
  if (itemCount <= 0) return 0;
  return itemCount * ACTIVITY_ITEM_HEIGHT_PX +
    (itemCount - 1) * ACTIVITY_ITEM_GAP_PX + ACTIVITY_MEMBER_GAP_PX;
}

export interface ActivityFeedRenderEntry {
  item: ActivityFeedItem;
  leaving: boolean;
}

export interface ActivityFeedLeavingOptions {
  paused: boolean;
  enabled: boolean;
  sessionChanged: boolean;
  reducedMotion: boolean;
}

export interface ActivityFeedLeavingResult {
  leavingItems: readonly ActivityFeedItem[];
  newlyLeaving: readonly ActivityFeedItem[];
}

function capActiveItems(items: readonly ActivityFeedItem[]): readonly ActivityFeedItem[] {
  return items.length > MAX_ACTIVITY_ITEMS
    ? items.slice(items.length - MAX_ACTIVITY_ITEMS)
    : items;
}

/**
 * 计算动态条退场集合，严格保证 `leavingItems.length + activeItems.length <= MAX_ACTIVITY_ITEMS`：
 * - 暂停、关闭、会话切换或减弱动态效果时立即清空退场条目；
 * - 仅当活跃条目少于上限时，才允许最多 `MAX_ACTIVITY_ITEMS - items.length` 条自然到期条目进入退场动画；
 * - 第 4 条到达引发超限淘汰时，`items.length === MAX_ACTIVITY_ITEMS`，被挤出的旧条立即移除不占位。
 */
export function computeActivityFeedLeaving(
  previousItems: readonly ActivityFeedItem[],
  items: readonly ActivityFeedItem[],
  existingLeaving: readonly ActivityFeedItem[],
  options: ActivityFeedLeavingOptions,
): ActivityFeedLeavingResult {
  const activeItems = capActiveItems(items);
  const activeIds = new Set(activeItems.map((item) => item.eventId));
  const survivingExisting = existingLeaving.filter(
    (item) => !activeIds.has(item.eventId),
  );

  if (
    options.paused ||
    !options.enabled ||
    options.sessionChanged ||
    options.reducedMotion
  ) {
    return { leavingItems: [], newlyLeaving: [] };
  }

  const budget = Math.max(0, MAX_ACTIVITY_ITEMS - activeItems.length);
  if (budget === 0) {
    return { leavingItems: [], newlyLeaving: [] };
  }

  const allowedExisting = survivingExisting.slice(0, budget);
  const existingIds = new Set(allowedExisting.map((item) => item.eventId));
  const remainingBudget = budget - allowedExisting.length;
  const removed = previousItems.filter(
    (item) =>
      !activeIds.has(item.eventId) &&
      !existingIds.has(item.eventId) &&
      !survivingExisting.some((gone) => gone.eventId === item.eventId),
  );
  const newlyLeaving =
    remainingBudget > 0 ? removed.slice(-remainingBudget) : [];

  return {
    leavingItems: [...allowedExisting, ...newlyLeaving].slice(0, budget),
    newlyLeaving,
  };
}

/** 从退场集合中移除已完成退场的条目 */
export function removeActivityFeedLeaving(
  leavingItems: readonly ActivityFeedItem[],
  expiredEventIds: ReadonlySet<string>,
): readonly ActivityFeedItem[] {
  const next = leavingItems.filter((item) => !expiredEventIds.has(item.eventId));
  return next.length === leavingItems.length ? leavingItems : next;
}

/**
 * 构建最终渲染列表：退场条目在前、活跃条目在后，总数严格 `<= MAX_ACTIVITY_ITEMS`。
 */
export function buildActivityFeedRenderItems(
  items: readonly ActivityFeedItem[],
  leavingItems: readonly ActivityFeedItem[],
): ActivityFeedRenderEntry[] {
  const activeItems = capActiveItems(items);
  const activeIds = new Set(activeItems.map((item) => item.eventId));
  const maxLeaving = Math.max(0, MAX_ACTIVITY_ITEMS - activeItems.length);
  const leaving = leavingItems
    .filter((item) => !activeIds.has(item.eventId))
    .slice(0, maxLeaving);
  return [
    ...leaving.map((item) => ({ item, leaving: true })),
    ...activeItems.map((item) => ({ item, leaving: false })),
  ];
}
