import type { SystemConfig } from "../../types/config";

export interface SystemStatus {
  config: SystemConfig;
  autostartError: string | null;
  hotkeyError: string | null;
  recordingSession: number | null;
}

export type SystemChange = {
  [Setting in keyof SystemConfig]: { setting: Setting; value: SystemConfig[Setting] };
}[keyof SystemConfig];

export type BindingSetting = "toggleLockHotkey" | "toggleVisibilityHotkey";

export interface RecordingEvent {
  session: number;
  shortcut: string | null;
}

export const HOTKEY_RECORDING_EVENT = "system://hotkey-recording";
export const SYSTEM_STATUS_EVENT = "system://status";
export const INVALID_SHORTCUT = "请输入 Ctrl、Alt 或 Shift 加一个有效主键的组合";
export const NUMPAD_UNSUPPORTED = "暂不支持小键盘按键，请使用主键盘区按键";

export async function reconcileRecordingSession(
  session: number,
  readStatus: () => Promise<Pick<SystemStatus, "recordingSession">>,
  isCurrent: () => boolean,
  onEnded: () => void,
) {
  const { recordingSession } = await readStatus();
  if (recordingSession !== session && isCurrent()) onEnded();
}

export function createRecordingRequests(setNative: (session: number, active: boolean) => Promise<void>) {
  let queue = Promise.resolve();
  let nativeSession: number | null = null;

  function enqueue(operation: () => Promise<void>) {
    const result = queue.then(operation);
    queue = result.catch(() => undefined);
    return result;
  }

  async function stop(session: number) {
    if (nativeSession !== session) return;
    await setNative(session, false);
    nativeSession = null;
  }

  return {
    start(session: number, isCurrent: () => boolean) {
      return enqueue(async () => {
        if (!isCurrent()) return;
        nativeSession = session;
        await setNative(session, true);
        if (!isCurrent()) await stop(session);
      });
    },
    stop(session: number) {
      return enqueue(() => stop(session));
    },
  };
}

const MODIFIERS = ["Ctrl", "Alt", "Shift"];
const NAMED_KEYS = [
  "Backspace", "Delete", "Down", "End", "Enter", "Home", "Insert", "Left",
  "PageDown", "PageUp", "Right", "Space", "Tab", "Up",
];

export function normalizeShortcut(value: string): string | null {
  const parts = value.split("+").map((part) => part.trim().toUpperCase());
  const key = parts.pop() ?? "";
  const primary = /^[A-Z0-9]$|^F(?:[1-9]|1[013-9]|2[0-4])$/.test(key)
    ? key
    : NAMED_KEYS.find((name) => name.toUpperCase() === key);
  const modifiers = MODIFIERS.filter((name) => parts.includes(name.toUpperCase()));
  if (!primary || modifiers.length === 0 || modifiers.length !== parts.length) return null;
  return [...modifiers, primary].join("+");
}

type RecordingKey =
  | { kind: "ignore" | "cancel" | "invalid" | "numpad" }
  | { kind: "shortcut"; shortcut: string };

export function interpretRecordingKey(
  event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "altKey" | "shiftKey" |
    "metaKey" | "repeat" | "isComposing" | "getModifierState">,
): RecordingKey {
  if (event.key === "Escape") return { kind: "cancel" };
  if (event.repeat || event.isComposing || ["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(event.key)) {
    return { kind: "ignore" };
  }
  if (event.code.startsWith("Numpad")) return { kind: "numpad" };
  if (event.metaKey || event.getModifierState("AltGraph")) return { kind: "invalid" };

  const modifiers = [];
  if (event.ctrlKey) modifiers.push("Ctrl");
  if (event.altKey) modifiers.push("Alt");
  if (event.shiftKey) modifiers.push("Shift");
  const digit = /^Digit([0-9])$/.exec(event.code)?.[1];
  const key = digit ?? (event.key === " " ? "Space" : event.key.replace(/^Arrow/, ""));
  const shortcut = normalizeShortcut([...modifiers, key].join("+"));
  return shortcut ? { kind: "shortcut", shortcut } : { kind: "invalid" };
}

export async function saveSystemChange(
  current: SystemStatus,
  change: SystemChange,
  submit: (change: SystemChange) => Promise<SystemStatus>,
): Promise<SystemStatus> {
  if ((change.setting === "toggleLockHotkey" || change.setting === "toggleVisibilityHotkey") &&
      change.value !== null) {
    const other = change.setting === "toggleLockHotkey"
      ? current.config.toggleVisibilityHotkey
      : current.config.toggleLockHotkey;
    const normalized = normalizeShortcut(change.value);
    if (!normalized) throw new Error(INVALID_SHORTCUT);
    if (other && normalizeShortcut(other) === normalized) {
      throw new Error("两个动作不能使用同一个快捷键");
    }
    change = { ...change, value: normalized };
  }
  return submit(change);
}

export function describeSystemError(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "系统设置操作失败，请重试";
}
