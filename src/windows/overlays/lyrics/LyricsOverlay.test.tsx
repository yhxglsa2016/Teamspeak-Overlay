import { setLocale } from "../../../i18n/locale";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { LyricsSurface, type LyricsProjection } from "./LyricsOverlay";

const projection: LyricsProjection = {
  visible: true, locked: true, displayMode: "doubleLine", primary: "<img onerror=alert(1)>",
  secondary: "译文", fontSize: 32, primaryColor: "#123456", secondaryColor: "#abcdef",
  outlineStrength: 3, opacity: 0.6, maxWidth: 800,
};

function render(overrides: Partial<LyricsProjection>) {
  return renderToStaticMarkup(<LyricsSurface projection={{ ...projection, ...overrides }} onLock={vi.fn()} />);
}

describe("歌词悬浮窗", () => {
  it("双行投影按纯文本绘制并应用外观", () => {
    const html = render({});
    expect(html).toContain("&lt;img onerror=alert(1)&gt;");
    expect(html).toContain("译文");
    expect(html).not.toContain("<img");
    expect(html).toContain("--lyrics-size:32px");
    expect(html).toContain("--lyrics-opacity:0.6");
    expect(html).toContain("--lyrics-outline:3px");
    expect(html).toContain("max-width:800px");
  });

  it("双行模式保留空译文槽位，单行模式省略第二行", () => {
    expect(render({ secondary: null })).toContain('class="lyrics-secondary"');
    expect(render({ displayMode: "singleLine" })).not.toContain("lyrics-secondary\">");
  });

  it("编辑态显示示例和锁定按钮", () => {
    const html = render({ locked: false, displayMode: "singleLine", primary: "示例歌词", secondary: "拖动窗口" });
    expect(html).toContain('data-editing="true"');
    expect(html).toContain("示例歌词");
    expect(html).toContain("拖动窗口");
    expect(html).toContain(">锁定</button>");
  });

  it("English translates the edit preview but preserves actual lyrics", () => {
    setLocale("en-US");
    try {
      expect(render({ locked: false })).toContain("Drag to move");
      expect(render({ locked: false })).toContain("Sample lyrics");
      expect(render({ primary: "原文" })).toContain("原文");
      expect(render({})).toContain("译文");
    } finally { setLocale("zh-CN"); }
  });

  it("隐藏和空歌词投影均不渲染", () => {
    expect(render({ visible: false })).toBe("");
    expect(render({ primary: null })).toBe("");
  });
});
