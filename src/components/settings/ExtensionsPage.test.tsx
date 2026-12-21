import { invoke } from "@tauri-apps/api/core";
import type { Event, EventCallback } from "@tauri-apps/api/event";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import { createDefaultConfig } from "../../types/config";
import { ExtensionsPage, validLyricsServiceUrl } from "./ExtensionsPage";
import { credentialRequest, subscribeLyricsStatus, type LyricsStatus } from "./lyricsSettings";
import { applyConfigPatch, mergeConfigPatch } from "./settingsModel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("按鉴权模式显示凭据输入，输入默认为空", () => {
  const config = createDefaultConfig().overlays.lyrics;
  const render = (authMode: typeof config.authMode) => renderToStaticMarkup(
    <ExtensionsPage config={{ ...config, authMode }} onPatch={vi.fn()}
      beforeAction={vi.fn()} controls={{ busy: false, onVisible: vi.fn(), onLocked: vi.fn() }} />,
  );
  expect(render("apiKey")).toContain('aria-label="API Key"');
  const session = render("session");
  expect(session).toContain('aria-label="机器人 WebUI 用户名"');
  expect(session).toContain('aria-label="机器人 WebUI 密码"');
  expect(session).toContain("未保存");
  expect(session).toContain("清除登录信息");
  expect(session).toContain("重新连接");
  expect(session).not.toContain('aria-label="API Key"');
});

it.each([
  ["", true], ["http://127.0.0.1:3000", true], ["wss://bot.example/ws", true],
  ["http://bot.example/ws", false], ["https://bot.example/a/..", false],
  ["https://token@bot.example", false], ["https://bot.example?", false],
  ["http://127.0.0.1:0", false],
])("校验服务地址 %s", (url, valid) => {
  expect(validLyricsServiceUrl(url)).toBe(valid);
});

it("将凭据请求与配置补丁分离，连续歌词设置可合并", () => {
  expect(credentialRequest("apiKey", "fixture-key", "")).toEqual({ mode: "apiKey", apiKey: "fixture-key" });
  expect(credentialRequest("session", "fixture-password", "user")).toEqual({
    mode: "session", username: "user", password: "fixture-password",
  });
  const patch = mergeConfigPatch({ overlays: { lyrics: { serviceUrl: null, fontSize: 42 } } },
    { overlays: { lyrics: { displayMode: "singleLine" }, voice: { align: "right" } } });
  const next = applyConfigPatch(createDefaultConfig(), patch);
  expect(next.overlays.lyrics).toMatchObject({ serviceUrl: null, fontSize: 42, displayMode: "singleLine" });
  expect(next.overlays.voice.align).toBe("right");
  expect(JSON.stringify(next)).not.toContain("fixture-password");
});

it("订阅已保存和清除状态，忽略晚到的初始取值并在卸载时注销", async () => {
  const saved: LyricsStatus = { status: "connecting", hasCredential: true };
  const cleared: LyricsStatus = { status: "needsCredential", hasCredential: false };
  let receive: ((event: Event<LyricsStatus>) => void) | undefined;
  let resolvePull: ((status: LyricsStatus) => void) | undefined;
  const stop = vi.fn();
  const onStatus = vi.fn();
  const window = {
    listen: async <T,>(_event: string, callback: EventCallback<T>) => {
      receive = callback as EventCallback<LyricsStatus>;
      return stop;
    },
  };
  vi.mocked(invoke).mockImplementation(() => new Promise((resolve) => { resolvePull = resolve; }));
  const unsubscribe = subscribeLyricsStatus(window, onStatus, vi.fn());
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("get_lyrics_status"));
  receive?.({ event: "lyrics-status-changed", id: 1, payload: saved });
  receive?.({ event: "lyrics-status-changed", id: 1, payload: cleared });
  resolvePull?.(saved);
  await Promise.resolve();
  expect(onStatus.mock.calls).toEqual([[saved], [cleared]]);
  unsubscribe();
  expect(stop).toHaveBeenCalledOnce();
});

it.each(["linked", "independent"] as const)("歌词位置使用统一开关并说明 %s 的作用范围", (lockMode) => {
  const config = { ...createDefaultConfig().overlays.lyrics, enabled: true, lockMode };
  const html = renderToStaticMarkup(
    <ExtensionsPage config={config} onPatch={vi.fn()} beforeAction={vi.fn()} controls={{ busy: false, onVisible: vi.fn(), onLocked: vi.fn() }} />,
  );
  expect(html).toContain('aria-label="解锁拖动位置"');
  expect(html).toContain(lockMode === "linked" ? "与语音悬浮窗同步" : "仅控制歌词悬浮窗");
  expect(html).toContain("重置到主屏底部");
  expect(html).not.toContain(">解锁</button>");
  expect(html).not.toContain(">锁定</button>");
});
