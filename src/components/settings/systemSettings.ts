import { t } from "../../i18n";
import type { LyricsOverlayConfig, SystemConfig } from "../../types/config";

export interface SystemStatus {
  config: SystemConfig;
  autostartError: string | null;
  hotkeyError: string | null;
  recordingSession: number | null;
}

type EditableSystemSetting = Exclude<keyof SystemConfig, "closeBehaviorRemembered">;
export type SystemChange = {
  [Setting in EditableSystemSetting]: { setting: Setting; value: Exclude<SystemConfig[Setting], undefined> };
}[EditableSystemSetting];

const bindings = [
  "toggleLockHotkey", "toggleVisibilityHotkey", "toggleLyricsLockHotkey", "toggleLyricsVisibilityHotkey",
] as const;
export type BindingSetting = typeof bindings[number];

export function hotkeyActions(lyrics: Pick<LyricsOverlayConfig, "enabled" | "lockMode">) {
  const linked = lyrics.enabled && lyrics.lockMode === "linked";
  const actions: { setting: BindingSetting; label: string }[] = [
    { setting: "toggleLockHotkey", label: linked ? t("锁定或解锁全部悬浮窗") : t("锁定或解锁语音悬浮窗") },
  ];
  if (lyrics.enabled && !linked) {
    actions.push({ setting: "toggleLyricsLockHotkey", label: t("锁定或解锁歌词悬浮窗") });
  }
  actions.push({ setting: "toggleVisibilityHotkey", label: t("显示或隐藏语音悬浮窗") });
  if (lyrics.enabled) {
    actions.push({ setting: "toggleLyricsVisibilityHotkey", label: t("显示或隐藏歌词悬浮窗") });
  }
  return actions;
}

export interface RecordingEvent {
  session: number;
  shortcut: string | null;
}

export const HOTKEY_RECORDING_EVENT = "system://hotkey-recording";
export const CLOSE_PROMPT_EVENT = "system://close-prompt";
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

const PUNCTUATION_KEYS: Readonly<Record<string, string>> = {
  BracketLeft: "[", BracketRight: "]", Minus: "-", Equal: "=", Backquote: "`",
  Backslash: "\\", Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/",
};

export function normalizeShortcut(value: string): string | null {
  const parts = value.split("+").map((part) => part.trim().toUpperCase());
  const key = parts.pop() ?? "";
  const primary = /^[A-Z0-9]$|^F(?:[1-9]|1[013-9]|2[0-4])$/.test(key)
    ? key
    : NAMED_KEYS.find((name) => name.toUpperCase() === key) ??
      Object.values(PUNCTUATION_KEYS).find((symbol) => symbol === key);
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
  if (event.code === "Escape" || event.key === "Escape") return { kind: "cancel" };
  if (event.repeat || /^(Control|Alt|Shift|Meta)(Left|Right)$/.test(event.code) ||
      ["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(event.key)) {
    return { kind: "ignore" };
  }
  if (event.code.startsWith("Numpad")) return { kind: "numpad" };
  if (event.metaKey || event.getModifierState("AltGraph")) return { kind: "invalid" };
  if ((event.isComposing || event.key === "Process") && !event.ctrlKey && !event.altKey) {
    return { kind: "ignore" };
  }

  const modifiers = [];
  if (event.ctrlKey) modifiers.push("Ctrl");
  if (event.altKey) modifiers.push("Alt");
  if (event.shiftKey) modifiers.push("Shift");
  const { code } = event;
  const alphaNumeric = /^(?:Key|Digit)([A-Z0-9])$/.exec(code)?.[1];
  const punctuation = Object.hasOwn(PUNCTUATION_KEYS, code) ? PUNCTUATION_KEYS[code] : undefined;
  const key = alphaNumeric ?? punctuation
    ?? (code && code !== "Unidentified"
      ? code.replace(/^Arrow/, "")
      : event.key === " " ? "Space" : event.key.replace(/^Arrow/, ""));
  const shortcut = normalizeShortcut([...modifiers, key].join("+"));
  return shortcut ? { kind: "shortcut", shortcut } : { kind: "invalid" };
}

export async function saveSystemChange(
  current: SystemStatus,
  change: SystemChange,
  submit: (change: SystemChange) => Promise<SystemStatus>,
): Promise<SystemStatus> {
  if (change.setting !== "language" && typeof change.value === "string") {
    const normalized = normalizeShortcut(change.value);
    if (!normalized) throw new Error(INVALID_SHORTCUT);
    if (bindings.some((key) => {
      const other = current.config[key];
      return key !== change.setting && other && normalizeShortcut(other) === normalized;
    })) {
      throw new Error(t("两个动作不能使用同一个快捷键"));
    }
    change = { ...change, value: normalized };
  }
  return submit(change);
}

export function describeSystemError(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return t("系统设置操作失败，请重试");
}
