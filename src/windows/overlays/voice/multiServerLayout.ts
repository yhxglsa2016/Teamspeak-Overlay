import type {
  ConnectionKey,
  MultiServerLayout,
  VoiceCollectionLayout,
} from "../../../types/voice";
import type { MultiLayoutGeometry } from "../../../types/overlay";
import type { ActivityFeedDirection } from "./activityFeed";
import { DEFAULT_ACTIVITY_TOP_THRESHOLD_PX } from "./activityFeed";
import { connectionKeyId } from "./serverLabels";
import {
  EDIT_SURFACE_PADDING_PX,
  computeVoiceTopOffsetLogical,
} from "./voiceOverlayLayout";

/** 多服分组标头与成员几何（docs/UI_SPEC.md §3.5） */
export const GROUP_HEADER_HEIGHT_PX = 18;
export const GROUP_HEADER_MEMBER_GAP_PX = 2;
export const GROUP_GAP_PX = 6;
export const GROUP_MEMBER_ROW_HEIGHT_PX = 26;
export const GROUP_MEMBER_ROW_GAP_PX = 2;
export const GROUP_OVERFLOW_BADGE_HEIGHT_PX = 20;
export const GROUP_OVERFLOW_BADGE_GAP_PX = 2;
/** 每组固定预留的折叠角标高度（20 + 2） */
export const GROUP_OVERFLOW_RESERVED_HEIGHT_PX =
  GROUP_OVERFLOW_BADGE_HEIGHT_PX + GROUP_OVERFLOW_BADGE_GAP_PX;
export const EXTRA_SERVERS_SUMMARY_HEIGHT_PX = 20;
export const EXTRA_SERVERS_SUMMARY_GAP_PX = 2;
export const EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX =
  EXTRA_SERVERS_SUMMARY_HEIGHT_PX + EXTRA_SERVERS_SUMMARY_GAP_PX;
/** 向下动态条固定保留槽位：3 条(22) + 2 间距(3) + 4px 边距 = 76px，另加 4px 间隔 */
export const BELOW_ACTIVITY_RESERVED_HEIGHT_PX = 76 + 4;
export const MAX_OVERLAY_LOGICAL_HEIGHT_PX = 900;
export const SURFACE_VERTICAL_MARGINS_PX = EDIT_SURFACE_PADDING_PX * 2;

export const MULTI_SERVER_CONFIG_DEFAULTS = {
  maxVisibleServers: 3,
  maxVisibleUsersPerGroup: 5,
  maxVisibleUsersTotal: 12,
} as const;

export function clampMultiServerLayout(
  config: MultiServerLayout,
): MultiServerLayout {
  const int = (value: number, fallback: number) =>
    Number.isFinite(value) ? Math.trunc(value) : fallback;
  return {
    enabled: Boolean(config.enabled),
    maxVisibleServers: Math.min(
      5,
      Math.max(2, int(config.maxVisibleServers, MULTI_SERVER_CONFIG_DEFAULTS.maxVisibleServers)),
    ),
    maxVisibleUsersPerGroup: Math.min(
      10,
      Math.max(
        2,
        int(config.maxVisibleUsersPerGroup, MULTI_SERVER_CONFIG_DEFAULTS.maxVisibleUsersPerGroup),
      ),
    ),
    maxVisibleUsersTotal: Math.min(
      20,
      Math.max(4, int(config.maxVisibleUsersTotal, MULTI_SERVER_CONFIG_DEFAULTS.maxVisibleUsersTotal)),
    ),
  };
}

export interface MultiLayoutGroupInput {
  key: ConnectionKey;
  reconnecting: boolean;
}

export interface MultiServerGeometry {
  /** 保存的锚点逻辑 Y（DPI 逻辑坐标，未除以用户缩放） */
  logicalY: number;
  /** 工作区逻辑高度（DPI 逻辑坐标，未除以用户缩放） */
  workAreaLogicalHeight: number;
  scale: number;
  target?: MultiLayoutGeometry;
}

export interface MultiServerLayoutInput {
  /** 按集合展示顺序排列的分组 */
  groups: readonly MultiLayoutGroupInput[];
  layout: Pick<
    VoiceCollectionLayout,
    "multiServer" | "activityFeedEnabled" | "overflowServerCount" | "heightPriorityKeys"
  >;
  geometry: MultiServerGeometry;
  /** 断线占位组需保留的原有效容量（按 keyId） */
  frozenCapacities?: ReadonlyMap<string, number>;
}

export interface MultiGroupLayout {
  key: ConnectionKey;
  keyId: string;
  reconnecting: boolean;
  /** 有效容量（多服最低 1） */
  capacity: number;
}

export interface MultiServerLayoutResult {
  direction: ActivityFeedDirection;
  groups: readonly MultiGroupLayout[];
  /** 额外服务器摘要数量；0 表示不显示摘要 */
  overflowSummaryCount: number;
  /** 极端降级时省略动态条 */
  showActivityFeed: boolean;
  /** 极端降级时省略折叠角标与摘要 */
  showBadges: boolean;
  extreme: boolean;
  /** 0 正常；1 减额外席位；2 压缩基础席位；3 裁减展示组数；4 极端单组单行 */
  degradedStep: 0 | 1 | 2 | 3 | 4;
  topOffsetLogical: number;
  totalHeightPx: number;
  maxHeightPx: number;
}

export interface MultiGroupQuotaInput {
  groups: readonly MultiLayoutGroupInput[];
  multiServer: MultiServerLayout;
  frozenCapacities?: ReadonlyMap<string, number>;
}

export interface MultiGroupQuotaResult {
  capacities: Map<string, number>;
  /** 额外席位分配顺序（用于第①步逆序回收） */
  extraOrder: string[];
}

/**
 * 全局人数配额纯函数：
 * - 存活组先分配 2 个基础席位；断线占位组预扣保留容量且不分配额外席位；
 * - 起始容量未超全局上限时，按展示顺序每轮为存活组追加 1 个至全局预算或组上限；
 * - 不读取成员发言状态，避免某组突发发言跨组抢位。
 */
export function allocateMultiServerQuotas(
  input: MultiGroupQuotaInput,
): MultiGroupQuotaResult {
  const config = clampMultiServerLayout(input.multiServer);
  const base = Math.min(2, config.maxVisibleUsersPerGroup);
  const capacities = new Map<string, number>();
  const extraOrder: string[] = [];
  const aliveGroups: MultiLayoutGroupInput[] = [];
  let reserved = 0;

  for (const group of input.groups) {
    const id = connectionKeyId(group.key);
    if (group.reconnecting) {
      const frozen = input.frozenCapacities?.get(id);
      const capacity = Math.min(
        config.maxVisibleUsersPerGroup,
        Math.max(1, Number.isFinite(frozen) ? Math.trunc(frozen as number) : base),
      );
      capacities.set(id, capacity);
      reserved += capacity;
    } else {
      capacities.set(id, base);
      reserved += base;
      aliveGroups.push(group);
    }
  }

  if (reserved <= config.maxVisibleUsersTotal && aliveGroups.length > 0) {
    let remaining = config.maxVisibleUsersTotal - reserved;
    while (remaining > 0) {
      let added = false;
      for (const group of aliveGroups) {
        if (remaining <= 0) break;
        const id = connectionKeyId(group.key);
        const current = capacities.get(id) ?? 0;
        if (current >= config.maxVisibleUsersPerGroup) continue;
        capacities.set(id, current + 1);
        extraOrder.push(id);
        remaining -= 1;
        added = true;
      }
      if (!added) break;
    }
  }

  return { capacities, extraOrder };
}

export function resolveMultiServerDirection(geometry: MultiServerGeometry): ActivityFeedDirection {
  const scale = sanitizeScale(geometry.scale);
  return (geometry.target?.anchorTopLogical ?? geometry.logicalY) >=
    DEFAULT_ACTIVITY_TOP_THRESHOLD_PX * scale
    ? "above"
    : "below";
}

function availableHeight(geometry: MultiServerGeometry, topOffsetLogical: number): number {
  const scale = sanitizeScale(geometry.scale);
  const target = geometry.target;
  const workHeight = (target?.workAreaLogicalHeight ?? geometry.workAreaLogicalHeight) / scale;
  const bottom = target
    ? target.anchorBottomLogical / scale
    : workHeight - geometry.logicalY / scale;
  // Use the same separately rounded top offset as Win32 on fractional DPI.
  const factor = target ? (target.dpi / 96) * scale : 1;
  const offset = target ? Math.round(topOffsetLogical * factor) / factor : topOffsetLogical;
  return Math.max(0, Math.min(MAX_OVERLAY_LOGICAL_HEIGHT_PX, workHeight, bottom + offset));
}

export function computeMultiServerLayout(
  input: MultiServerLayoutInput,
): MultiServerLayoutResult {
  const config = clampMultiServerLayout(input.layout.multiServer);
  const direction = resolveMultiServerDirection(input.geometry);
  const feedEnabled = Boolean(input.layout.activityFeedEnabled);
  const topOffsetLogical = computeVoiceTopOffsetLogical({
    activityFeedEnabled: feedEnabled,
    feedDirection: direction,
  });
  const maxHeightPx = availableHeight(input.geometry, topOffsetLogical);

  const allGroups = input.groups;
  const displayedLimit = Math.min(allGroups.length, config.maxVisibleServers);
  const droppedByLimit = allGroups.slice(displayedLimit);
  let droppedAliveCount = droppedByLimit.filter((group) => !group.reconnecting).length;
  let displayed: MultiLayoutGroupInput[] = allGroups.slice(0, displayedLimit);
  if (displayed.length === 0) {
    return {
      direction,
      groups: [],
      overflowSummaryCount: 0,
      showActivityFeed: feedEnabled,
      showBadges: true,
      extreme: false,
      degradedStep: 0,
      topOffsetLogical,
      totalHeightPx: SURFACE_VERTICAL_MARGINS_PX + topOffsetLogical,
      maxHeightPx,
    };
  }

  const quota = allocateMultiServerQuotas({
    groups: displayed,
    multiServer: config,
    frozenCapacities: input.frozenCapacities,
  });
  const capacities = new Map(quota.capacities);
  const extraOrder = [...quota.extraOrder];

  let summaryCount = Math.max(0, Math.trunc(input.layout.overflowServerCount)) + droppedAliveCount;
  let showBadges = true;
  let showActivityFeed = feedEnabled;
  let degradedStep: 0 | 1 | 2 | 3 | 4 = 0;

  const priorityRank = buildPriorityRanks(
    displayed,
    input.layout.heightPriorityKeys,
  );

  const measure = (): number =>
    computeMultiContentHeight({
      groups: displayed,
      capacities,
      direction,
      feedEnabled,
      showBadges,
      summaryVisible: summaryCount > 0,
      topOffsetLogical,
    });

  const globalCapacity = () =>
    displayed.reduce((sum, group) => sum + (capacities.get(connectionKeyId(group.key)) ?? 1), 0);

  const fits = () =>
    globalCapacity() <= config.maxVisibleUsersTotal && measure() <= maxHeightPx + 1e-6;

  // ① 按分配逆序减额外席位
  while (!fits() && extraOrder.length > 0) {
    const id = extraOrder.pop()!;
    const current = capacities.get(id) ?? 1;
    if (current > 1) capacities.set(id, current - 1);
    degradedStep = Math.max(degradedStep, 1) as 0 | 1 | 2 | 3 | 4;
  }

  // ② 由低到高削减基础席位至每组最少 1（唯一使用 heightPriorityKeys）
  if (!fits()) {
    const lowToHigh = [...displayed].sort(
      (a, b) => priorityRank(connectionKeyId(b.key)) - priorityRank(connectionKeyId(a.key)),
    );
    for (const group of lowToHigh) {
      const id = connectionKeyId(group.key);
      while (!fits() && (capacities.get(id) ?? 1) > 1) {
        capacities.set(id, (capacities.get(id) ?? 1) - 1);
        degradedStep = Math.max(degradedStep, 2) as 0 | 1 | 2 | 3 | 4;
      }
      if (fits()) break;
    }
  }

  // ③ 由低到高减少展示组数，并计算额外服务器摘要（不计断线占位）
  if (!fits()) {
    while (!fits() && displayed.length > 1) {
      let victimIndex = -1;
      let victimRank = Number.NEGATIVE_INFINITY;
      for (let index = 0; index < displayed.length; index += 1) {
        const rank = priorityRank(connectionKeyId(displayed[index].key));
        if (rank > victimRank) {
          victimRank = rank;
          victimIndex = index;
        }
      }
      if (victimIndex < 0) break;
      const [removed] = displayed.splice(victimIndex, 1);
      if (!removed.reconnecting) droppedAliveCount += 1;
      summaryCount =
        Math.max(0, Math.trunc(input.layout.overflowServerCount)) + droppedAliveCount;
      degradedStep = Math.max(degradedStep, 3) as 0 | 1 | 2 | 3 | 4;
    }
  }

  // ④ 极端情况：仅保留最高优先级组的标头与 1 行，省略摘要、角标及动态条
  if (!fits()) {
    const highest = [...displayed].sort(
      (a, b) => priorityRank(connectionKeyId(a.key)) - priorityRank(connectionKeyId(b.key)),
    )[0];
    displayed = [highest];
    capacities.clear();
    capacities.set(connectionKeyId(highest.key), 1);
    summaryCount = 0;
    showBadges = false;
    showActivityFeed = false;
    degradedStep = 4;
    const extremeTopOffset = computeVoiceTopOffsetLogical({
      activityFeedEnabled: false,
      feedDirection: direction,
    });
    const totalHeightPx =
      SURFACE_VERTICAL_MARGINS_PX +
      extremeTopOffset +
      GROUP_HEADER_HEIGHT_PX +
      GROUP_HEADER_MEMBER_GAP_PX +
      GROUP_MEMBER_ROW_HEIGHT_PX;
    return {
      direction,
      groups: [
        {
          key: highest.key,
          keyId: connectionKeyId(highest.key),
          reconnecting: highest.reconnecting,
          capacity: 1,
        },
      ],
      overflowSummaryCount: 0,
      showActivityFeed: false,
      showBadges: false,
      extreme: true,
      degradedStep: 4,
      topOffsetLogical: extremeTopOffset,
      totalHeightPx,
      maxHeightPx: availableHeight(input.geometry, extremeTopOffset),
    };
  }

  const totalHeightPx = measure();
  return {
    direction,
    groups: displayed.map((group) => {
      const keyId = connectionKeyId(group.key);
      return {
        key: group.key,
        keyId,
        reconnecting: group.reconnecting,
        capacity: capacities.get(keyId) ?? 1,
      };
    }),
    overflowSummaryCount: summaryCount,
    showActivityFeed,
    showBadges,
    extreme: false,
    degradedStep,
    topOffsetLogical,
    totalHeightPx,
    maxHeightPx,
  };
}

export function computeGroupRowsHeightPx(capacity: number): number {
  const rows = Math.max(0, Math.trunc(capacity));
  if (rows <= 0) return 0;
  return (
    rows * GROUP_MEMBER_ROW_HEIGHT_PX +
    (rows - 1) * GROUP_MEMBER_ROW_GAP_PX
  );
}

function computeMultiContentHeight(params: {
  groups: readonly MultiLayoutGroupInput[];
  capacities: ReadonlyMap<string, number>;
  direction: ActivityFeedDirection;
  feedEnabled: boolean;
  showBadges: boolean;
  summaryVisible: boolean;
  topOffsetLogical: number;
}): number {
  const count = params.groups.length;
  if (count === 0) {
    return SURFACE_VERTICAL_MARGINS_PX + params.topOffsetLogical;
  }
  let height = SURFACE_VERTICAL_MARGINS_PX + params.topOffsetLogical;
  for (const group of params.groups) {
    const capacity = params.capacities.get(connectionKeyId(group.key)) ?? 1;
    height += GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX;
    height += computeGroupRowsHeightPx(capacity);
    if (params.showBadges) height += GROUP_OVERFLOW_RESERVED_HEIGHT_PX;
  }
  height += GROUP_GAP_PX * (count - 1);
  if (params.showBadges && params.summaryVisible) {
    height += EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX;
  }
  if (params.feedEnabled && params.direction === "below") {
    height += BELOW_ACTIVITY_RESERVED_HEIGHT_PX;
  }
  return height;
}

function buildPriorityRanks(
  groups: readonly MultiLayoutGroupInput[],
  heightPriorityKeys: readonly ConnectionKey[],
): (keyId: string) => number {
  const ranks = new Map<string, number>();
  heightPriorityKeys.forEach((key, index) => {
    const id = connectionKeyId(key);
    if (!ranks.has(id)) ranks.set(id, index);
  });
  const displayIndex = new Map<string, number>();
  groups.forEach((group, index) => {
    displayIndex.set(connectionKeyId(group.key), index);
  });
  const fallbackBase = heightPriorityKeys.length;
  return (keyId: string) => {
    const rank = ranks.get(keyId);
    if (rank !== undefined) return rank;
    return fallbackBase + (displayIndex.get(keyId) ?? 0);
  };
}

function sanitizeScale(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 1;
}
