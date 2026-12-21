import { afterEach, expect, test, vi } from "vitest";
import { getLocale, localizeError, setLocale, t } from "./index";
import { syncLanguage } from "./locale";
import { settingsEn } from "./settings";
import { formatActivityFeedItemText } from "../windows/overlays/voice/activityFeed";

afterEach(() => setLocale("zh-CN"));

test("English templates have nonempty values", () => {
  for (const [key, value] of Object.entries(settingsEn)) {
    expect(value.trim(), key).not.toBe("");
  }
});

test("dynamic values and names are never translated or interpolated again", () => {
  setLocale("en-US");
  expect(t("主题色 {0} {1}", { 0: "名字{1}", 1: "#fff" })).toBe("Accent color: 名字{1} #fff");
  const item = formatActivityFeedItemText({
    eventId: "1", sessionId: "1", source: "ts6", kind: "join", nickname: "打开设置",
    arrivedAtMs: 0, expiresAtMs: 100,
  });
  expect(item.body).toBe("打开设置 joined the channel");
  expect(localizeError("快捷键 Ctrl+F5 已被其他程序或系统占用")).toContain("Ctrl+F5");
  expect(localizeError("无法连接 GitHub，请检查网络后重试。")).toContain("GitHub");
  expect(localizeError("未识别的错误")).not.toMatch(/[一-龥]/);
});

test("main answers late requests and publishes only saved language changes", () => {
  const channel = new BroadcastChannel("test-main");
  const send = vi.spyOn(channel, "postMessage");
  const dispose = syncLanguage(true, channel);
  try {
    setLocale("en-US");
    channel.dispatchEvent(new MessageEvent("message", { data: "request" }));
    channel.dispatchEvent(new MessageEvent("message", { data: "zh-CN" }));
    expect(send.mock.calls).toEqual([["zh-CN"], ["en-US"], ["en-US"]]);
    expect(getLocale()).toBe("en-US");
  } finally { dispose(); }
});

test("an overlay requests the current language and ignores invalid payloads", () => {
  const channel = new BroadcastChannel("test-overlay");
  const send = vi.spyOn(channel, "postMessage");
  const dispose = syncLanguage(false, channel);
  try {
    for (const data of ["en-US", "invalid", { language: "zh-CN" }]) {
      channel.dispatchEvent(new MessageEvent("message", { data }));
    }
    expect(getLocale()).toBe("en-US");
    expect(send.mock.calls).toEqual([["request"]]);
  } finally { dispose(); }
});
