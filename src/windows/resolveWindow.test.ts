import { describe, expect, it } from "vitest";
import { resolveWindow } from "./resolveWindow";

describe("resolveWindow", () => {
  it.each(["main", "overlay-voice", "overlay-lyrics"])("路由已配置的窗口 %s", (label) => {
    expect(resolveWindow(label)).toBe(label);
  });

  it.each(["overlay-lyrics-preview", "diagnostics", "Main", ""])("拒绝未注册标签 %s", (label) => {
    expect(resolveWindow(label)).toBeUndefined();
  });
});
