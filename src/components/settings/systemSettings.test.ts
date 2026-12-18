import { expect, test, vi } from "vitest";

import { createDefaultConfig } from "../../types/config";
import {
  describeSystemError, interpretRecordingKey, INVALID_SHORTCUT, normalizeShortcut,
  saveSystemChange, type SystemStatus,
} from "./systemSettings";

function status(): SystemStatus {
  return { config: createDefaultConfig().system, autostartError: null, hotkeyError: null };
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
    "Ctrl+Escape", "Ctrl+Unidentified"]) {
    expect(normalizeShortcut(value)).toBeNull();
  }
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
