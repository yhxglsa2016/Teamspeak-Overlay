import { describe, expect, it } from "vitest";
import { createOverflowBadgeModel } from "./overflowBadgeModel";
import {
  MAX_STATUS_ICONS,
  resolveStatusIcons,
  type StatusIconFlags,
  type StatusIconKind,
} from "./statusIcons";
import {
  computeAvatarGradient,
  extractAvatarGlyph,
  sanitizeDisplayText,
} from "./textSanitizer";
import {
  AVATAR_SIZE,
  CAPSULE_BORDER_WIDTH,
  CAPSULE_FONT_WEIGHT,
  CAPSULE_HEIGHT,
  CAPSULE_MAX_WIDTH,
  CAPSULE_MIN_WIDTH,
  CAPSULE_NAME_MAX_WIDTH,
  CAPSULE_STATE_TRANSITION,
  STATUS_ICON_AREA_MAX_WIDTH,
  STATUS_ICON_GAP,
  STATUS_ICON_SIZE,
  resolveCapsuleStyles,
} from "./voiceCapsuleStyles";

function flags(overrides: Partial<StatusIconFlags> = {}): StatusIconFlags {
  return {
    isRecording: false,
    away: false,
    outputMuted: false,
    inputMuted: false,
    inputHardwareDisabled: false,
    prioritySpeaker: false,
    ...overrides,
  };
}

const PRIORITY_INDEX: Record<StatusIconKind, number> = {
  recording: 0,
  away: 1,
  output_muted: 2,
  input_muted: 3,
};

describe("statusIcons 状态图标优先级与互斥", () => {
  it("无任何状态时返回空数组", () => {
    expect(resolveStatusIcons(flags())).toEqual([]);
  });

  it("录音 + 离开 + 闭耳 + 闭麦时仅显示 [recording, away]", () => {
    const icons = resolveStatusIcons(
      flags({
        isRecording: true,
        away: true,
        outputMuted: true,
        inputMuted: true,
      }),
    );
    expect(icons).toEqual([
      { kind: "recording", hardwareDisabled: false },
      { kind: "away", hardwareDisabled: false },
    ]);
  });

  it("离开自动互斥合并闭耳、闭麦与硬件无麦", () => {
    expect(
      resolveStatusIcons(
        flags({
          away: true,
          outputMuted: true,
          inputMuted: true,
          inputHardwareDisabled: true,
        }),
      ),
    ).toEqual([{ kind: "away", hardwareDisabled: false }]);
  });

  it("同时闭耳与闭麦时显示 [output_muted, input_muted]", () => {
    expect(
      resolveStatusIcons(flags({ outputMuted: true, inputMuted: true })),
    ).toEqual([
      { kind: "output_muted", hardwareDisabled: false },
      { kind: "input_muted", hardwareDisabled: false },
    ]);
  });

  it("硬件输入禁用且未离开、未手动闭麦时复用闭麦图标并标记 hardwareDisabled", () => {
    expect(resolveStatusIcons(flags({ inputHardwareDisabled: true }))).toEqual([
      { kind: "input_muted", hardwareDisabled: true },
    ]);
    expect(
      resolveStatusIcons(
        flags({ outputMuted: true, inputHardwareDisabled: true }),
      ),
    ).toEqual([
      { kind: "output_muted", hardwareDisabled: false },
      { kind: "input_muted", hardwareDisabled: true },
    ]);
  });

  it("手动闭麦优先于硬件禁用标记（不显示低饱和样式）", () => {
    expect(
      resolveStatusIcons(
        flags({ inputMuted: true, inputHardwareDisabled: true }),
      ),
    ).toEqual([{ kind: "input_muted", hardwareDisabled: false }]);
  });

  it("超过 2 项时按优先级截断，绝不超出 27px 图标区", () => {
    expect(
      resolveStatusIcons(
        flags({
          isRecording: true,
          away: true,
          outputMuted: true,
          inputMuted: true,
          inputHardwareDisabled: true,
        }),
      ),
    ).toHaveLength(MAX_STATUS_ICONS);

    expect(
      resolveStatusIcons(
        flags({
          isRecording: true,
          outputMuted: true,
          inputMuted: true,
        }),
      ),
    ).toEqual([
      { kind: "recording", hardwareDisabled: false },
      { kind: "output_muted", hardwareDisabled: false },
    ]);
  });

  it("prioritySpeaker 绝不占用右侧图标槽位", () => {
    expect(resolveStatusIcons(flags({ prioritySpeaker: true }))).toEqual([]);
    expect(
      resolveStatusIcons(
        flags({
          prioritySpeaker: true,
          isRecording: true,
          away: true,
          outputMuted: true,
          inputMuted: true,
        }),
      ),
    ).toEqual([
      { kind: "recording", hardwareDisabled: false },
      { kind: "away", hardwareDisabled: false },
    ]);
  });

  it("遍历全部布尔组合：长度 <= 2、按优先级排序、away 互斥且忽略 prioritySpeaker", () => {
    const booleans = [false, true] as const;
    for (const isRecording of booleans) {
      for (const away of booleans) {
        for (const outputMuted of booleans) {
          for (const inputMuted of booleans) {
            for (const inputHardwareDisabled of booleans) {
              const base = flags({
                isRecording,
                away,
                outputMuted,
                inputMuted,
                inputHardwareDisabled,
                prioritySpeaker: false,
              });
              const withPriority = { ...base, prioritySpeaker: true };
              const icons = resolveStatusIcons(base);
              expect(resolveStatusIcons(withPriority)).toEqual(icons);
              expect(icons.length).toBeLessThanOrEqual(MAX_STATUS_ICONS);

              const kinds = icons.map((icon) => icon.kind);
              expect(new Set(kinds).size).toBe(kinds.length);
              const indices = kinds.map((kind) => PRIORITY_INDEX[kind]);
              expect([...indices].sort((a, b) => a - b)).toEqual(indices);

              if (away) {
                expect(kinds).not.toContain("output_muted");
                expect(kinds).not.toContain("input_muted");
              }
            }
          }
        }
      }
    }
  });

  it("图标区最大宽度与 2 × 12px + 3px 间距一致", () => {
    expect(STATUS_ICON_SIZE).toBe(12);
    expect(STATUS_ICON_GAP).toBe(3);
    expect(STATUS_ICON_AREA_MAX_WIDTH).toBe(
      STATUS_ICON_SIZE * MAX_STATUS_ICONS + STATUS_ICON_GAP,
    );
    expect(STATUS_ICON_AREA_MAX_WIDTH).toBe(27);
  });
});

describe("textSanitizer 纯文本安全清理", () => {
  it("剥离 U+0000~U+001F 与 U+007F~U+009F 控制字符", () => {
    for (let code = 0x00; code <= 0x1f; code += 1) {
      const input = `A${String.fromCharCode(code)}B`;
      expect(sanitizeDisplayText(input)).toBe("AB");
    }
    for (let code = 0x7f; code <= 0x9f; code += 1) {
      const input = `A${String.fromCharCode(code)}B`;
      expect(sanitizeDisplayText(input)).toBe("AB");
    }
  });

  it("剥离 BIDI 双向文本欺骗字符", () => {
    const bidiCodes = [
      0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x2066, 0x2067, 0x2068, 0x2069,
      0x200e, 0x200f, 0x061c,
    ];
    let input = "Alice";
    for (const code of bidiCodes) {
      input += String.fromCharCode(code);
    }
    input += "evil";
    expect(sanitizeDisplayText(input)).toBe("Aliceevil");
  });

  it("剥离异常零宽字符但保留 Emoji ZWJ 与变体选择符", () => {
    expect(
      sanitizeDisplayText("A\u200BB\u200CC\u2060D\uFEFFE\u180EF"),
    ).toBe("ABCDEF");

    const family = "👨‍👩‍👧‍👦";
    expect(family).toContain("\u200d");
    expect(sanitizeDisplayText(family)).toBe(family);

    const redHeart = "❤️";
    expect(redHeart).toContain("\uFE0F");
    expect(sanitizeDisplayText(redHeart)).toBe(redHeart);
  });

  it("保留中英文与 Emoji，并去除首尾空白", () => {
    expect(sanitizeDisplayText("  张三 Alice 😀  ")).toBe("张三 Alice 😀");
  });

  it("首个字素提取：英文大写、中文、Emoji、组合字符与空串回退", () => {
    expect(extractAvatarGlyph("alice")).toBe("A");
    expect(extractAvatarGlyph("张三")).toBe("张");
    expect(extractAvatarGlyph("😀smile")).toBe("😀");
    expect(extractAvatarGlyph("👨‍👩‍👧‍👦手机")).toBe("👨‍👩‍👧‍👦");
    expect(extractAvatarGlyph("e\u0301clair")).toBe("E\u0301");
    expect(extractAvatarGlyph("\u202Ebeta")).toBe("B");
    expect(extractAvatarGlyph("")).toBe("?");
    expect(extractAvatarGlyph("   ")).toBe("?");
    expect(extractAvatarGlyph("\u0000\u202E\u200B")).toBe("?");
  });

  it("首字母渐变确定且对清理后文本稳定", () => {
    const a = computeAvatarGradient("Alice");
    expect(a).toMatch(/^linear-gradient\(135deg, hsl\(/);
    expect(computeAvatarGradient("Alice")).toBe(a);
    expect(computeAvatarGradient("Alice\u0000\u202E")).toBe(a);
    expect(computeAvatarGradient("Bob")).not.toBe(a);
    expect(computeAvatarGradient("")).toBe(computeAvatarGradient("   "));
  });
});

describe("OverflowBadge 折叠角标文案", () => {
  it("hiddenCount <= 0 时不渲染", () => {
    expect(createOverflowBadgeModel(0, 0)).toEqual({
      visible: false,
      text: "",
      speakingText: null,
      fullText: "",
    });
    expect(createOverflowBadgeModel(-4, 2).visible).toBe(false);
    expect(createOverflowBadgeModel(Number.NaN, 2).visible).toBe(false);
  });

  it("普通隐藏成员显示 +N 人", () => {
    const model = createOverflowBadgeModel(4, 0);
    expect(model).toEqual({
      visible: true,
      text: "+4 人",
      speakingText: null,
      fullText: "+4 人",
    });
  });

  it("存在隐藏发言者时显示 +N 人 · M 说话中（S02）", () => {
    const model = createOverflowBadgeModel(4, 2);
    expect(model).toEqual({
      visible: true,
      text: "+4 人",
      speakingText: "2 说话中",
      fullText: "+4 人 · 2 说话中",
    });
  });

  it("钳制非法与越界的隐藏/发言人数", () => {
    expect(createOverflowBadgeModel(4, 9).speakingText).toBe("4 说话中");
    expect(createOverflowBadgeModel(4, -2).speakingText).toBeNull();
    expect(createOverflowBadgeModel(4, Number.NaN).speakingText).toBeNull();
    expect(createOverflowBadgeModel(4.9, 2.7).fullText).toBe(
      "+4 人 · 2 说话中",
    );
  });
});

describe("voiceCapsuleStyles 胶囊状态样式", () => {
  const states = ["silent", "talking", "whispering"] as const;
  const aligns = ["left", "right"] as const;

  it("三种状态与左右对齐均固定 26px 行高、字重 500 与 1px 边框", () => {
    for (const state of states) {
      for (const align of aligns) {
        const styles = resolveCapsuleStyles({ state, align });
        expect(styles.container.height).toBe(CAPSULE_HEIGHT);
        expect(styles.container.height).toBe(26);
        expect(styles.container.minWidth).toBe(CAPSULE_MIN_WIDTH);
        expect(styles.container.minWidth).toBe(104);
        expect(styles.container.maxWidth).toBe(CAPSULE_MAX_WIDTH);
        expect(styles.container.maxWidth).toBe(168);
        expect(styles.container.borderRadius).toBe(9999);
        expect(styles.container.borderWidth).toBe(CAPSULE_BORDER_WIDTH);
        expect(styles.container.borderWidth).toBe(1);
        expect(styles.container.borderStyle).toBe("solid");
        expect(styles.container.fontWeight).toBe(CAPSULE_FONT_WEIGHT);
        expect(styles.container.fontWeight).toBe(500);
        expect(styles.name.fontWeight).toBe(500);
        expect(styles.name.fontSize).toBe(12);
        expect(styles.name.maxWidth).toBe(CAPSULE_NAME_MAX_WIDTH);
        expect(styles.name.maxWidth).toBe(110);
        expect(styles.avatar.width).toBe(AVATAR_SIZE);
        expect(styles.avatar.height).toBe(18);
      }
    }
  });

  it("左右对齐镜像内边距、排列方向与渐变方向", () => {
    const leftTalking = resolveCapsuleStyles({ state: "talking", align: "left" });
    expect(leftTalking.container.padding).toBe("0 8px 0 5px");
    expect(leftTalking.container.flexDirection).toBe("row");
    expect(leftTalking.container.background).toBe(
      "linear-gradient(90deg, rgba(34, 197, 94, 0.22), rgba(12, 15, 20, 0.74))",
    );

    const rightTalking = resolveCapsuleStyles({ state: "talking", align: "right" });
    expect(rightTalking.container.padding).toBe("0 5px 0 8px");
    expect(rightTalking.container.flexDirection).toBe("row-reverse");
    expect(rightTalking.container.background).toBe(
      "linear-gradient(270deg, rgba(34, 197, 94, 0.22), rgba(12, 15, 20, 0.74))",
    );
    expect(rightTalking.name.textAlign).toBe("right");
  });

  it("沉默态：低饱和头像、无外环、暗昵称", () => {
    const styles = resolveCapsuleStyles({ state: "silent", align: "left" });
    expect(styles.container.background).toBe("rgba(12, 15, 20, 0.377)");
    expect(styles.container.borderColor).toBe("rgba(255, 255, 255, 0.05)");
    expect(styles.avatar.opacity).toBe(0.62);
    expect(styles.avatar.filter).toBe("saturate(0.75)");
    expect(styles.avatar.boxShadow).toBe("0 0 0 1.5px transparent");
    expect(styles.name.color).toBe("rgba(255, 255, 255, 0.54)");
  });

  it("说话态：主题色渐变、边框与 1.8px 头像亮环", () => {
    const styles = resolveCapsuleStyles({ state: "talking", align: "left" });
    expect(styles.container.borderColor).toBe("rgba(34, 197, 94, 0.35)");
    expect(styles.avatar.opacity).toBe(1);
    expect(styles.avatar.filter).toBe("saturate(1.1)");
    expect(styles.avatar.boxShadow).toBe(
      "0 0 0 1.8px #22C55E, 0 0 8px rgba(34, 197, 94, 0.85)",
    );
    expect(styles.name.color).toBe("#FFFFFF");
  });

  it("耳语态：琥珀色覆盖、镜像渐变与暖白昵称", () => {
    const left = resolveCapsuleStyles({ state: "whispering", align: "left" });
    expect(left.container.background).toBe(
      "linear-gradient(90deg, rgba(245, 158, 11, 0.22), rgba(12, 15, 20, 0.74))",
    );
    expect(left.container.borderColor).toBe("rgba(245, 158, 11, 0.35)");
    expect(left.avatar.boxShadow).toBe(
      "0 0 0 1.8px #F59E0B, 0 0 8px rgba(245, 158, 11, 0.9)",
    );
    expect(left.name.color).toBe("#FEF3C7");

    const right = resolveCapsuleStyles({ state: "whispering", align: "right" });
    expect(right.container.background).toBe(
      "linear-gradient(270deg, rgba(245, 158, 11, 0.22), rgba(12, 15, 20, 0.74))",
    );
  });

  it("支持自定义主题色并回退非法颜色", () => {
    const custom = resolveCapsuleStyles({
      state: "talking",
      align: "left",
      accentColor: "#38BDF8",
      bgOpacity: 0.5,
    });
    expect(custom.container.background).toBe(
      "linear-gradient(90deg, rgba(56, 189, 248, 0.22), rgba(12, 15, 20, 0.66))",
    );
    expect(custom.container.borderColor).toBe("rgba(56, 189, 248, 0.35)");
    expect(custom.avatar.boxShadow).toBe(
      "0 0 0 1.8px #38BDF8, 0 0 8px rgba(56, 189, 248, 0.85)",
    );

    const invalid = resolveCapsuleStyles({
      state: "talking",
      align: "left",
      accentColor: "invalid",
    });
    expect(invalid.container.borderColor).toBe("rgba(34, 197, 94, 0.35)");
    expect(invalid.avatar.boxShadow).toContain("#22C55E");
  });

  it("透明度边界钳制且不影响字重与边框宽度", () => {
    const zero = resolveCapsuleStyles({
      state: "talking",
      align: "left",
      bgOpacity: 0,
    });
    expect(zero.container.background).toContain("rgba(12, 15, 20, 0.16)");

    const loud = resolveCapsuleStyles({
      state: "talking",
      align: "left",
      bgOpacity: 0.9,
    });
    expect(loud.container.background).toContain("rgba(12, 15, 20, 0.92)");
    expect(loud.container.fontWeight).toBe(500);
    expect(loud.container.borderWidth).toBe(1);

    const negative = resolveCapsuleStyles({
      state: "silent",
      align: "left",
      bgOpacity: -1,
    });
    expect(negative.container.background).toBe("rgba(12, 15, 20, 0)");
  });

  it("状态切换过渡仅包含视觉属性，不触发布局重排", () => {
    const allowed = new Set([
      "color",
      "background",
      "border-color",
      "box-shadow",
      "opacity",
      "filter",
    ]);
    const styles = resolveCapsuleStyles({ state: "talking", align: "left" });
    expect(styles.container.transition).toBe(CAPSULE_STATE_TRANSITION);
    expect(styles.container.transition).toContain("140ms ease");
    const properties = CAPSULE_STATE_TRANSITION.split(",").map((part) =>
      part.trim().split(" ")[0],
    );
    for (const property of properties) {
      expect(allowed.has(property)).toBe(true);
    }
  });
});
