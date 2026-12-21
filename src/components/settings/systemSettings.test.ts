import { expect, test, vi } from "vitest";

import { createDefaultConfig } from "../../types/config";
import {
  createRecordingRequests, hotkeyActions, describeSystemError, interpretRecordingKey, INVALID_SHORTCUT, normalizeShortcut,
  reconcileRecordingSession, saveSystemChange, type SystemStatus,
} from "./systemSettings";

function status(): SystemStatus {
  return {
    config: createDefaultConfig().system, autostartError: null, hotkeyError: null, recordingSession: null,
  };
}

function keyEvent(overrides: Partial<KeyboardEvent> = {}) {
  return {
    key: "k", code: "KeyK", ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
    repeat: false, isComposing: false, getModifierState: () => false, ...overrides,
  };
}

test("formats supported keys in the same modifier order as the backend", () => {
  expect(normalizeShortcut(" shift + alt + ctrl + k ")).toBe("Ctrl+Alt+Shift+K");
  expect(normalizeShortcut("ctrl+f24")).toBe("Ctrl+F24");
  expect(normalizeShortcut("Alt+pagedown")).toBe("Alt+PageDown");
  for (const value of ["A", "Ctrl", "Ctrl++A", "Ctrl+Ctrl+A", "Alt+F12", "Alt+F01", "Win+A",
    "Ctrl+Escape", "Ctrl+Unidentified", "Ctrl+Numpad1"]) {
    expect(normalizeShortcut(value)).toBeNull();
  }
});

test("rejects numpad digits with or without Num Lock and accepts main keyboard digits", () => {
  for (const [key, code] of [["1", "Numpad1"], ["End", "Numpad1"], ["Enter", "NumpadEnter"]]) {
    expect(interpretRecordingKey(keyEvent({ ctrlKey: true, key, code })))
      .toEqual({ kind: "numpad" });
  }
  expect(interpretRecordingKey(keyEvent({ ctrlKey: true, key: "1", code: "Digit1" })))
    .toEqual({ kind: "shortcut", shortcut: "Ctrl+1" });
});

test.each([
  ["Digit1", "Process", true, true, false, "Ctrl+1"],
  ["Digit1", "1", true, true, false, "Ctrl+1"],
  ["BracketLeft", "Process", true, false, true, "Alt+["],
  ["BracketLeft", "【", true, false, true, "Alt+["],
  ["BracketLeft", "【", false, false, true, "Alt+["],
  ["KeyA", "Process", true, true, false, "Ctrl+A"],
] as const)("records %s from the physical key during IME input", (code, key, isComposing, ctrlKey, altKey, shortcut) => {
  expect(interpretRecordingKey(keyEvent({ code, key, isComposing, ctrlKey, altKey })))
    .toEqual({ kind: "shortcut", shortcut });
});

test.each([
  ["BracketLeft", "["], ["BracketRight", "]"], ["Minus", "-"], ["Equal", "="],
  ["Backquote", "`"], ["Backslash", "\\"], ["Semicolon", ";"],
  ["Quote", "'"], ["Comma", ","], ["Period", "."], ["Slash", "/"],
])("normalizes and records physical punctuation %s", (code, symbol) => {
  const shortcut = "Ctrl+Shift+" + symbol;
  expect(normalizeShortcut("Shift+Ctrl+" + symbol)).toBe(shortcut);
  expect(interpretRecordingKey(keyEvent({ code, key: "Process", ctrlKey: true, shiftKey: true })))
    .toEqual({ kind: "shortcut", shortcut });
});

test("rejects composing numpad keys and ignores unmodified IME input", () => {
  expect(interpretRecordingKey(keyEvent({ code: "Numpad1", key: "Process", isComposing: true, ctrlKey: true })))
    .toEqual({ kind: "numpad" });
  expect(interpretRecordingKey(keyEvent({ code: "Digit1", key: "Process", isComposing: true })))
    .toEqual({ kind: "ignore" });
});

test("pressing Escape immediately cancels a queued start before any native request", async () => {
  const setNative = vi.fn(async () => undefined);
  const requests = createRecordingRequests(setNative);
  let current: number | null = 1;
  const started = requests.start(1, () => current === 1);
  expect(interpretRecordingKey(keyEvent({ key: "Escape" })).kind).toBe("cancel");
  current = null;
  await Promise.all([started, requests.stop(1)]);
  expect(setNative).not.toHaveBeenCalled();
});

test("leaving the page serializes cancellation of an in-flight start before the next recording", async () => {
  let finishStart = () => {};
  const inFlight = new Promise<void>((resolve) => { finishStart = resolve; });
  const setNative = vi.fn(async (session: number, active: boolean) => {
    if (session === 1 && active) await inFlight;
  });
  const requests = createRecordingRequests(setNative);
  let current: number | null = 1;
  const started = requests.start(1, () => current === 1);
  await Promise.resolve();
  expect(setNative.mock.calls).toEqual([[1, true]]);
  current = null;
  const cancelled = requests.stop(1);
  current = 2;
  const restarted = requests.start(2, () => current === 2);
  expect(setNative.mock.calls).toEqual([[1, true]]);
  finishStart();
  await Promise.all([started, cancelled, restarted]);
  expect(setNative.mock.calls).toEqual([[1, true], [1, false], [2, true]]);
});

test("records combinations, ignores repeated keys and modifiers, and cancels with Escape", () => {
  expect(interpretRecordingKey(keyEvent({ ctrlKey: true, shiftKey: true, key: "K" })))
    .toEqual({ kind: "shortcut", shortcut: "Ctrl+Shift+K" });
  expect(interpretRecordingKey(keyEvent({ altKey: true, key: "ArrowLeft", code: "ArrowLeft" })))
    .toEqual({ kind: "shortcut", shortcut: "Alt+Left" });
  expect(interpretRecordingKey(keyEvent({ ctrlKey: true, shiftKey: true, key: "!", code: "Digit1" })))
    .toEqual({ kind: "shortcut", shortcut: "Ctrl+Shift+1" });
  expect(interpretRecordingKey(keyEvent({ key: "Control", ctrlKey: true }))).toEqual({ kind: "ignore" });
  expect(interpretRecordingKey(keyEvent({ ctrlKey: true, repeat: true }))).toEqual({ kind: "ignore" });
  expect(interpretRecordingKey(keyEvent({ key: "Escape" }))).toEqual({ kind: "cancel" });
  expect(interpretRecordingKey(keyEvent())).toEqual({ kind: "invalid" });
  expect(interpretRecordingKey(keyEvent({ metaKey: true, ctrlKey: true }))).toEqual({ kind: "invalid" });
  expect(interpretRecordingKey(keyEvent({ ctrlKey: true, altKey: true, getModifierState: () => true })))
    .toEqual({ kind: "invalid" });
});

test("a status refresh ends local recording when native delivery failed", async () => {
  const onEnded = vi.fn();
  await reconcileRecordingSession(1, async () => ({ recordingSession: 1 }), () => true, onEnded);
  expect(onEnded).not.toHaveBeenCalled();
  await reconcileRecordingSession(1, async () => status(), () => true, onEnded);
  expect(onEnded).toHaveBeenCalledOnce();
});

test("a delayed status refresh for a cancelled recording leaves its replacement active", async () => {
  let current = 1;
  const onEnded = vi.fn();
  const refreshed = reconcileRecordingSession(1, async () => status(), () => current === 1, onEnded);
  current = 2;
  await refreshed;
  expect(onEnded).not.toHaveBeenCalled();
});

test("rejects invalid and duplicate bindings before writing even when shortcuts are disabled", async () => {
  const current = status();
  current.config.toggleLockHotkey = "Alt+Ctrl+K";
  const submit = vi.fn();
  await expect(saveSystemChange(current, { setting: "toggleVisibilityHotkey", value: "ctrl+alt+k" }, submit))
    .rejects.toThrow("两个动作不能使用同一个快捷键");
  await expect(saveSystemChange(current, { setting: "toggleVisibilityHotkey", value: "k" }, submit))
    .rejects.toThrow(INVALID_SHORTCUT);
  expect(submit).not.toHaveBeenCalled();
  expect(current.config.toggleVisibilityHotkey).toBeNull();
});

test("uses the confirmed server settings for saves and clearing, and preserves the previous value on conflict", async () => {
  const current = status();
  current.config.toggleVisibilityHotkey = "Alt+V";
  const saved = status();
  saved.config.autoStart = true;
  saved.config.hotkeyEnabled = true;
  saved.config.toggleVisibilityHotkey = "Ctrl+V";
  const submit = vi.fn().mockResolvedValueOnce(saved).mockResolvedValueOnce(status());
  expect(await saveSystemChange(current, { setting: "toggleVisibilityHotkey", value: " ctrl+v " }, submit))
    .toBe(saved);
  expect(submit).toHaveBeenNthCalledWith(1, { setting: "toggleVisibilityHotkey", value: "Ctrl+V" });
  expect((await saveSystemChange(saved, { setting: "toggleVisibilityHotkey", value: null }, submit))
    .config.toggleVisibilityHotkey).toBeNull();

  const conflict = "快捷键 Ctrl+V 已被其他程序或系统占用";
  submit.mockRejectedValueOnce(conflict);
  await expect(saveSystemChange(current, { setting: "toggleVisibilityHotkey", value: "Ctrl+V" }, submit))
    .rejects.toBe(conflict);
  expect(describeSystemError(conflict)).toBe(conflict);
  expect(current.config.toggleVisibilityHotkey).toBe("Alt+V");
});

test("快捷键按歌词模式展示，锁定联动但显隐独立", () => {
  const actions = (enabled: boolean, lockMode: "linked" | "independent") =>
    hotkeyActions({ enabled, lockMode }).map(({ setting }) => setting);
  expect(actions(false, "independent")).toEqual(["toggleLockHotkey", "toggleVisibilityHotkey"]);
  expect(actions(true, "linked")).toEqual([
    "toggleLockHotkey", "toggleVisibilityHotkey", "toggleLyricsVisibilityHotkey",
  ]);
  expect(hotkeyActions({ enabled: true, lockMode: "linked" })[0].label).toContain("全部");
  expect(actions(true, "independent")).toEqual([
    "toggleLockHotkey", "toggleLyricsLockHotkey", "toggleVisibilityHotkey", "toggleLyricsVisibilityHotkey",
  ]);
});

test("歌词组合与语音组合统一检查，支持清空", async () => {
  const current = status();
  const submit = vi.fn().mockResolvedValue(current);
  current.config.toggleLyricsLockHotkey = "Alt+Shift+L";
  for (const setting of ["toggleLockHotkey", "toggleVisibilityHotkey", "toggleLyricsVisibilityHotkey"] as const) {
    await expect(saveSystemChange(current, { setting, value: "shift+alt+l" }, submit)).rejects.toThrow("同一个快捷键");
  }
  expect(submit).not.toHaveBeenCalled();
  await saveSystemChange(current, { setting: "toggleLyricsLockHotkey", value: null }, submit);
  expect(submit).toHaveBeenCalledWith({ setting: "toggleLyricsLockHotkey", value: null });
});

test("saves language codes unchanged without shortcut normalization", async () => {
  for (const language of ["en-US", "zh-CN"] as const) {
    const current = status();
    const submit = vi.fn().mockResolvedValue(current);
    await saveSystemChange(current, { setting: "language", value: language }, submit);
    expect(submit).toHaveBeenCalledWith({ setting: "language", value: language });
  }
});
