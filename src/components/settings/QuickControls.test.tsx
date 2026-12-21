import { setLocale } from "../../i18n";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import { createDefaultConfig, type LyricsOverlayConfig } from "../../types/config";
import { QuickControls } from "./QuickControls";
import type { LyricsControls } from "./lyricsSettings";

function render(config: Partial<LyricsOverlayConfig>, locked?: boolean, busy = false, userVisible?: boolean) {
  const controls: LyricsControls = {
    busy, onVisible: vi.fn(), onLocked: vi.fn(),
    status: {
      status: "idle", hasCredential: false, userVisible,
      location: locked === undefined ? undefined : {
        ready: true, locked, physicalX: 0, physicalY: 0, width: 300, height: 100,
        dpi: 96, dragMoves: 0, displayChanges: 0,
      },
    },
  };
  const html = renderToStaticMarkup(
    <QuickControls voice={{ userVisible: true, locked: true }} voiceDisabled={false}
      onVoiceVisible={vi.fn()} onVoiceLocked={vi.fn()} controls={controls}
      lyrics={{ ...createDefaultConfig().overlays.lyrics, ...config }} />,
  );
  return Array.from(html.matchAll(/<button[^>]*aria-label="([^"]+)"[^>]*>/g),
    ([tag, label]) => [label, tag.includes('aria-checked="true"'), tag.includes("disabled")]);
}

it("歌词未启用时仅显示原有语音开关", () => {
  expect(render({ enabled: false, lockMode: "independent" })).toEqual([
    ["显示语音悬浮窗", true, false], ["解锁拖动位置", false, false],
  ]);
});

it("联动使用一个拖动开关，隐藏歌词后仍可直接显示", () => {
  expect(render({ enabled: true, visible: false, lockMode: "linked" })).toEqual([
    ["显示语音悬浮窗", true, false], ["显示歌词悬浮窗", false, false],
    ["解锁拖动位置", false, false],
  ]);
});

it("独立模式按各自运行状态显示，隐藏不会清除解锁状态", () => {
  const config = { enabled: true, visible: false, lockMode: "independent" } as const;
  expect(render(config, false)).toEqual([
    ["显示语音悬浮窗", true, false], ["显示歌词悬浮窗", false, false],
    ["解锁语音拖动", false, false], ["解锁歌词拖动", true, false],
  ]);
  expect(render(config, true).at(-1)).toEqual(["解锁歌词拖动", false, false]);
  const visible = { ...config, visible: true };
  expect(render(visible).at(-1)).toEqual(["解锁歌词拖动", false, true]);
  expect(render(visible, true).at(-1)).toEqual(["解锁歌词拖动", false, false]);
  expect(render(visible, true, true).map((row) => row[2])).toEqual([false, true, false, true]);
});

it("托盘或快捷键的歌词显隐状态优先于旧配置", () => {
  expect(render({ enabled: true, visible: true }, true, false, false)[1])
    .toEqual(["显示歌词悬浮窗", false, false]);
});

it("switches quick controls without changing visibility or lock state", () => {
  const config = { enabled: true, visible: false, lockMode: "independent" } as const;
  const original = render(config, false);
  try {
    setLocale("en-US");
    expect(render(config, false)).toEqual([
      ["Show voice overlay", true, false], ["Show lyrics overlay", false, false],
      ["Drag voice overlay", false, false], ["Drag lyrics overlay", true, false],
    ]);
  } finally {
    setLocale("zh-CN");
  }
  expect(render(config, false)).toEqual(original);
});
