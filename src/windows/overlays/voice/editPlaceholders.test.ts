import { describe, expect, it } from "vitest";
import { EDIT_PLACEHOLDER_MEMBERS, shouldShowEditPlaceholders } from "./editPlaceholders";

describe("editPlaceholders", () => {
  it("提供 4 条用于编辑态对齐的静态占位成员", () => {
    expect(EDIT_PLACEHOLDER_MEMBERS).toHaveLength(4);
    const ids = new Set(EDIT_PLACEHOLDER_MEMBERS.map((member) => member.id));
    expect(ids.size).toBe(4);
    expect(EDIT_PLACEHOLDER_MEMBERS.some((member) => member.talkStatus === "talking")).toBe(true);
    expect(EDIT_PLACEHOLDER_MEMBERS.some((member) => member.talkStatus === "whispering")).toBe(true);
  });

  it("仅在解锁编辑态且无有效语音数据时渲染静态占位成员", () => {
    expect(shouldShowEditPlaceholders(false, false)).toBe(true);
    expect(shouldShowEditPlaceholders(false, true)).toBe(false);
    expect(shouldShowEditPlaceholders(true, false)).toBe(false);
    expect(shouldShowEditPlaceholders(true, true)).toBe(false);
  });
});
