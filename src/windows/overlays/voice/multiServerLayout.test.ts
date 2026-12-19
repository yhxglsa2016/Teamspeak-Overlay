import { describe, expect, it } from "vitest";
import type { ConnectionKey, VoiceCollectionLayout } from "../../../types/voice";
import {
  BELOW_ACTIVITY_RESERVED_HEIGHT_PX,
  EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX,
  GROUP_GAP_PX,
  GROUP_HEADER_HEIGHT_PX,
  GROUP_HEADER_MEMBER_GAP_PX,
  GROUP_OVERFLOW_RESERVED_HEIGHT_PX,
  MAX_OVERLAY_LOGICAL_HEIGHT_PX,
  SURFACE_VERTICAL_MARGINS_PX,
  allocateMultiServerQuotas,
  clampMultiServerLayout,
  computeGroupRowsHeightPx,
  computeMultiServerLayout,
  type MultiLayoutGroupInput,
} from "./multiServerLayout";
import {
  ABOVE_ACTIVITY_SLOT_HEIGHT_PX,
  EDIT_HEADER_HEIGHT_PX,
  EDIT_HEADER_TOTAL_HEIGHT_PX,
  EDIT_SURFACE_PADDING_PX,
  computeVoiceTopOffsetLogical,
} from "./voiceOverlayLayout";
import {
  allocateSeats,
  clampMaxVisibleUsers,
  clampVisibleCapacity,
} from "./seatAllocator";
import type { ChannelMember } from "../../../types/voice";

const key = (connectionId: string, source: ConnectionKey["source"] = "ts6"): ConnectionKey => ({
  source,
  connectionId,
});

const groups = (count: number, reconnectingIds: readonly string[] = []): MultiLayoutGroupInput[] =>
  Array.from({ length: count }, (_, index) => {
    const id = String(index + 1);
    return { key: key(id), reconnecting: reconnectingIds.includes(id) };
  });

type LayoutOverrides = Omit<Partial<VoiceCollectionLayout>, "multiServer"> & {
  multiServer?: Partial<VoiceCollectionLayout["multiServer"]>;
};

function makeLayout(overrides: LayoutOverrides = {}): VoiceCollectionLayout {
  const multi = overrides.multiServer ?? {};
  return {
    multiServer: {
      enabled: multi.enabled ?? true,
      maxVisibleServers: multi.maxVisibleServers ?? 3,
      maxVisibleUsersPerGroup: multi.maxVisibleUsersPerGroup ?? 5,
      maxVisibleUsersTotal: multi.maxVisibleUsersTotal ?? 12,
    },
    maxVisibleUsers: overrides.maxVisibleUsers ?? 8,
    scale: overrides.scale ?? 1,
    activityFeedEnabled: overrides.activityFeedEnabled ?? true,
    overflowServerCount: overrides.overflowServerCount ?? 0,
    heightPriorityKeys: overrides.heightPriorityKeys ?? [],
  };
}

const geometry = { logicalY: 200, workAreaLogicalHeight: 1040, scale: 1 };

describe("多服配置与席位容量", () => {
  it("单服 3～20 钳位保持不变，多服有效容量允许低至 1", () => {
    expect(clampMaxVisibleUsers(0)).toBe(3);
    expect(clampMaxVisibleUsers(1)).toBe(3);
    expect(clampMaxVisibleUsers(2)).toBe(3);
    expect(clampMaxVisibleUsers(8)).toBe(8);
    expect(clampMaxVisibleUsers(99)).toBe(20);
    expect(clampVisibleCapacity(1, 1)).toBe(1);
    expect(clampVisibleCapacity(0, 1)).toBe(1);
    expect(clampVisibleCapacity(5, 1)).toBe(5);

    const member: ChannelMember = {
      id: "m1",
      nickname: "Alice",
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
    };
    const single = allocateSeats({ members: [member], maxVisibleUsers: 1, nowMs: 0 });
    expect(single.slots).toHaveLength(1);
    expect(single.hiddenCount).toBe(0);
    const multi = allocateSeats({
      members: [member],
      maxVisibleUsers: 1,
      minimumCapacity: 1,
      nowMs: 0,
    });
    expect(multi.slots).toHaveLength(1);
    expect(multi.hiddenCount).toBe(0);
    const twoMembers = [member, { ...member, id: "m2", nickname: "Bob" }];
    const multiTwo = allocateSeats({
      members: twoMembers,
      maxVisibleUsers: 2,
      minimumCapacity: 1,
      nowMs: 0,
    });
    expect(multiTwo.slots).toHaveLength(2);
    const multiOne = allocateSeats({
      members: twoMembers,
      maxVisibleUsers: 1,
      minimumCapacity: 1,
      nowMs: 0,
    });
    expect(multiOne.slots).toHaveLength(1);
    expect(multiOne.hiddenCount).toBe(1);
  });

  it("多服配置按 2～5 / 2～10 / 4～20 钳位", () => {
    expect(
      clampMultiServerLayout({
        enabled: true,
        maxVisibleServers: 1,
        maxVisibleUsersPerGroup: 99,
        maxVisibleUsersTotal: 2,
      }),
    ).toEqual({
      enabled: true,
      maxVisibleServers: 2,
      maxVisibleUsersPerGroup: 10,
      maxVisibleUsersTotal: 4,
    });
    expect(
      clampMultiServerLayout({
        enabled: true,
        maxVisibleServers: 9,
        maxVisibleUsersPerGroup: 1,
        maxVisibleUsersTotal: 99,
      }),
    ).toEqual({
      enabled: true,
      maxVisibleServers: 5,
      maxVisibleUsersPerGroup: 2,
      maxVisibleUsersTotal: 20,
    });
  });
});

describe("全局配额纯函数", () => {
  it("先基础 2 席再按展示顺序稳定轮询追加额外席位", () => {
    const result = allocateMultiServerQuotas({
      groups: groups(3),
      multiServer: makeLayout().multiServer,
    });
    expect([...result.capacities.values()]).toEqual([4, 4, 4]);
    expect(result.extraOrder).toEqual([
      "ts6:1",
      "ts6:2",
      "ts6:3",
      "ts6:1",
      "ts6:2",
      "ts6:3",
    ]);
  });

  it("占位组先预扣保留容量且不参与额外席位轮询", () => {
    const result = allocateMultiServerQuotas({
      groups: [
        { key: key("1"), reconnecting: true },
        { key: key("2"), reconnecting: false },
      ],
      multiServer: makeLayout({ multiServer: { maxVisibleUsersPerGroup: 5, maxVisibleUsersTotal: 12 } })
        .multiServer,
      frozenCapacities: new Map([["ts6:1", 4]]),
    });
    expect(result.capacities.get("ts6:1")).toBe(4);
    expect(result.capacities.get("ts6:2")).toBe(5);
    expect(result.extraOrder).not.toContain("ts6:1");
  });

  it("起始基础席位超过全局上限时跳过追加额外席位", () => {
    const result = allocateMultiServerQuotas({
      groups: groups(5),
      multiServer: makeLayout({
        multiServer: { maxVisibleServers: 5, maxVisibleUsersPerGroup: 10, maxVisibleUsersTotal: 4 },
      }).multiServer,
    });
    expect(result.extraOrder).toEqual([]);
    expect([...result.capacities.values()]).toEqual([2, 2, 2, 2, 2]);
  });
});

describe("4 步确定性降级", () => {
  it("5 组 × 全局 4 人边界：降至 4 组各 1 人并显示 +1 个服务器", () => {
    const keys = groups(5).map((entry) => entry.key);
    const result = computeMultiServerLayout({
      groups: groups(5),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 5,
          maxVisibleUsersPerGroup: 5,
          maxVisibleUsersTotal: 4,
        },
        heightPriorityKeys: keys,
      }),
      geometry,
    });
    expect(result.degradedStep).toBe(3);
    expect(result.groups.map((entry) => entry.key.connectionId)).toEqual([
      "1",
      "2",
      "3",
      "4",
    ]);
    expect(result.groups.map((entry) => entry.capacity)).toEqual([1, 1, 1, 1]);
    expect(result.overflowSummaryCount).toBe(1);
    expect(result.extreme).toBe(false);
    expect(result.showActivityFeed).toBe(true);
  });

  it("5 组 × 10 人极限高度：逐级从额外席位→基础席位→裁组→极端单组单行确定性降级（MS13）", () => {
    const keys = groups(5).map((entry) => entry.key);
    const layout = makeLayout({
      multiServer: {
        maxVisibleServers: 5,
        maxVisibleUsersPerGroup: 10,
        maxVisibleUsersTotal: 20,
      },
      heightPriorityKeys: keys,
    });

    const full = computeMultiServerLayout({
      groups: groups(5),
      layout,
      geometry: { logicalY: 200, workAreaLogicalHeight: 1000, scale: 1 },
    });
    expect(full.degradedStep).toBe(0);
    expect(full.groups.map((entry) => entry.capacity)).toEqual([4, 4, 4, 4, 4]);
    expect(full.totalHeightPx).toBeLessThanOrEqual(full.maxHeightPx + 1e-6);

    const stepTwo = computeMultiServerLayout({
      groups: groups(5),
      layout,
      geometry: { logicalY: 200, workAreaLogicalHeight: 600, scale: 1 },
    });
    expect(stepTwo.degradedStep).toBe(2);
    expect(stepTwo.groups.map((entry) => entry.capacity)).toEqual([1, 1, 1, 1, 1]);
    expect(stepTwo.totalHeightPx).toBeLessThanOrEqual(stepTwo.maxHeightPx + 1e-6);

    const stepThree = computeMultiServerLayout({
      groups: groups(5),
      layout,
      geometry: { logicalY: 200, workAreaLogicalHeight: 400, scale: 1 },
    });
    expect(stepThree.degradedStep).toBe(3);
    expect(stepThree.groups.map((entry) => entry.key.connectionId)).toEqual(["1", "2"]);
    expect(stepThree.groups.map((entry) => entry.capacity)).toEqual([1, 1]);
    expect(stepThree.overflowSummaryCount).toBe(3);
    expect(stepThree.totalHeightPx).toBeLessThanOrEqual(stepThree.maxHeightPx + 1e-6);

    const extreme = computeMultiServerLayout({
      groups: groups(5),
      layout,
      geometry: { logicalY: 200, workAreaLogicalHeight: 300, scale: 1 },
    });
    expect(extreme.degradedStep).toBe(4);
    expect(extreme.extreme).toBe(true);
    expect(extreme.groups).toHaveLength(1);
    expect(extreme.groups[0].key.connectionId).toBe("1");
    expect(extreme.groups[0].capacity).toBe(1);
    expect(extreme.overflowSummaryCount).toBe(0);
    expect(extreme.showBadges).toBe(false);
    expect(extreme.showActivityFeed).toBe(false);
    expect(extreme.totalHeightPx).toBe(
      SURFACE_VERTICAL_MARGINS_PX +
        30 +
        GROUP_HEADER_HEIGHT_PX +
        GROUP_HEADER_MEMBER_GAP_PX +
        26,
    );
  });

  it("第②③步只使用 heightPriorityKeys 决定裁减顺序，与展示顺序分离（MS08 预算面）", () => {
    const [a, b, c] = groups(3).map((entry) => entry.key);
    const baseLayout = makeLayout({
      multiServer: {
        maxVisibleServers: 3,
        maxVisibleUsersPerGroup: 2,
        maxVisibleUsersTotal: 20,
      },
    });
    // 展示顺序 A,B,C；高度优先级 C > B > A，因此先裁最低优先级 A
    const dropA = computeMultiServerLayout({
      groups: groups(3),
      layout: { ...baseLayout, heightPriorityKeys: [c, b, a] },
      geometry: { logicalY: 200, workAreaLogicalHeight: 400, scale: 1 },
    });
    expect(dropA.degradedStep).toBe(3);
    expect(dropA.groups.map((entry) => entry.key.connectionId)).toEqual(["2", "3"]);
    expect(dropA.overflowSummaryCount).toBe(1);

    // 高度优先级 A > B > C，因此先裁最低优先级 C
    const dropC = computeMultiServerLayout({
      groups: groups(3),
      layout: { ...baseLayout, heightPriorityKeys: [a, b, c] },
      geometry: { logicalY: 200, workAreaLogicalHeight: 400, scale: 1 },
    });
    expect(dropC.groups.map((entry) => entry.key.connectionId)).toEqual(["1", "2"]);
    expect(dropC.overflowSummaryCount).toBe(1);
  });

  it("仅因组数上限未显示合格组时也保留摘要预算，断线占位不计入摘要", () => {
    const result = computeMultiServerLayout({
      groups: groups(5),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 3,
          maxVisibleUsersPerGroup: 2,
          maxVisibleUsersTotal: 20,
        },
        heightPriorityKeys: groups(5).map((entry) => entry.key),
      }),
      geometry,
    });
    expect(result.groups).toHaveLength(3);
    expect(result.overflowSummaryCount).toBe(2);
    expect(result.degradedStep).toBe(0);

    const withPlaceholderDropped = computeMultiServerLayout({
      groups: groups(3, ["3"]),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 2,
          maxVisibleUsersPerGroup: 2,
          maxVisibleUsersTotal: 20,
        },
      }),
      geometry,
    });
    expect(withPlaceholderDropped.groups.map((entry) => entry.key.connectionId)).toEqual([
      "1",
      "2",
    ]);
    expect(withPlaceholderDropped.overflowSummaryCount).toBe(0);
  });

  it("断线占位保留冻结容量与原高度占位，且不分配额外席位", () => {
    const result = computeMultiServerLayout({
      groups: [
        { key: key("1"), reconnecting: true },
        { key: key("2"), reconnecting: false },
      ],
      layout: makeLayout(),
      geometry,
      frozenCapacities: new Map([["ts6:1", 3]]),
    });
    const placeholder = result.groups.find((entry) => entry.key.connectionId === "1");
    expect(placeholder?.capacity).toBe(3);
    expect(placeholder?.reconnecting).toBe(true);
    const alive = result.groups.find((entry) => entry.key.connectionId === "2");
    expect(alive?.capacity).toBe(5);
    // 固定槽高度按容量预留，不用空成员数推导
    expect(computeGroupRowsHeightPx(placeholder!.capacity)).toBe(
      3 * 26 + 2 * 2,
    );
  });

  it("摘要与折叠角标预留计入固定高度，单组行高始终 26px", () => {
    const result = computeMultiServerLayout({
      groups: groups(2),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 2,
          maxVisibleUsersPerGroup: 2,
          maxVisibleUsersTotal: 4,
        },
        overflowServerCount: 2,
        heightPriorityKeys: groups(2).map((entry) => entry.key),
      }),
      geometry,
    });
    expect(result.groups.map((entry) => entry.capacity)).toEqual([2, 2]);
    expect(result.overflowSummaryCount).toBe(2);
    const expectedHeight =
      SURFACE_VERTICAL_MARGINS_PX +
      computeVoiceTopOffsetLogical({
        activityFeedEnabled: true,
        feedDirection: "above",
      }) +
      2 * (GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX) +
      2 * computeGroupRowsHeightPx(2) +
      2 * GROUP_OVERFLOW_RESERVED_HEIGHT_PX +
      GROUP_GAP_PX +
      EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX;
    expect(result.totalHeightPx).toBe(expectedHeight);
  });
});

describe("几何与 topOffsetLogical 红线", () => {
  it("5 组×10 人按 150% 副屏真实余量收敛，与原生使用同一舍入后的窗口顶", () => {
    const result = computeMultiServerLayout({
      groups: groups(5),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 5,
          maxVisibleUsersPerGroup: 10,
          maxVisibleUsersTotal: 20,
        },
      }),
      geometry: {
        logicalY: 180,
        workAreaLogicalHeight: 1040,
        scale: 1.25,
        target: {
          generation: 2,
          dpi: 144,
          workAreaLogicalWidth: 2560 / 1.5,
          workAreaLogicalHeight: 500,
          anchorTopLogical: 180,
          anchorBottomLogical: 320,
        },
      },
    });
    expect(result.direction).toBe("above");
    expect(result.maxHeightPx).toBeCloseTo(623 / 1.875);
    expect(result.groups.map((group) => group.capacity)).toEqual([1, 1, 1]);
    expect(result.overflowSummaryCount).toBe(2);
    expect(result.totalHeightPx).toBe(330);
    expect(-200 + 270 - 143 + Math.round(result.totalHeightPx * 1.875)).toBe(546);
  });
  it("向上动态条时首个标头 y=84px、首个成员 y=104px；标头不计入 topOffsetLogical", () => {
    const topOffset = computeVoiceTopOffsetLogical({
      activityFeedEnabled: true,
      feedDirection: "above",
    });
    expect(topOffset).toBe(ABOVE_ACTIVITY_SLOT_HEIGHT_PX);
    expect(topOffset).toBe(76);
    const frameTop = topOffset - EDIT_HEADER_TOTAL_HEIGHT_PX;
    const headerTop = frameTop + EDIT_SURFACE_PADDING_PX;
    const firstGroupHeaderTop = headerTop + EDIT_HEADER_HEIGHT_PX + 6;
    expect(firstGroupHeaderTop).toBe(84);
    const firstMemberTop =
      firstGroupHeaderTop + GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX;
    expect(firstMemberTop).toBe(104);

    const result = computeMultiServerLayout({
      groups: groups(3),
      layout: makeLayout(),
      geometry,
    });
    expect(result.topOffsetLogical).toBe(76);
    expect(result.direction).toBe("above");
  });

  it("向下或关闭动态条时 topOffsetLogical=30，首标头 38px、首成员 58px，并预留向下动态条槽位", () => {
    const topOffset = computeVoiceTopOffsetLogical({
      activityFeedEnabled: true,
      feedDirection: "below",
    });
    expect(topOffset).toBe(30);
    const firstGroupHeaderTop =
      topOffset - EDIT_HEADER_TOTAL_HEIGHT_PX + EDIT_SURFACE_PADDING_PX + EDIT_HEADER_HEIGHT_PX + 6;
    expect(firstGroupHeaderTop).toBe(38);
    expect(
      firstGroupHeaderTop + GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX,
    ).toBe(58);

    const below = computeMultiServerLayout({
      groups: groups(2),
      layout: makeLayout({
        multiServer: {
          maxVisibleServers: 2,
          maxVisibleUsersPerGroup: 2,
          maxVisibleUsersTotal: 4,
        },
      }),
      geometry: { logicalY: 24, workAreaLogicalHeight: 1040, scale: 1 },
    });
    expect(below.direction).toBe("below");
    expect(below.topOffsetLogical).toBe(30);
    const expected =
      SURFACE_VERTICAL_MARGINS_PX +
      30 +
      2 * (GROUP_HEADER_HEIGHT_PX + GROUP_HEADER_MEMBER_GAP_PX) +
      2 * computeGroupRowsHeightPx(2) +
      2 * GROUP_OVERFLOW_RESERVED_HEIGHT_PX +
      GROUP_GAP_PX +
      BELOW_ACTIVITY_RESERVED_HEIGHT_PX;
    expect(below.totalHeightPx).toBe(expected);
  });

  it("总高上限取 min(900, W, W - P + topOffsetLogical) 并支持缩放反算", () => {
    const result = computeMultiServerLayout({
      groups: groups(2),
      layout: makeLayout(),
      geometry: { logicalY: 400, workAreaLogicalHeight: 800, scale: 2 },
    });
    // W=400, P=200, topOffset=76 -> max = min(900, 400, 276) = 276
    expect(result.maxHeightPx).toBe(276);
    const hardLimit = computeMultiServerLayout({
      groups: groups(1),
      layout: makeLayout(),
      geometry: { logicalY: 200, workAreaLogicalHeight: 5000, scale: 1 },
    });
    expect(hardLimit.maxHeightPx).toBe(MAX_OVERLAY_LOGICAL_HEIGHT_PX);
  });
});
