import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { SettingRow, SettingsCard, ToggleSwitch } from "./SettingsControls";
import {
  describeLogRotation,
  getDiagnosticsInfo,
  openLogsDirectory,
  type DiagnosticsInfo,
} from "./diagnosticsActions";
import {
  type BindingSetting,
  createRecordingRequests,
  describeSystemError,
  HOTKEY_RECORDING_EVENT,
  interpretRecordingKey,
  INVALID_SHORTCUT,
  NUMPAD_UNSUPPORTED,
  reconcileRecordingSession,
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

const recordingRequests = createRecordingRequests((session, active) =>
  invoke<void>("set_hotkey_recording", { session, active }),
);
const SESSION_KEY = "system.hotkeyRecordingSession";

function allocateRecordingSession() {
  const session = Number(sessionStorage.getItem(SESSION_KEY) ?? 0) + 1;
  sessionStorage.setItem(SESSION_KEY, String(session));
  return session;
}

export function SystemPage({ windowHandle, active }: { windowHandle: WebviewWindow; active: boolean }) {
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const [recording, setRecording] = useState<Recording | null>(null);
  const [recordingReady, setRecordingReady] = useState(false);
  const [nativeSession, setNativeSession] = useState<number | null>(null);
  const currentRecording = useRef<Recording | null>(null);
  const [error, setError] = useState("");
  const [diagnostics, setDiagnostics] = useState<DiagnosticsInfo | null>(null);
  const [diagnosticsError, setDiagnosticsError] = useState("");
  const [openingLogs, setOpeningLogs] = useState(false);

  async function handleOpenLogsDirectory() {
    if (openingLogs) return;
    setOpeningLogs(true);
    setDiagnosticsError("");
    const failure = await openLogsDirectory();
    if (failure) setDiagnosticsError(failure);
    setOpeningLogs(false);
  }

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
      try {
        setStatus(await invoke<SystemStatus>("get_system_status"));
      } catch (refreshError) {
        setError(`${describeSystemError(cause)}；刷新系统设置失败：${describeSystemError(refreshError)}`);
      }
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  function releaseRecording(session: number) {
    if (currentRecording.current?.session !== session) return;
    currentRecording.current = null;
    setRecording(null);
    setNativeSession(null);
    void recordingRequests.stop(session).catch((cause) => setError(describeSystemError(cause)));
  }

  async function beginRecording(setting: BindingSetting) {
    if (!active || !recordingReady || pending.current || currentRecording.current) return;
    setError("");
    try {
      const session = allocateRecordingSession();
      const capture = { session, setting };
      currentRecording.current = capture;
      setRecording(capture);
      try {
        await recordingRequests.start(session, () => currentRecording.current?.session === session);
        if (currentRecording.current?.session === session) setNativeSession(session);
      } catch (cause) {
        if (currentRecording.current?.session === session) {
          releaseRecording(session);
          setError(describeSystemError(cause));
        }
      }
    } catch (cause) {
      setError(describeSystemError(cause));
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
    setRecordingReady(false);
    setRecording(null);
    setNativeSession(null);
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
        setRecordingReady(true);
        const initial = await invoke<SystemStatus>("get_system_status");
        if (!disposed && !receivedStatus) setStatus(initial);
        const diagnosticsInfo = await getDiagnosticsInfo();
        if (!disposed && diagnosticsInfo) setDiagnostics(diagnosticsInfo);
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
      if (capture) void recordingRequests.stop(capture.session).catch(() => undefined);
    };
  }, [windowHandle]);

  const refreshRecording = useEffectEvent((session: number) =>
    reconcileRecordingSession(
      session,
      () => invoke<SystemStatus>("get_system_status"),
      () => currentRecording.current?.session === session && !pending.current,
      () => {
        releaseRecording(session);
        setError("快捷键录制已结束，请重新录制");
      },
    ));
  useEffect(() => {
    if (nativeSession === null) return;
    let checking = false;
    const refresh = () => {
      if (checking) return;
      checking = true;
      void refreshRecording(nativeSession).catch(() => {
        // A transient status read failure is retried while recording is active.
      }).finally(() => { checking = false; });
    };
    const timer = window.setInterval(refresh, 500);
    window.addEventListener("focus", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [nativeSession]);

  const cancelOnNavigation = useEffectEvent(() => {
    const capture = currentRecording.current;
    if (capture) releaseRecording(capture.session);
  });
  useEffect(() => {
    if (!active) cancelOnNavigation();
  }, [active]);
  useEffect(() => {
    const cancelOnBlur = () => cancelOnNavigation();
    window.addEventListener("blur", cancelOnBlur);
    return () => window.removeEventListener("blur", cancelOnBlur);
  }, []);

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
    } else if (result.kind === "numpad") {
      setError(NUMPAD_UNSUPPORTED);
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
                      disabled={!recordingReady || busy || (!!recording && !isRecording)}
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
          <SettingsCard>
            <div className="settings-card-head">
              <span className="settings-card-title">诊断日志</span>
            </div>
            <dl className="settings-mock-meta">
              <div>
                <dt>日志目录</dt>
                <dd>{diagnostics?.logDirectory ?? "%APPDATA%\\TeamSpeakOverlay\\logs"}</dd>
              </div>
              <div>
                <dt>日志级别</dt>
                <dd>{diagnostics?.logLevel ?? "INFO"}</dd>
              </div>
              <div>
                <dt>轮转策略</dt>
                <dd>{diagnostics ? describeLogRotation(diagnostics) : "单文件上限 5 MB，最多保留 5 个文件"}</dd>
              </div>
              <div>
                <dt>脱敏保护</dt>
                <dd>所有日志级别自动过滤敏感凭据</dd>
              </div>
            </dl>
            <div className="settings-status-guide" role="status">
              <p className="settings-row-desc">
                结构化分级日志默认输出 INFO 级别，单文件达到 5 MB 后自动轮转并最多保留 5 个文件。写入磁盘前会强制脱敏
                apiKey、token、tokenDpapi、clientProof、serverProof、authorization、secret 等凭据；INFO
                默认仅记录昵称、服务器地址与 UID 的长度摘要。
              </p>
            </div>
            <div className="settings-row">
              <div className="settings-row-text">
                <div className="settings-row-title">打开日志目录</div>
                <div className="settings-row-desc">在资源管理器中定位诊断日志文件，便于反馈问题。</div>
              </div>
              <div className="settings-control-cluster">
                <button
                  type="button"
                  className="settings-btn"
                  disabled={openingLogs}
                  onClick={() => void handleOpenLogsDirectory()}
                >
                  {openingLogs ? "正在打开…" : "打开日志目录"}
                </button>
              </div>
            </div>
            {diagnosticsError && (
              <div className="settings-banner settings-banner--error" role="alert">{diagnosticsError}</div>
            )}
          </SettingsCard>
        </>
      )}
    </div>
  );
}
