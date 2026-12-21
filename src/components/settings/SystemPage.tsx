import { t, localizeError, setLocale } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { ChevronDown, FolderOpen } from "lucide-react";
import { AboutProject } from "./ProjectInfo";
import { UpdateCheck, useUpdateCheck } from "./UpdateCheck";
import { SegmentedControl, SettingRow, SettingsCard, SettingsTabs, ToggleSwitch } from "./SettingsControls";
import {
  describeLogRotation,
  formatLogFileSize,
  getDiagnosticsInfo,
  openLogsDirectory,
  type DiagnosticsInfo,
} from "./diagnosticsActions";
import {
  type BindingSetting,
  hotkeyActions,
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

import type { LyricsOverlayConfig } from "../../types/config";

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

export function SystemPage({
  lyrics, windowHandle, active, onAlert, modalOpen, developerEnabled, mockBusy, onDeveloperChange, onUpdateAvailable,
}: {
  lyrics: LyricsOverlayConfig;
  developerEnabled: boolean;
  mockBusy: boolean;
  onDeveloperChange: (enabled: boolean) => void;
  onUpdateAvailable: (available: boolean) => void;
  windowHandle: WebviewWindow;
  active: boolean;
  onAlert: (message: string, tone?: "error" | "warning") => void;
  modalOpen: boolean;
}) {
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const language = status?.config.language;
  useEffect(() => { if (language) setLocale(language); }, [language]);
  const updates = useUpdateCheck(!!status?.config.autoCheckUpdates && !busy, onUpdateAvailable);
  const pending = useRef(false);
  const [recording, setRecording] = useState<Recording | null>(null);
  const [recordingReady, setRecordingReady] = useState(false);
  const [nativeSession, setNativeSession] = useState<number | null>(null);
  const currentRecording = useRef<Recording | null>(null);
  const [diagnostics, setDiagnostics] = useState<DiagnosticsInfo | null>(null);
  const [openingLogs, setOpeningLogs] = useState(false);

  async function handleOpenLogsDirectory() {
    if (openingLogs) return;
    setOpeningLogs(true);
    const failure = await openLogsDirectory();
    if (failure) onAlert(failure);
    setOpeningLogs(false);
  }

  async function changeSetting(change: SystemChange) {
    if (!status || pending.current) return;
    pending.current = true;
    setBusy(true);
    try {
      setStatus(await saveSystemChange(status, change, (next) =>
        invoke<SystemStatus>("set_system_setting", { change: next }),
      ));
    } catch (cause) {
      try {
        setStatus(await invoke<SystemStatus>("get_system_status"));
        onAlert(describeSystemError(cause));
      } catch (refreshError) {
        onAlert(t("{0}；刷新系统设置失败：{1}", {
          0: localizeError(describeSystemError(cause)),
          1: localizeError(describeSystemError(refreshError)),
        }));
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
    void recordingRequests.stop(session).catch((cause) => onAlert(describeSystemError(cause)));
  }

  async function beginRecording(setting: BindingSetting) {
    if (!active || !recordingReady || pending.current || currentRecording.current) return;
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
          onAlert(describeSystemError(cause));
        }
      }
    } catch (cause) {
      onAlert(describeSystemError(cause));
    }
  }

  async function acceptShortcut(capture: Recording, shortcut: string) {
    if (pending.current) return;
    await changeSetting({ setting: capture.setting, value: shortcut });
    releaseRecording(capture.session);
  }

  const reportStatusError = useEffectEvent((message: string) => onAlert(message, "warning"));
  const autostartError = status?.autostartError;
  const hotkeyError = status?.hotkeyError;
  useEffect(() => {
    if (autostartError) reportStatusError(autostartError);
  }, [autostartError]);
  useEffect(() => {
    if (hotkeyError) reportStatusError(hotkeyError);
  }, [hotkeyError]);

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
        if (!disposed) onAlert(describeSystemError(cause));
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
        onAlert(t("快捷键录制已结束，请重新录制"));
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
    if (!active || modalOpen) cancelOnNavigation();
  }, [active, modalOpen]);
  useEffect(() => {
    cancelOnNavigation();
  }, [lyrics.enabled, lyrics.lockMode]);
  useEffect(() => {
    const cancelOnBlur = () => cancelOnNavigation();
    window.addEventListener("blur", cancelOnBlur);
    return () => window.removeEventListener("blur", cancelOnBlur);
  }, []);

  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    const capture = currentRecording.current;
    if (!capture || modalOpen) return;
    event.preventDefault();
    event.stopPropagation();
    if (pending.current) return;
    const result = interpretRecordingKey(event);
    if (result.kind === "cancel") {
      releaseRecording(capture.session);
    } else if (result.kind === "invalid" || result.kind === "numpad") {
      releaseRecording(capture.session);
      onAlert(result.kind === "numpad" ? NUMPAD_UNSUPPORTED : INVALID_SHORTCUT, "warning");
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
        <h1 className="settings-page-title">{t("通用与系统")}</h1>
        <p className="settings-page-sub">{t("设置启动方式、关闭行为和快捷键，查看诊断日志与项目信息。")}</p>
      </header>
      {!status && <p className="settings-row-desc" role="status">{t("正在读取系统设置…")}</p>}
      {status && (
        <SettingsTabs label={t("通用与系统")} labels={[t("常规与快捷键"), t("诊断日志"), updates.release ? t("关于 · 有更新") : t("关于")]} onChange={() => {
          if (currentRecording.current) releaseRecording(currentRecording.current.session);
        }}>
          <>
            <SettingsCard>
              <SettingRow title={t("界面语言")}>
                <SegmentedControl ariaLabel={t("界面语言")} value={status.config.language}
                  options={[{ value: "zh-CN", label: "简体中文" }, { value: "en-US", label: "English" }]}
                  disabled={busy || !!recording}
                  onChange={(value) => void changeSetting({ setting: "language", value })} />
              </SettingRow>
              <SettingRow title={t("登录 Windows 时自动启动")} description={t("启动后在系统托盘运行。")}>
                <ToggleSwitch
                  checked={status.config.autoStart}
                  disabled={busy || !!recording}
                  onChange={(value) => void changeSetting({ setting: "autoStart", value })}
                  label={t("登录 Windows 时自动启动")}
                />
              </SettingRow>
              <SettingRow
                title={t("关闭窗口时最小化到系统托盘")}
                description={status.config.closeBehaviorRemembered
                  ? t("开启后，关闭设置窗口时悬浮窗会继续运行。关闭此选项后，关闭窗口将退出软件。")
                  : t("首次关闭窗口时会询问。也可以在这里提前选择。")}
              >
                <ToggleSwitch
                  checked={status.config.minimizeToTrayOnClose}
                  disabled={busy || !!recording}
                  onChange={(value) => void changeSetting({ setting: "minimizeToTrayOnClose", value })}
                  label={t("关闭窗口时最小化到系统托盘")}
                />
              </SettingRow>
              <SettingRow title={t("开发者选项")} description={t("开启后，可在「开发者与调试」中模拟频道活动。关闭时会停止模拟。")}>
                <ToggleSwitch label={t("开发者选项")} checked={developerEnabled}
                  disabled={mockBusy || !!recording} onChange={onDeveloperChange} />
              </SettingRow>
            </SettingsCard>
            <SettingsCard className="settings-shortcuts">
              <SettingRow title={t("全局快捷键")} description={t("开启后，可在其他应用中使用。切换锁定方式会保留已设置的组合。")}>
                <ToggleSwitch
                  checked={status.config.hotkeyEnabled}
                  disabled={busy || !!recording}
                  onChange={(value) => void changeSetting({ setting: "hotkeyEnabled", value })}
                  label={t("全局快捷键")}
                />
              </SettingRow>
              {hotkeyError && <p className="settings-row-desc" role="alert">{localizeError(hotkeyError)}</p>}
              {hotkeyActions(lyrics).map(({ setting, label }) => {
                const isRecording = recording?.setting === setting;
                const shortcut = status.config[setting];
                return (
                  <SettingRow key={setting} title={label} status={shortcut ?? t("未设置")}>
                    <div className="settings-control-cluster">
                      <button
                        type="button"
                        className="settings-btn"
                        disabled={!recordingReady || busy || (!!recording && !isRecording)}
                        aria-label={isRecording ? t("取消录制") : t("{0}快捷键 · {1}", { 0: shortcut ? t("修改") : t("录制"), 1: label })}
                        onClick={() => isRecording ? releaseRecording(recording.session) : void beginRecording(setting)}
                      >
                        {isRecording ? t("取消录制") : shortcut ? t("修改") : t("录制")}
                      </button>
                      <button
                        type="button"
                        className="settings-btn"
                        disabled={!shortcut || busy || !!recording}
                        aria-label={t("清空快捷键 · {0}", { 0: label })}
                        onClick={() => void changeSetting({ setting, value: null })}
                      >
                        {t("清空")}
                      </button>
                    </div>
                  </SettingRow>
                );
              })}
              {recording && <p className="settings-row-desc" role="status">{t("请按下组合键，按 Esc 取消。")}</p>}
            </SettingsCard>
          </>
          <>
            <DiagnosticsCard info={diagnostics} opening={openingLogs}
              onOpen={() => void handleOpenLogsDirectory()} />
          </>
          <AboutProject onAlert={onAlert}>
            <UpdateCheck updates={updates} enabled={status.config.autoCheckUpdates} disabled={busy}
              onChange={(value) => void changeSetting({ setting: "autoCheckUpdates", value })} onAlert={onAlert} />
          </AboutProject>
        </SettingsTabs>
      )}
    </div>
  );
}

export function DiagnosticsCard({ info, opening, onOpen }: {
  info: DiagnosticsInfo | null;
  opening: boolean;
  onOpen: () => void;
}) {
  const directory = info?.logDirectory ?? "%APPDATA%\\TeamSpeakOverlay\\logs";
  const location = /appdata[\\/]roaming[\\/]/i.test(directory) ? "AppData\\Roaming" : "%APPDATA%";
  return (
    <SettingsCard className="diagnostics-card">
      <div className="settings-card-head">
        <h2 className="settings-card-title">{t("诊断日志")}</h2>
        <button type="button" className="settings-btn" disabled={opening} onClick={onOpen}>
          <FolderOpen size={14} aria-hidden="true" />
          {opening ? t("正在打开…") : t("打开日志目录")}
        </button>
      </div>
      <dl className="diagnostics-stats">
        <div><dt>{t("日志级别")}</dt><dd>{info?.logLevel ?? "—"}</dd></div>
        <div>
          <dt>{t("日志保留上限")}</dt>
          <dd title={info ? describeLogRotation(info) : undefined}>
            {info ? t("{0} × {1} 个文件", { 0: formatLogFileSize(info.maxFileBytes), 1: info.maxFiles }) : "—"}
          </dd>
        </div>
        <div>
          <dt>{t("脱敏保护")}</dt>
          <dd>{!info ? "—" : info.redactionEnabled ? t("已自动开启") : t("未开启")}</dd>
        </div>
        <div><dt>{t("存储位置")}</dt><dd><code>{location}</code></dd></div>
      </dl>
      <details open className="diagnostics-details">
        <summary>
          {t("查看日志路径与脱敏规则")} <span aria-hidden="true"><ChevronDown size={14} /></span>
        </summary>
        <div className="diagnostics-body">
          <p>{t("日志目录")}<code>{directory}</code></p>
          <p>
            {info?.redactionEnabled
              ? <>{t("写入磁盘前自动脱敏")} <code>apiKey, token, tokenDpapi, clientProof, serverProof, authorization, secret</code> {t("等凭据。INFO 级别仅记录昵称、服务器地址和 UID 的长度摘要。")}</>
              : info ? t("当前未开启脱敏保护。") : t("暂时无法读取日志配置。")}
          </p>
        </div>
      </details>
    </SettingsCard>
  );
}
