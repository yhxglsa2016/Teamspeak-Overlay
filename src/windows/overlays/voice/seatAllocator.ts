import type { ChannelMember, TalkStatus } from "../../../types/voice";

/** 发言结束后的视觉高亮保留时间（250ms） */
export const TALK_END_VISUAL_HOLD_MS = 250;
/** 刚结束发言的短期席位保护时间（1500ms） */
export const SEAT_SHORT_HOLD_MS = 1500;
/** 最近发言优先窗口（15s） */
export const RECENT_TALK_WINDOW_MS = 15_000;

const DEFAULT_MAX_VISIBLE_USERS = 8;

export interface SeatAllocatorPreviousState {
  /** 上一帧各行位对应的成员 ID（按行位索引排列） */
  previousSlotIds: readonly string[];
  /** 上一帧每位成员的视觉发言态（含 250ms 结束缓冲） */
  previousVisualTalkStatuses?: Readonly<Record<string, TalkStatus>>;
}

export interface SeatAllocatorInput {
  members: readonly ChannelMember[];
  maxVisibleUsers: number;
  /** 多服有效容量允许低至 1；省略时沿用单服 3～20 钳位。 */
  minimumCapacity?: number;
  /** 外部传入的当前时间戳，模块内部不读取系统时钟 */
  nowMs: number;
  previousState?: SeatAllocatorPreviousState;
}

export interface AllocatedSeat {
  member: ChannelMember;
  /** 0 起始的稳定视觉行位 */
  slotIndex: number;
  /** 叠加 250ms 结束高亮缓冲后的视觉发言态 */
  visualTalkStatus: TalkStatus;
}

export interface SeatAllocationResult {
  slots: readonly AllocatedSeat[];
  hiddenCount: number;
  hiddenTalkingCount: number;
  /** 下一次时间边界到期时刻；无到期项时为 null */
  nextRecomputeAtMs: number | null;
  /** 可作为下一帧 previousState 传入的稳定状态 */
  nextState: SeatAllocatorPreviousState;
}

/** 将可见容量钳位到指定下界（多服最低 1）与 20 之间 */
export function clampVisibleCapacity(value: number, minimum: number): number {
  const min = Number.isFinite(minimum)
    ? Math.min(20, Math.max(1, Math.trunc(minimum)))
    : 3;
  if (!Number.isFinite(value)) return Math.min(20, Math.max(min, DEFAULT_MAX_VISIBLE_USERS));
  return Math.min(20, Math.max(min, Math.trunc(value)));
}

/** 将 maxVisibleUsers 安全钳位为 3 ~ 20 的整数（单服基线不变） */
export function clampMaxVisibleUsers(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_MAX_VISIBLE_USERS;
  return clampVisibleCapacity(value, 3);
}

export function allocateSeats(input: SeatAllocatorInput): SeatAllocationResult {
  const { members, nowMs, previousState } = input;
  const maxVisible =
    input.minimumCapacity === undefined
      ? clampMaxVisibleUsers(input.maxVisibleUsers)
      : clampVisibleCapacity(input.maxVisibleUsers, input.minimumCapacity);
  const wasVisibleIds = new Set(previousState?.previousSlotIds ?? []);
  const previousVisual = previousState?.previousVisualTalkStatuses;

  const visualByMember = new Map<ChannelMember, TalkStatus>();
  for (const member of members) {
    visualByMember.set(
      member,
      resolveVisualTalkStatus(member, nowMs, previousVisual),
    );
  }

  let orderedMembers: ChannelMember[];
  let slots: AllocatedSeat[];

  if (members.length <= maxVisible) {
    orderedMembers = [...members].sort(compareFullList);
    slots = orderedMembers.map((member, slotIndex) => ({
      member,
      slotIndex,
      visualTalkStatus: visualByMember.get(member) ?? "silent",
    }));
  } else {
    const ranked = [...members].sort((a, b) =>
      compareBySeatPriority(a, b, nowMs, wasVisibleIds),
    );
    orderedMembers = ranked.slice(0, maxVisible);

    const slotMembers = assignStableSlots(
      orderedMembers,
      maxVisible,
      previousState?.previousSlotIds ?? [],
    );

    slots = slotMembers.map((member, slotIndex) => ({
      member,
      slotIndex,
      visualTalkStatus: visualByMember.get(member) ?? "silent",
    }));
  }

  const selectedIds = new Set(orderedMembers.map((member) => member.id));
  let hiddenTalkingCount = 0;
  for (const member of members) {
    if (!selectedIds.has(member.id) && member.talkStatus !== "silent") {
      hiddenTalkingCount += 1;
    }
  }

  const visualStatuses: Record<string, TalkStatus> = {};
  for (const member of members) {
    visualStatuses[member.id] = visualByMember.get(member) ?? "silent";
  }

  return {
    slots,
    hiddenCount: Math.max(0, members.length - slots.length),
    hiddenTalkingCount,
    nextRecomputeAtMs: computeNextRecomputeAt(members, nowMs),
    nextState: {
      previousSlotIds: slots.map((seat) => seat.member.id),
      previousVisualTalkStatuses: visualStatuses,
    },
  };
}

function resolveVisualTalkStatus(
  member: ChannelMember,
  nowMs: number,
  previousVisual: Readonly<Record<string, TalkStatus>> | undefined,
): TalkStatus {
  if (member.talkStatus !== "silent") return member.talkStatus;

  const endedAtMs = member.lastTalkEndedAtMs;
  if (
    endedAtMs === null ||
    nowMs < endedAtMs ||
    nowMs - endedAtMs >= TALK_END_VISUAL_HOLD_MS
  ) {
    return "silent";
  }

  return previousVisual?.[member.id] === "whispering" ? "whispering" : "talking";
}

function assignStableSlots(
  selected: readonly ChannelMember[],
  capacity: number,
  previousSlotIds: readonly string[],
): ChannelMember[] {
  const selectedById = new Map(selected.map((member) => [member.id, member]));
  const slots: Array<ChannelMember | null> = new Array<ChannelMember | null>(
    capacity,
  ).fill(null);
  const placedIds = new Set<string>();

  const limit = Math.min(previousSlotIds.length, capacity);
  for (let index = 0; index < limit; index += 1) {
    const id = previousSlotIds[index];
    const member = selectedById.get(id);
    if (!member || placedIds.has(id)) continue;
    slots[index] = member;
    placedIds.add(id);
  }

  for (const member of selected) {
    if (placedIds.has(member.id)) continue;
    const freeIndex = slots.indexOf(null);
    if (freeIndex === -1) break;
    slots[freeIndex] = member;
    placedIds.add(member.id);
  }

  return slots.filter((member): member is ChannelMember => member !== null);
}

type SeatPriorityLevel = 1 | 2 | 3 | 4 | 5 | 6;

function getSeatPriorityLevel(member: ChannelMember, nowMs: number): SeatPriorityLevel {
  if (member.talkStatus !== "silent") return 1;

  const endedAtMs = member.lastTalkEndedAtMs;
  if (endedAtMs !== null && nowMs >= endedAtMs) {
    const elapsed = nowMs - endedAtMs;
    if (elapsed < SEAT_SHORT_HOLD_MS) return 2;
  }

  if (member.prioritySpeaker) return 3;

  if (endedAtMs !== null && nowMs >= endedAtMs) {
    const elapsed = nowMs - endedAtMs;
    if (elapsed < RECENT_TALK_WINDOW_MS) return 4;
  }

  if (member.isSelf) return 5;
  return 6;
}

function compareBySeatPriority(
  a: ChannelMember,
  b: ChannelMember,
  nowMs: number,
  wasVisibleIds: ReadonlySet<string>,
): number {
  const levelA = getSeatPriorityLevel(a, nowMs);
  const levelB = getSeatPriorityLevel(b, nowMs);
  if (levelA !== levelB) return levelA - levelB;

  const wasVisibleA = wasVisibleIds.has(a.id);
  const wasVisibleB = wasVisibleIds.has(b.id);

  switch (levelA) {
    case 1:
      return (
        compareBoolDesc(a.prioritySpeaker, b.prioritySpeaker) ||
        compareBoolDesc(wasVisibleA, wasVisibleB) ||
        compareNullableNumberAsc(a.talkStartedAtMs, b.talkStartedAtMs) ||
        compareText(a.id, b.id)
      );
    case 2:
      return (
        compareBoolDesc(a.prioritySpeaker, b.prioritySpeaker) ||
        compareBoolDesc(wasVisibleA, wasVisibleB) ||
        compareNullableNumberDesc(a.lastTalkEndedAtMs, b.lastTalkEndedAtMs) ||
        compareText(a.id, b.id)
      );
    case 3:
      return (
        compareBoolDesc(wasVisibleA, wasVisibleB) ||
        compareText(a.nickname, b.nickname) ||
        compareText(a.id, b.id)
      );
    case 4:
      return (
        compareBoolDesc(wasVisibleA, wasVisibleB) ||
        compareNullableNumberDesc(a.lastTalkEndedAtMs, b.lastTalkEndedAtMs) ||
        compareText(a.id, b.id)
      );
    case 5:
      return compareBoolDesc(wasVisibleA, wasVisibleB) || compareText(a.id, b.id);
    case 6:
      return compareText(a.nickname, b.nickname) || compareText(a.id, b.id);
  }
}

function compareFullList(a: ChannelMember, b: ChannelMember): number {
  return (
    compareBoolDesc(a.isSelf, b.isSelf) ||
    compareBoolDesc(a.prioritySpeaker, b.prioritySpeaker) ||
    compareText(a.nickname, b.nickname) ||
    compareText(a.id, b.id)
  );
}

function computeNextRecomputeAt(
  members: readonly ChannelMember[],
  nowMs: number,
): number | null {
  let next: number | null = null;

  const consider = (candidate: number) => {
    if (candidate <= nowMs) return;
    if (next === null || candidate < next) next = candidate;
  };

  for (const member of members) {
    if (member.talkStatus !== "silent") continue;
    const endedAtMs = member.lastTalkEndedAtMs;
    if (endedAtMs === null || nowMs < endedAtMs) continue;

    const elapsed = nowMs - endedAtMs;
    if (elapsed < TALK_END_VISUAL_HOLD_MS) {
      consider(endedAtMs + TALK_END_VISUAL_HOLD_MS);
    }
    if (elapsed < SEAT_SHORT_HOLD_MS) {
      consider(endedAtMs + SEAT_SHORT_HOLD_MS);
    }
    if (elapsed < RECENT_TALK_WINDOW_MS) {
      consider(endedAtMs + RECENT_TALK_WINDOW_MS);
    }
  }

  return next;
}

function compareBoolDesc(a: boolean, b: boolean): number {
  if (a === b) return 0;
  return a ? -1 : 1;
}

function compareText(a: string, b: string): number {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

function compareNullableNumberAsc(a: number | null, b: number | null): number {
  const valueA = a ?? Number.POSITIVE_INFINITY;
  const valueB = b ?? Number.POSITIVE_INFINITY;
  if (valueA === valueB) return 0;
  return valueA < valueB ? -1 : 1;
}

function compareNullableNumberDesc(a: number | null, b: number | null): number {
  const valueA = a ?? Number.NEGATIVE_INFINITY;
  const valueB = b ?? Number.NEGATIVE_INFINITY;
  if (valueA === valueB) return 0;
  return valueA > valueB ? -1 : 1;
}
