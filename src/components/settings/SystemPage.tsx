import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { SettingRow, SettingsCard, ToggleSwitch } from "./SettingsControls";
import {
  type BindingSetting,
  describeSystemError,
  HOTKEY_RECORDING_EVENT,
  interpretRecordingKey,
  INVALID_SHORTCUT,
  type RecordingEvent,
  saveSystemChange,
  SYSTEM_STATUS_EVENT,
  type SystemChange,
  type SystemStatus,
} from "./systemSettings";

const ACTIONS = [
  { setting: "toggleLockHotkey", label: "切换锁定／编辑" },
  { setting: "toggleVisibilityHotkey", label: "切换显示／隐藏" },
] as const;

interface Recording {
  session: number;
  setting: BindingSetting;
}

let nextSession = 0;

function setNativeRecording(session: number, active: boolean) {
  return invoke<void>("set_hotkey_recording", { session, active });
}

export function SystemPage({ windowHandle, active }: { windowHandle: WebviewWindow; active: boolean }) {
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const [recording, setRecording] = useState<Recording | null>(null);
  const currentRecording = useRef<Recording | null>(null);
  const [error, setError] = useState("");

  async function changeSetting(change: SystemChange) {
    if (!status || pending.current) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try {
      setStatus(await saveSystemChange(status, change, (next) =>
        invoke<SystemStatus>("set_system_setting", { change: next }),
      ));
    } catch (cause) {
      setError(describeSystemError(cause));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  function releaseRecording(session: number) {
    if (currentRecording.current?.session !== session) return;
    currentRecording.current = null;
    setRecording(null);
    void setNativeRecording(session, false).catch((cause) => setError(describeSystemError(cause)));
  }

  async function beginRecording(setting: BindingSetting) {
    if (pending.current || currentRecording.current) return;
    setError("");
    const session = ++nextSession;
    const capture = { session, setting };
    currentRecording.current = capture;
    setRecording(capture);
    try {
      await setNativeRecording(session, true);
    } catch (cause) {
      if (currentRecording.current?.session === session) {
        releaseRecording(session);
        setError(describeSystemError(cause));
      }
    }
  }

  async function acceptShortcut(capture: Recording, shortcut: string) {
    if (pending.current) return;
    await changeSetting({ setting: capture.setting, value: shortcut });
    releaseRecording(capture.session);
  }

  const onNativeRecording = useEffectEvent(({ payload }: { payload: RecordingEvent }) => {
    const capture = currentRecording.current;
    if (capture?.session !== payload.session) return;
    if (payload.shortcut === null) {
      releaseRecording(capture.session);
    } else {
      void acceptShortcut(capture, payload.shortcut);
    }
  });

  useEffect(() => {
    let disposed = false;
    let receivedStatus = false;
    const unlisteners: (() => void)[] = [];
    async function loadStatus() {
      try {
        const unlistenRecording = await windowHandle.listen<RecordingEvent>(HOTKEY_RECORDING_EVENT, onNativeRecording);
        if (disposed) return unlistenRecording();
        unlisteners.push(unlistenRecording);
        const unlistenStatus = await windowHandle.listen<SystemStatus>(SYSTEM_STATUS_EVENT, ({ payload }) => {
          if (disposed) return;
          receivedStatus = true;
          setStatus(payload);
        });
        if (disposed) return unlistenStatus();
        unlisteners.push(unlistenStatus);
        const initial = await invoke<SystemStatus>("get_system_status");
        if (!disposed && !receivedStatus) setStatus(initial);
      } catch (cause) {
        if (!disposed) setError(describeSystemError(cause));
      }
    }
    void loadStatus();
    return () => {
      disposed = true;
      for (const unlisten of unlisteners) unlisten();
      const capture = currentRecording.current;
      currentRecording.current = null;
      if (capture) void setNativeRecording(capture.session, false).catch(() => undefined);
    };
  }, [windowHandle]);

  const cancelOnNavigation = useEffectEvent(() => {
    const capture = currentRecording.current;
    if (capture) releaseRecording(capture.session);
  });
  useEffect(() => {
    if (!active) cancelOnNavigation();
  }, [active]);

  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    const capture = currentRecording.current;
    if (!capture) return;
    event.preventDefault();
    event.stopPropagation();
    if (pending.current) return;
    const result = interpretRecordingKey(event);
    if (result.kind === "cancel") {
      setError("");
      releaseRecording(capture.session);
    } else if (result.kind === "invalid") {
      setError(INVALID_SHORTCUT);
    } else if (result.kind === "shortcut") {
      void acceptShortcut(capture, result.shortcut);
    }
  });
  useEffect(() => {
    const captureKey = (event: KeyboardEvent) => handleKeyDown(event);
    window.addEventListener("keydown", captureKey, true);
    return () => window.removeEventListener("keydown", captureKey, true);
  }, []);

  return (
    <div hidden={!active}>
      <header className="settings-page-header">
        <h1 className="settings-page-title">通用与系统</h1>
      </header>
      {error && <div className="settings-banner settings-banner--error" role="alert">{error}</div>}
      {!status && !error && <p className="settings-row-desc" role="status">正在读取系统设置…</p>}
      {status && (
        <>
          <SettingsCard>
            <SettingRow title="开机自动启动" description="登录 Windows 后自动在托盘运行。">
              <ToggleSwitch
                checked={status.config.autoStart}
                disabled={busy || !!recording}
                onChange={(value) => void changeSetting({ setting: "autoStart", value })}
                label="开机自动启动"
              />
            </SettingRow>
            {status.autostartError && (
              <div className="settings-banner settings-banner--error" role="alert">{status.autostartError}</div>
            )}
            <SettingRow
              title="关闭窗口时最小化到系统托盘"
              description="开启后关闭设置窗口仍会保留悬浮窗和数据源，可从托盘重新打开设置或退出程序。"
            >
              <ToggleSwitch
                checked={status.config.minimizeToTrayOnClose}
                disabled={busy || !!recording}
                onChange={(value) => void changeSetting({ setting: "minimizeToTrayOnClose", value })}
                label="关闭窗口时最小化到系统托盘"
              />
            </SettingRow>
          </SettingsCard>
          <SettingsCard>
            <SettingRow title="全局快捷键" description="默认关闭。开启后，已录制的组合键可在应用失焦时操作语音悬浮窗。">
              <ToggleSwitch
                checked={status.config.hotkeyEnabled}
                disabled={busy || !!recording}
                onChange={(value) => void changeSetting({ setting: "hotkeyEnabled", value })}
                label="全局快捷键"
              />
            </SettingRow>
            {status.hotkeyError && (
              <div className="settings-banner settings-banner--error" role="alert">{status.hotkeyError}</div>
            )}
            {ACTIONS.map(({ setting, label }) => {
              const isRecording = recording?.setting === setting;
              const shortcut = status.config[setting];
              return (
                <SettingRow key={setting} title={label} description={shortcut ?? "未设置"}>
                  <div className="settings-control-cluster">
                    <button
                      type="button"
                      className="settings-btn"
                      disabled={busy || (!!recording && !isRecording)}
                      aria-label={isRecording ? "取消录制" : `${shortcut ? "修改" : "录制"}快捷键 · ${label}`}
                      onClick={() => isRecording ? releaseRecording(recording.session) : void beginRecording(setting)}
                    >
                      {isRecording ? "取消录制" : shortcut ? "修改" : "录制"}
                    </button>
                    <button
                      type="button"
                      className="settings-btn"
                      disabled={!shortcut || busy || !!recording}
                      aria-label={`清空快捷键 · ${label}`}
                      onClick={() => void changeSetting({ setting, value: null })}
                    >
                      清空
                    </button>
                  </div>
                </SettingRow>
              );
            })}
            {recording && <p className="settings-row-desc" role="status">请按下组合键，按 Esc 取消。</p>}
          </SettingsCard>
        </>
      )}
    </div>
  );
}
