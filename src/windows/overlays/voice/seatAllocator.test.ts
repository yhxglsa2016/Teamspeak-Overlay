import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelMember, TalkStatus } from "../../../types/voice";
import {
  RECENT_TALK_WINDOW_MS,
  SEAT_SHORT_HOLD_MS,
  TALK_END_VISUAL_HOLD_MS,
  allocateSeats,
  clampMaxVisibleUsers,
  type SeatAllocatorPreviousState,
  type SeatAllocationResult,
} from "./seatAllocator";

function makeMember(
  id: string,
  overrides: Partial<ChannelMember> = {},
): ChannelMember {
  return {
    id,
    nickname: id,
    isSelf: false,
    talkStatus: "silent",
    inputMuted: false,
    outputMuted: false,
    inputHardwareDisabled: false,
    away: false,
    isRecording: false,
    prioritySpeaker: false,
    talkStartedAtMs: null,
    lastTalkEndedAtMs: null,
    avatarHash: null,
    avatarUrl: null,
    ...overrides,
  };
}

function slotNumber(value: number): string {
  return String(value).padStart(2, "0");
}

function makeTeamMember(
  index: number,
  overrides: Partial<ChannelMember> = {},
): ChannelMember {
  const id = `member-${slotNumber(index)}`;
  return makeMember(id, { nickname: `User ${slotNumber(index)}`, ...overrides });
}

function makeTeam(count: number): ChannelMember[] {
  return Array.from({ length: count }, (_, i) => makeTeamMember(i + 1));
}

function slotIds(result: SeatAllocationResult): string[] {
  return result.slots.map((seat) => seat.member.id);
}

function slotIndexMap(result: SeatAllocationResult): Map<string, number> {
  return new Map(result.slots.map((seat) => [seat.member.id, seat.slotIndex]));
}

function visualStatusOf(
  result: SeatAllocationResult,
  memberId: string,
): TalkStatus | null {
  const seat = result.slots.find((entry) => entry.member.id === memberId);
  return seat ? seat.visualTalkStatus : null;
}

function replaceMember(
  members: readonly ChannelMember[],
  memberId: string,
  patch: Partial<ChannelMember>,
): ChannelMember[] {
  return members.map((member) =>
    member.id === memberId ? { ...member, ...patch } : member,
  );
}

function run(
  members: readonly ChannelMember[],
  maxVisibleUsers: number,
  nowMs: number,
  previousState?: SeatAllocatorPreviousState,
): SeatAllocationResult {
  return allocateSeats({ members, maxVisibleUsers, nowMs, previousState });
}

afterEach(() => {
  vi.restoreAllMocks();
});

it("120 人轮流发言时保留其他行位，并在单帧预算内完成席位分配", () => {
  const roster = makeTeam(120);
  let previous = run(roster, 8, 0);
  const timings: number[] = [];
  for (let round = 0; round < 400; round++) {
    const nowMs = round * 2000 + 2000;
    const talker = roster[(round + 8) % roster.length];
    const members = replaceMember(roster, talker.id, { talkStatus: "talking", talkStartedAtMs: nowMs });
    const start = performance.now();
    const result = run(members, 8, nowMs, previous.nextState);
    timings.push(performance.now() - start);
    expect(result.slots).toHaveLength(8);
    expect(result.hiddenCount).toBe(112);
    expect(result.hiddenTalkingCount).toBe(0);
    expect(visualStatusOf(result, talker.id)).toBe("talking");
    for (const seat of result.slots) {
      const original = previous.slots.find(({ member }) => member.id === seat.member.id);
      if (original) expect(seat.slotIndex).toBe(original.slotIndex);
    }
    previous = result;
  }
  const p95 = timings.sort((a, b) => a - b)[Math.ceil(timings.length * 0.95) - 1];
  console.info(`120 人席位分配 P95 ${p95.toFixed(3)} ms（${timings.length} 次）`);
  expect(p95).toBeLessThan(16);
});

describe("seatAllocator 常量与边界", () => {
  it("导出约定的时间常量", () => {
    expect(TALK_END_VISUAL_HOLD_MS).toBe(250);
    expect(SEAT_SHORT_HOLD_MS).toBe(1500);
    expect(RECENT_TALK_WINDOW_MS).toBe(15_000);
  });

  it("将 maxVisibleUsers 钳位至 3 ~ 20 的整数", () => {
    expect(clampMaxVisibleUsers(-10)).toBe(3);
    expect(clampMaxVisibleUsers(0)).toBe(3);
    expect(clampMaxVisibleUsers(2.9)).toBe(3);
    expect(clampMaxVisibleUsers(3)).toBe(3);
    expect(clampMaxVisibleUsers(8)).toBe(8);
    expect(clampMaxVisibleUsers(20)).toBe(20);
    expect(clampMaxVisibleUsers(20.9)).toBe(20);
    expect(clampMaxVisibleUsers(21)).toBe(20);
    expect(clampMaxVisibleUsers(999)).toBe(20);
    expect(clampMaxVisibleUsers(Number.NaN)).toBe(8);
    expect(clampMaxVisibleUsers(Number.POSITIVE_INFINITY)).toBe(8);
  });

  it("空频道返回空槽位与空状态", () => {
    const result = run([], 8, 1000);
    expect(result.slots).toEqual([]);
    expect(result.hiddenCount).toBe(0);
    expect(result.hiddenTalkingCount).toBe(0);
    expect(result.nextRecomputeAtMs).toBeNull();
    expect(result.nextState.previousSlotIds).toEqual([]);
    expect(result.nextState.previousVisualTalkStatuses).toEqual({});
  });

  it("单人频道正常展示且不产生折叠", () => {
    const member = makeMember("self", {
      nickname: "Alex",
      isSelf: true,
      talkStatus: "talking",
      talkStartedAtMs: 500,
    });
    const result = run([member], 3, 1000);
    expect(result.slots).toHaveLength(1);
    expect(result.slots[0].member.id).toBe("self");
    expect(result.slots[0].slotIndex).toBe(0);
    expect(result.slots[0].visualTalkStatus).toBe("talking");
    expect(result.hiddenCount).toBe(0);
    expect(result.hiddenTalkingCount).toBe(0);
    expect(result.nextRecomputeAtMs).toBeNull();
  });

  it("N = 3 与 N = 20 边界严格限制可见行数", () => {
    const members = makeTeam(25);
    const result3 = run(members, 3, 1000);
    expect(result3.slots).toHaveLength(3);
    expect(slotIds(result3)).toEqual(["member-01", "member-02", "member-03"]);
    expect(result3.hiddenCount).toBe(22);

    const result20 = run(members, 20, 1000);
    expect(result20.slots).toHaveLength(20);
    expect(result20.hiddenCount).toBe(5);
    expect(slotIds(result20)[19]).toBe("member-20");
  });

  it("非法 N 在分配入口同样执行钳位", () => {
    const members = makeTeam(25);
    expect(run(members, 0, 1000).slots).toHaveLength(3);
    expect(run(members, -5, 1000).slots).toHaveLength(3);
    expect(run(members, 2.9, 1000).slots).toHaveLength(3);
    expect(run(members, 99, 1000).slots).toHaveLength(20);
    expect(run(members, Number.NaN, 1000).slots).toHaveLength(8);
  });

  it("纯函数不修改入参且不读取系统时钟", () => {
    const members = makeTeam(10);
    const originalIds = members.map((member) => member.id);
    const snapshot = JSON.parse(JSON.stringify(members)) as ChannelMember[];
    members.forEach((member) => Object.freeze(member));
    Object.freeze(members);

    const dateSpy = vi.spyOn(Date, "now").mockImplementation(() => {
      throw new Error("seatAllocator 不得读取 Date.now()");
    });
    const perfSpy = vi.spyOn(performance, "now").mockImplementation(() => {
      throw new Error("seatAllocator 不得读取 performance.now()");
    });

    const result = run(members, 8, 5000);
    expect(result.slots).toHaveLength(8);
    expect(members.map((member) => member.id)).toEqual(originalIds);
    expect(members).toEqual(snapshot);
    expect(dateSpy).not.toHaveBeenCalled();
    expect(perfSpy).not.toHaveBeenCalled();
  });

  it("成员数 <= N 时按 isSelf、prioritySpeaker、nickname、id 稳定排序", () => {
    const members = [
      makeMember("m5", { nickname: "Zulu" }),
      makeMember("m4", { nickname: "Alpha" }),
      makeMember("m3", { nickname: "Bravo", prioritySpeaker: true }),
      makeMember("m2", { nickname: "Zulu", isSelf: true }),
      makeMember("m1", { nickname: "Bravo" }),
      makeMember("m0", { nickname: "Charlie", prioritySpeaker: true }),
    ];
    const result = run(members, 8, 1000);
    expect(slotIds(result)).toEqual(["m2", "m3", "m0", "m4", "m1", "m5"]);
    expect(result.hiddenCount).toBe(0);
    expect(result.hiddenTalkingCount).toBe(0);
  });
});

describe("S01 12 人频道快速轮流插话", () => {
  it("屏幕外成员依次发言仅替换最低优先级沉默行，停止后不立刻换回", () => {
    const maxVisibleUsers = 8;
    let members = makeTeam(12);

    const r0 = run(members, maxVisibleUsers, 1000);
    expect(slotIds(r0)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-06",
      "member-07",
      "member-08",
    ]);
    expect(r0.hiddenCount).toBe(4);

    // 屏幕外 m09 开口：只应替换最低优先级沉默行 m08（行位 7）
    members = replaceMember(members, "member-09", {
      talkStatus: "talking",
      talkStartedAtMs: 1000,
    });
    const r1 = run(members, maxVisibleUsers, 1000, r0.nextState);
    expect(slotIds(r1)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-06",
      "member-07",
      "member-09",
    ]);
    const map1 = slotIndexMap(r1);
    for (let i = 1; i <= 7; i += 1) {
      expect(map1.get(`member-0${i}`)).toBe(i - 1);
    }
    expect(map1.get("member-09")).toBe(7);
    expect(r1.hiddenCount).toBe(4);
    expect(r1.hiddenTalkingCount).toBe(0);

    // m09 停止说话：立即重算时仍保留席位，不把 m08 立刻换回
    members = replaceMember(members, "member-09", {
      talkStatus: "silent",
      talkStartedAtMs: null,
      lastTalkEndedAtMs: 2000,
    });
    const r2 = run(members, maxVisibleUsers, 2000, r1.nextState);
    expect(slotIds(r2)).toEqual(slotIds(r1));
    expect(visualStatusOf(r2, "member-09")).toBe("talking");
    expect(r2.hiddenTalkingCount).toBe(0);
    expect(r2.nextRecomputeAtMs).toBe(2250);

    // 250ms 视觉缓冲结束，但 1500ms 短期保护仍保留 m09 的席位
    const r3 = run(members, maxVisibleUsers, 2250, r2.nextState);
    expect(slotIds(r3)).toEqual(slotIds(r1));
    expect(visualStatusOf(r3, "member-09")).toBe("silent");
    expect(r3.nextRecomputeAtMs).toBe(3500);

    // m10 在 m09 短期保护期内开口：m09 仍保留，m10 替换最低优先级沉默行 m07
    members = replaceMember(members, "member-10", {
      talkStatus: "talking",
      talkStartedAtMs: 2300,
    });
    const r4 = run(members, maxVisibleUsers, 2300, r3.nextState);
    expect(slotIds(r4)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-06",
      "member-10",
      "member-09",
    ]);
    const map4 = slotIndexMap(r4);
    expect(map4.get("member-10")).toBe(6);
    for (let i = 1; i <= 6; i += 1) {
      expect(map4.get(`member-0${i}`)).toBe(i - 1);
    }
    expect(map4.get("member-09")).toBe(7);

    // m10 停止后保持原位
    members = replaceMember(members, "member-10", {
      talkStatus: "silent",
      talkStartedAtMs: null,
      lastTalkEndedAtMs: 3000,
    });
    const r5 = run(members, maxVisibleUsers, 3000, r4.nextState);
    expect(slotIds(r5)).toEqual(slotIds(r4));

    // 两者均进入 15 秒最近发言窗口（非短期保护）后 m11 开口，仍只替换一行
    members = replaceMember(members, "member-11", {
      talkStatus: "talking",
      talkStartedAtMs: 5100,
    });
    const r6 = run(members, maxVisibleUsers, 5100, r5.nextState);
    expect(slotIds(r6)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-11",
      "member-10",
      "member-09",
    ]);
    const map6 = slotIndexMap(r6);
    expect(map6.get("member-11")).toBe(5);
    for (let i = 1; i <= 5; i += 1) {
      expect(map6.get(`member-0${i}`)).toBe(i - 1);
    }
    expect(map6.get("member-10")).toBe(6);
    expect(map6.get("member-09")).toBe(7);
    expect(r6.slots).toHaveLength(8);
    expect(r6.hiddenCount).toBe(4);
    expect(r6.hiddenTalkingCount).toBe(0);
  });
});

describe("S02 12 人频道 10 人同时发言与满席 prioritySpeaker 插话", () => {
  it("严格 8 行，10 人同时发言时隐藏 4 人且 2 人仍在说话", () => {
    const members = makeTeam(12);
    const talkingMembers = members.map((member, index) =>
      index < 10
        ? {
            ...member,
            talkStatus: "talking" as const,
            talkStartedAtMs: 1000 + index * 100,
          }
        : member,
    );

    const result = run(talkingMembers, 8, 2000);
    expect(result.slots).toHaveLength(8);
    expect(slotIds(result)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-06",
      "member-07",
      "member-08",
    ]);
    expect(result.hiddenCount).toBe(4);
    expect(result.hiddenTalkingCount).toBe(2);
    expect(
      result.slots.every((seat) => seat.visualTalkStatus === "talking"),
    ).toBe(true);
  });

  it("满席全员发言时屏幕外 prioritySpeaker 开口替换落选行，其余 7 行不动", () => {
    let members = makeTeam(12).map((member, index) =>
      index < 10
        ? {
            ...member,
            talkStatus: "talking" as const,
            talkStartedAtMs: 1000 + index * 100,
          }
        : member,
    );
    const before = run(members, 8, 2000);
    expect(before.hiddenTalkingCount).toBe(2);

    members = replaceMember(members, "member-11", {
      prioritySpeaker: true,
      talkStatus: "talking",
      talkStartedAtMs: 2000,
    });
    const after = run(members, 8, 2000, before.nextState);
    expect(slotIds(after)).toEqual([
      "member-01",
      "member-02",
      "member-03",
      "member-04",
      "member-05",
      "member-06",
      "member-07",
      "member-11",
    ]);
    const beforeMap = slotIndexMap(before);
    const afterMap = slotIndexMap(after);
    for (let i = 1; i <= 7; i += 1) {
      const id = `member-0${i}`;
      expect(afterMap.get(id)).toBe(beforeMap.get(id));
    }
    expect(afterMap.get("member-11")).toBe(7);
    expect(afterMap.has("member-08")).toBe(false);
    expect(after.slots).toHaveLength(8);
    expect(after.hiddenCount).toBe(4);
    // 隐藏的 m08/m09/m10 仍在说话，另有沉默的 m12
    expect(after.hiddenTalkingCount).toBe(3);
  });

  it("同为普通发言者按 wasVisible → talkStartedAtMs asc → id asc 决胜", () => {
    const maxVisibleUsers = 3;

    // 无可见历史时：先按 talkStartedAtMs 升序，相同时间戳按 id 升序
    const initialTalkers = [
      makeMember("a", { talkStatus: "talking", talkStartedAtMs: 2000 }),
      makeMember("b", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("c", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("d", { talkStatus: "talking", talkStartedAtMs: 500 }),
    ];
    const r1 = run(initialTalkers, maxVisibleUsers, 3000);
    expect(slotIds(r1)).toEqual(["d", "b", "c"]);
    expect(r1.hiddenTalkingCount).toBe(1);

    // 已可见发言者即使开口更晚，也优先于屏幕外更早开口的普通发言者
    const visibleTalkers = [
      makeMember("a", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("b", { talkStatus: "talking", talkStartedAtMs: 2000 }),
      makeMember("c", { talkStatus: "talking", talkStartedAtMs: 3000 }),
    ];
    const base = run(visibleTalkers, maxVisibleUsers, 3000);
    const withOutsider = [
      ...visibleTalkers,
      makeMember("d", { talkStatus: "talking", talkStartedAtMs: 500 }),
    ];
    const r2 = run(withOutsider, maxVisibleUsers, 3000, base.nextState);
    expect(slotIds(r2).sort()).toEqual(["a", "b", "c"]);
    expect(slotIds(r2)).toEqual(slotIds(base));
    expect(r2.hiddenTalkingCount).toBe(1);

    // 相同 talkStartedAtMs 按 id 升序决胜
    const tiedTalkers = [
      makeMember("id-c", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("id-a", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("id-d", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("id-b", { talkStatus: "talking", talkStartedAtMs: 1000 }),
    ];
    const r3 = run(tiedTalkers, maxVisibleUsers, 1500);
    expect(slotIds(r3)).toEqual(["id-a", "id-b", "id-c"]);
    expect(r3.hiddenTalkingCount).toBe(1);
  });

  it("耳语与普通发言同属第一优先级并计入隐藏发言人数", () => {
    const members = [
      makeMember("t1", {
        talkStatus: "talking",
        talkStartedAtMs: 1000,
      }),
      makeMember("w1", {
        talkStatus: "whispering",
        talkStartedAtMs: 1100,
      }),
      makeMember("t2", {
        talkStatus: "talking",
        talkStartedAtMs: 1200,
      }),
      makeMember("w2", {
        talkStatus: "whispering",
        talkStartedAtMs: 1300,
      }),
    ];
    const result = run(members, 3, 2000);
    expect(slotIds(result)).toEqual(["t1", "w1", "t2"]);
    expect(visualStatusOf(result, "w1")).toBe("whispering");
    expect(result.hiddenCount).toBe(1);
    expect(result.hiddenTalkingCount).toBe(1);
  });
});

describe("S03 人数反复跨越 N 与 N+1 阈值", () => {
  it("N=4 时在 4 人与 5 人之间反复进出保持原有行位", () => {
    const n = 4;
    const coreMembers = [
      makeMember("A", { nickname: "Alpha", isSelf: true }),
      makeMember("B", { nickname: "Bravo", prioritySpeaker: true }),
      makeMember("C", { nickname: "Charlie" }),
      makeMember("D", { nickname: "Delta" }),
    ];
    const extraMember = makeMember("E", { nickname: "Zulu" });

    let previous = run(coreMembers, n, 1000);
    expect(slotIds(previous)).toEqual(["A", "B", "C", "D"]);
    expect(previous.hiddenCount).toBe(0);

    for (let round = 0; round < 5; round += 1) {
      const grown = run([...coreMembers, extraMember], n, 2000 + round * 1000, previous.nextState);
      expect(slotIds(grown)).toEqual(["A", "B", "C", "D"]);
      expect(grown.slots).toHaveLength(4);
      expect(grown.hiddenCount).toBe(1);
      expect(grown.hiddenTalkingCount).toBe(0);

      const shrunk = run(coreMembers, n, 2500 + round * 1000, grown.nextState);
      expect(slotIds(shrunk)).toEqual(["A", "B", "C", "D"]);
      expect(shrunk.slots).toHaveLength(4);
      expect(shrunk.hiddenCount).toBe(0);
      previous = shrunk;
    }
  });

  it("新增第 N+1 人开口时仅顶替最低优先级行，离开后恢复原位", () => {
    const n = 4;
    const coreMembers = [
      makeMember("A", { nickname: "Alpha", isSelf: true }),
      makeMember("B", { nickname: "Bravo", prioritySpeaker: true }),
      makeMember("C", { nickname: "Charlie" }),
      makeMember("D", { nickname: "Delta" }),
    ];
    const base = run(coreMembers, n, 1000);

    const talkingExtra = makeMember("E", {
      nickname: "Echo",
      talkStatus: "talking",
      talkStartedAtMs: 2000,
    });
    const grown = run([...coreMembers, talkingExtra], n, 2000, base.nextState);
    expect(slotIds(grown)).toEqual(["A", "B", "C", "E"]);
    const grownMap = slotIndexMap(grown);
    expect(grownMap.get("A")).toBe(0);
    expect(grownMap.get("B")).toBe(1);
    expect(grownMap.get("C")).toBe(2);
    expect(grownMap.get("E")).toBe(3);
    expect(grownMap.has("D")).toBe(false);
    expect(grown.hiddenCount).toBe(1);

    const shrunk = run(coreMembers, n, 3000, grown.nextState);
    expect(slotIds(shrunk)).toEqual(["A", "B", "C", "D"]);
  });
});

describe("时间边界与到期重算", () => {
  it.each(["talking", "whispering"] as const)(
    "%s 结束后 250ms 视觉高亮缓冲精确生效",
    (mode) => {
      let member = makeMember("m1", {
        talkStatus: mode,
        talkStartedAtMs: 1000,
      });
      const r0 = run([member], 3, 1000);
      expect(visualStatusOf(r0, "m1")).toBe(mode);

      // 结束于 2000ms：249ms 内仍保持原发言类型的视觉高亮
      member = {
        ...member,
        talkStatus: "silent",
        talkStartedAtMs: null,
        lastTalkEndedAtMs: 2000,
      };
      const r1 = run([member], 3, 2000, r0.nextState);
      expect(visualStatusOf(r1, "m1")).toBe(mode);

      const r2 = run([member], 3, 2249, r1.nextState);
      expect(visualStatusOf(r2, "m1")).toBe(mode);
      expect(r2.nextRecomputeAtMs).toBe(2250);

      const r3 = run([member], 3, 2250, r2.nextState);
      expect(visualStatusOf(r3, "m1")).toBe("silent");
      expect(r3.nextRecomputeAtMs).toBe(3500);
    },
  );

  it("250ms 缓冲在无上一帧视觉记录时默认按 talking 高亮并到期熄灭", () => {
    const member = makeMember("m1", {
      talkStatus: "silent",
      lastTalkEndedAtMs: 2000,
    });
    const r1 = run([member], 3, 2249);
    expect(visualStatusOf(r1, "m1")).toBe("talking");
    const r2 = run([member], 3, 2250, r1.nextState);
    expect(visualStatusOf(r2, "m1")).toBe("silent");
  });

  it("既有状态中成员发生短于一帧的突发发言时同样保留 250ms 视觉缓冲", () => {
    const initial = [makeMember("m1"), makeMember("m2")];
    const r0 = run(initial, 3, 1000);
    expect(visualStatusOf(r0, "m2")).toBe("silent");

    const afterBurst = replaceMember(initial, "m2", {
      talkStatus: "silent",
      lastTalkEndedAtMs: 1090,
    });
    const r1 = run(afterBurst, 3, 1100, r0.nextState);
    expect(visualStatusOf(r1, "m2")).toBe("talking");
    expect(r1.nextRecomputeAtMs).toBe(1340);

    const r2 = run(afterBurst, 3, 1340, r1.nextState);
    expect(visualStatusOf(r2, "m2")).toBe("silent");
  });

  it("1500ms 短期保护在 1499ms 有效、可被新发言者抢占、1500ms 失效", () => {
    const maxVisibleUsers = 3;
    const baseMembers = [
      makeMember("t1", { talkStatus: "talking", talkStartedAtMs: 1000 }),
      makeMember("t2", { talkStatus: "talking", talkStartedAtMs: 1100 }),
      makeMember("p1", { prioritySpeaker: true }),
      makeMember("x", { lastTalkEndedAtMs: 1000 }),
    ];

    // 1499ms：短期保护中的 x 优先于沉默的 prioritySpeaker
    const before = run(baseMembers, maxVisibleUsers, 2499);
    expect(slotIds(before)).toContain("x");
    expect(slotIds(before)).not.toContain("p1");

    // 1500ms：短期保护失效，x 落入 15 秒最近发言窗口，被 prioritySpeaker 挤出
    const after = run(baseMembers, maxVisibleUsers, 2500);
    expect(slotIds(after)).not.toContain("x");
    expect(slotIds(after)).toContain("p1");

    // 保护期内新的真实发言者仍可抢占 x
    const withNewTalker = [
      ...baseMembers,
      makeMember("t3", { talkStatus: "talking", talkStartedAtMs: 2000 }),
    ];
    const preempted = run(withNewTalker, maxVisibleUsers, 2000);
    expect(slotIds(preempted)).toEqual(["t1", "t2", "t3"]);
    expect(slotIds(preempted)).not.toContain("x");
  });

  it("15_000ms 最近发言窗口在 14_999ms 有效、15_000ms 失效", () => {
    const maxVisibleUsers = 3;
    const members = [
      makeMember("x", { nickname: "Zed", lastTalkEndedAtMs: 1000 }),
      makeMember("self", { nickname: "Self", isSelf: true }),
      makeMember("v1", { nickname: "Alpha" }),
      makeMember("v2", { nickname: "Beta" }),
    ];

    const active = run(members, maxVisibleUsers, 1000 + 14_999);
    expect(slotIds(active)).toContain("x");

    const expired = run(members, maxVisibleUsers, 1000 + 15_000);
    expect(slotIds(expired)).not.toContain("x");
    expect(slotIds(expired)).toEqual(["self", "v1", "v2"]);
  });

  it("连续状态重算在 15_000ms 到期后由第 6 级按昵称补位并保持其他行位", () => {
    const maxVisibleUsers = 3;
    const members = [
      makeMember("self", { nickname: "Self", isSelf: true }),
      makeMember("v1", { nickname: "Alpha" }),
      makeMember("v2", { nickname: "Beta" }),
      makeMember("x", { nickname: "Zed", lastTalkEndedAtMs: 1000 }),
    ];

    const active = run(members, maxVisibleUsers, 1000 + 14_999);
    expect(slotIds(active)).toEqual(["x", "self", "v1"]);
    expect(active.hiddenCount).toBe(1);

    const expired = run(members, maxVisibleUsers, 1000 + 15_000, active.nextState);
    expect(slotIds(expired)).toEqual(["v2", "self", "v1"]);
    expect(slotIds(expired)).not.toContain("x");
    const map = slotIndexMap(expired);
    // Beta 直接替换落选的 Zed 所在行，Self 与 Alpha 行位保持不变。
    expect(map.get("v2")).toBe(0);
    expect(map.get("self")).toBe(1);
    expect(map.get("v1")).toBe(2);
  });

  it("nextRecomputeAtMs 精确推进无新事件的时间边界", () => {
    const member = makeMember("m1", {
      lastTalkEndedAtMs: 1000,
    });
    let previous: SeatAllocatorPreviousState | undefined;

    const atEnd = run([member], 3, 1000, previous);
    expect(atEnd.nextRecomputeAtMs).toBe(1250);
    expect(visualStatusOf(atEnd, "m1")).toBe("talking");
    previous = atEnd.nextState;

    const at249 = run([member], 3, 1249, previous);
    expect(at249.nextRecomputeAtMs).toBe(1250);
    expect(visualStatusOf(at249, "m1")).toBe("talking");
    previous = at249.nextState;

    const at250 = run([member], 3, 1250, previous);
    expect(at250.nextRecomputeAtMs).toBe(2500);
    expect(visualStatusOf(at250, "m1")).toBe("silent");
    previous = at250.nextState;

    const at1499 = run([member], 3, 2499, previous);
    expect(at1499.nextRecomputeAtMs).toBe(2500);
    previous = at1499.nextState;

    const at1500 = run([member], 3, 2500, previous);
    expect(at1500.nextRecomputeAtMs).toBe(16_000);
    previous = at1500.nextState;

    const at14999 = run([member], 3, 15_999, previous);
    expect(at14999.nextRecomputeAtMs).toBe(16_000);
    previous = at14999.nextState;

    const at15000 = run([member], 3, 16_000, previous);
    expect(at15000.nextRecomputeAtMs).toBeNull();
  });

  it("多成员到期时返回最近的边界时间并忽略当前发言者陈旧结束时间", () => {
    const members = [
      makeMember("m1", { lastTalkEndedAtMs: 1000 }),
      makeMember("m2", { lastTalkEndedAtMs: 1400 }),
      makeMember("talker", {
        talkStatus: "talking",
        talkStartedAtMs: 500,
        lastTalkEndedAtMs: 900,
      }),
    ];
    // m1 在 1250 到达 250ms 边界，m2 在 1650 到达 250ms 边界
    const r1 = run(members, 3, 1500);
    expect(r1.nextRecomputeAtMs).toBe(1650);

    const r2 = run(members, 3, 1650, r1.nextState);
    expect(r2.nextRecomputeAtMs).toBe(2500);

    const r3 = run(members, 3, 2500, r2.nextState);
    // m1 短期保护在 2500 到期，m2 短期保护在 1400 + 1500 = 2900 到期
    expect(r3.nextRecomputeAtMs).toBe(2900);
  });
});

describe("成员移除与其他稳定行位边界", () => {
  it("成员移除后由最高优先级替补补入空行，其余行位不动", () => {
    const maxVisibleUsers = 3;
    const initial = [
      makeMember("a", { nickname: "A" }),
      makeMember("b", { nickname: "B" }),
      makeMember("c", { nickname: "C" }),
      makeMember("d", { nickname: "D" }),
      makeMember("e", { nickname: "E" }),
    ];
    const r0 = run(initial, maxVisibleUsers, 1000);
    expect(slotIds(r0)).toEqual(["a", "b", "c"]);

    const afterRemoval = initial.filter((member) => member.id !== "b");
    const r1 = run(afterRemoval, maxVisibleUsers, 2000, r0.nextState);
    expect(slotIds(r1)).toEqual(["a", "d", "c"]);
    const map1 = slotIndexMap(r1);
    expect(map1.get("a")).toBe(0);
    expect(map1.get("d")).toBe(1);
    expect(map1.get("c")).toBe(2);
    expect(r1.hiddenCount).toBe(1);
    expect(r1.hiddenTalkingCount).toBe(0);
  });

  it("人数降回 <= N 时切换为全员稳定排序视图", () => {
    const members = [
      makeMember("a", { nickname: "Alpha", isSelf: true }),
      makeMember("b", { nickname: "Bravo" }),
      makeMember("c", { nickname: "Charlie" }),
      makeMember("d", { nickname: "Delta" }),
    ];
    const r0 = run(members, 3, 1000);
    expect(slotIds(r0)).toEqual(["a", "b", "c"]);
    expect(r0.hiddenCount).toBe(1);

    const removed = members.filter((member) => member.id !== "c");
    const r1 = run(removed, 3, 2000, r0.nextState);
    expect(slotIds(r1)).toEqual(["a", "b", "d"]);
    expect(r1.hiddenCount).toBe(0);
  });
});
