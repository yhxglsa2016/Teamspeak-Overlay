import { t, localize } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { AudioLines, Cable, CircleCheck, Code, Layers, SlidersHorizontal } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { ConnectionsPage } from "../../components/settings/ConnectionsPage";
import { DeveloperPage } from "../../components/settings/DeveloperPage";
import { ExtensionsPage } from "../../components/settings/ExtensionsPage";
import { SettingsBrand } from "../../components/settings/ProjectInfo";
import {
  ConfigPatchScheduler,
  DEFAULT_ACCENT_COLOR,
  accentCssVariables,
  applyConfigPatch,
  createDataSourcePatch,
  createVoicePatch,
  deriveNavBadges,
  deriveSharedOverlayStatus,
  withVoicePatch,
} from "../../components/settings/settingsModel";
import { CloseBehaviorDialog, SettingsAlert } from "../../components/settings/SettingsDialog";
import { CLOSE_PROMPT_EVENT } from "../../components/settings/systemSettings";
import { SystemPage } from "../../components/settings/SystemPage";
import { QuickControls } from "../../components/settings/QuickControls";
import { subscribeLyricsStatus, type LyricsControls, type LyricsStatus } from "../../components/settings/lyricsSettings";
import { VoiceOverlayPage } from "../../components/settings/VoiceOverlayPage";
import type {
  AppConfig,
  AppConfigPatch,
  DataSourceMode,
  PreferredSource,
  VoiceOverlayConfigPatch,
} from "../../types/config";
import {
  MOCK_STATE_EVENT,
  type MockAction,
  type MockPreset,
  type MockRuntimeState,
  type MockScriptId,
} from "../../types/mock";
import {
  OVERLAY_STATE_EVENT,
  type OverlayStateSnapshot,
  type VoiceOverlayRuntimeState,
} from "../../types/overlay";
import type { SourceStatus } from "../../types/voice";

type SettingsPage = "connections" | "voice" | "extensions" | "system" | "developer";

const DEVELOPER_KEY = "settings.developerEnabled";

const NAV_ITEMS: readonly { id: Exclude<SettingsPage, "developer">; label: string; Icon: typeof Cable }[] = [
  { id: "connections", label: "连接与数据源", Icon: Cable },
  { id: "voice", label: "语音悬浮窗", Icon: AudioLines },
  { id: "extensions", label: "歌词悬浮窗", Icon: Layers },
  { id: "system", label: "通用与系统", Icon: SlidersHorizontal },
];

function describeError(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message;
  return t("操作失败，请稍后重试");
}

export function MainWindow({ windowHandle }: { windowHandle: WebviewWindow }) {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const configRef = useRef<AppConfig | null>(null);
  const bridgePortRef = useRef<number | null>(null);
  const patchSchedulerRef = useRef<ConfigPatchScheduler | null>(null);

  const [overlay, setOverlay] = useState<OverlayStateSnapshot | null>(null);
  const overlayRef = useRef<OverlayStateSnapshot | null>(null);
  overlayRef.current = overlay;
  const [sourceStatus, setSourceStatus] = useState<SourceStatus | null>(null);
  const [mockState, setMockState] = useState<MockRuntimeState | null>(null);
  const contentRef = useRef<HTMLElement>(null);
  const [page, setPage] = useState<SettingsPage>("connections");
  const [updateAvailable, setUpdateAvailable] = useState(false);
  useEffect(() => { contentRef.current?.scrollTo(0, 0); }, [page]);
  const [developerEnabled, setDeveloperEnabled] = useState(() => {
    try {
      return localStorage.getItem(DEVELOPER_KEY) === "true";
    } catch {
      return false;
    }
  });
  const [mockBusy, setMockBusy] = useState(false);
  const [ts6RepairBusy, setTs6RepairBusy] = useState(false);
  const [overlayBusy, setOverlayBusy] = useState(false);
  const [lyricsModeBusy, setLyricsModeBusy] = useState(false);
  const [lyricsBusy, setLyricsBusy] = useState(false);
  const [lyricsStatus, setLyricsStatus] = useState<LyricsStatus>();
  const [alerts, setAlerts] = useState<{ message: string; tone: "error" | "warning" }[]>([]);
  const [closePrompt, setClosePrompt] = useState(false);
  const [closeBusy, setCloseBusy] = useState(false);
  const closePending = useRef(false);
  const noticeId = useRef(0);
  const [notice, setNotice] = useState<{ id: number; message: string } | null>(null);
  const [exiting, setExiting] = useState(false);

  function showNotice(message: string) {
    setNotice({ id: ++noticeId.current, message });
  }

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => {
      setNotice((current) => current === notice ? null : current);
    }, 2700);
    return () => window.clearTimeout(timer);
  }, [notice]);

  function reportAlert(message: string, tone: "error" | "warning" = "error") {
    if (!message) return;
    setAlerts((pending) => pending.some((alert) => alert.message === message)
      ? pending
      : [...pending, { message, tone }]);
  }

  async function chooseCloseBehavior(minimizeToTray: boolean, remember: boolean) {
    if (closePending.current) return;
    closePending.current = true;
    setCloseBusy(true);
    try {
      await invoke("confirm_main_close", { minimizeToTray, remember });
    } catch (cause) {
      reportAlert(describeError(cause));
    } finally {
      setClosePrompt(false);
      closePending.current = false;
      setCloseBusy(false);
    }
  }

  function applyConfig(next: AppConfig) {
    if (bridgePortRef.current !== null) {
      next = {
        ...next,
        dataSource: { ...next.dataSource, ts3BridgePort: bridgePortRef.current },
      };
    }
    configRef.current = next;
    setConfig(next);
  }

  function syncLocalConfigFromOverlay(voice: VoiceOverlayRuntimeState) {
    const current = configRef.current;
    if (!current) return;
    const voiceConfig = current.overlays.voice;
    if (
      voiceConfig.visible === voice.userVisible &&
      voiceConfig.x === voice.logicalX &&
      voiceConfig.y === voice.logicalY &&
      voiceConfig.monitorId === voice.monitorId
    ) {
      return;
    }
    applyConfig(
      withVoicePatch(current, {
        visible: voice.userVisible,
        x: voice.logicalX,
        y: voice.logicalY,
        monitorId: voice.monitorId,
      }),
    );
  }

  function applyMergedConfigResponse(fresh: AppConfig) {
    const unconfirmed = patchSchedulerRef.current?.peekUnconfirmed() ?? null;
    applyConfig(unconfirmed ? applyConfigPatch(fresh, unconfirmed) : fresh);
  }

  async function submitConfigPatch(patch: AppConfigPatch) {
    try {
      const fresh = await invoke<AppConfig>("patch_config", { patch });
      applyMergedConfigResponse(fresh);
    } catch (cause) {
      try {
        applyMergedConfigResponse(await invoke<AppConfig>("get_config"));
        reportAlert(describeError(cause));
      } catch (refreshCause) {
        reportAlert(describeError(cause) + "\n" + t("刷新配置失败：") + describeError(refreshCause));
      }
    }
  }

  function updateConfigPatch(patch: AppConfigPatch) {
    const current = configRef.current;
    if (!current) return;
    const transition = patchSchedulerRef.current?.enqueue(patch);
    if (transition) {
      setLyricsModeBusy(true);
      void transition.finally(() => setLyricsModeBusy(false));
    } else {
      applyConfig(applyConfigPatch(current, patch));
    }
  }

  function syncBridgePort(port: number) {
    bridgePortRef.current = port;
    const current = configRef.current;
    if (current && current.dataSource.ts3BridgePort !== port) applyConfig(current);
  }

  useEffect(() => {
    let disposed = false;
    let receivedSourceEvent = false;
    function applySourceStatus(status: SourceStatus) {
      if (status.ts3.port !== null) syncBridgePort(status.ts3.port);
      setSourceStatus(status);
    }
    const unlisteners: (() => void)[] = [];
    const scheduler = new ConfigPatchScheduler({ submit: submitConfigPatch });
    patchSchedulerRef.current = scheduler;
    const report = (cause: unknown) => {
      if (!disposed) reportAlert(describeError(cause));
    };

    async function bootstrap() {
      try {
        const unlistenExit = await windowHandle.listen("system://prepare-exit", () => {
          if (disposed) return;
          setExiting(true);
          const patch = scheduler.takePendingForExit();
          void scheduler.whenIdle()
            .then(() => invoke("submit_exit_config", { patch }))
            .catch(report);
        });
        if (disposed) {
          unlistenExit();
          return;
        }
        unlisteners.push(unlistenExit);

        const unlistenClose = await windowHandle.listen(CLOSE_PROMPT_EVENT, () => {
          if (!disposed) setClosePrompt(true);
        });
        if (disposed) return unlistenClose();
        unlisteners.push(unlistenClose);

        const unlistenOverlay = await windowHandle.listen<OverlayStateSnapshot>(
          OVERLAY_STATE_EVENT,
          ({ payload }) => {
            if (disposed) return;
            overlayRef.current = payload;
            setOverlay(payload);
            syncLocalConfigFromOverlay(payload.voice);
          },
        );
        if (disposed) {
          unlistenOverlay();
          return;
        }
        unlisteners.push(unlistenOverlay);

        const unlistenSource = await windowHandle.listen<SourceStatus>(
          "source://status",
          ({ payload }) => {
            if (disposed) return;
            receivedSourceEvent = true;
            applySourceStatus(payload);
            void invoke<MockRuntimeState>("get_mock_state").then(
              (next) => {
                if (!disposed) setMockState(next);
              },
              () => undefined,
            );
          },
        );
        if (disposed) {
          unlistenSource();
          return;
        }
        unlisteners.push(unlistenSource);

        const unlistenMock = await windowHandle.listen<MockRuntimeState>(
          MOCK_STATE_EVENT,
          ({ payload }) => {
            if (disposed) return;
            setMockState(payload);
          },
        );
        if (disposed) {
          unlistenMock();
          return;
        }
        unlisteners.push(unlistenMock);
      } catch (cause) {
        report(cause);
        return;
      }

      void invoke<AppConfig>("get_config").then((next) => {
        if (!disposed) {
          applyConfig(next);
          const currentOverlay = overlayRef.current;
          if (currentOverlay) syncLocalConfigFromOverlay(currentOverlay.voice);
        }
      }, report);
      void invoke<OverlayStateSnapshot>("get_overlay_state").then((next) => {
        if (!disposed) {
          overlayRef.current = next;
          setOverlay(next);
          syncLocalConfigFromOverlay(next.voice);
        }
      }, report);
      void invoke<SourceStatus>("get_source_status").then((next) => {
        if (!disposed && !receivedSourceEvent) applySourceStatus(next);
      }, report);
      void invoke<MockRuntimeState>("get_mock_state").then((next) => {
        if (!disposed) setMockState(next);
      }, report);
    }

    void bootstrap();
    return () => {
      disposed = true;
      scheduler.dispose();
      if (patchSchedulerRef.current === scheduler) {
        patchSchedulerRef.current = null;
      }
      for (const unlisten of unlisteners) unlisten();
    };
  }, [windowHandle]);

  const accentColor = config
    ? deriveSharedOverlayStatus(overlay?.voice ?? null, config).accentColor
    : DEFAULT_ACCENT_COLOR;

  useEffect(() => {
    const css = accentCssVariables(accentColor);
    document.documentElement.style.setProperty("--accent", css.accent);
    document.documentElement.style.setProperty("--accent-rgb", css.accentRgb);
  }, [accentColor]);

  useEffect(() => subscribeLyricsStatus(
    windowHandle, setLyricsStatus, () => reportAlert(t("读取歌词连接状态失败")),
  ), [windowHandle]);

  async function flushSettings() {
    patchSchedulerRef.current?.flush();
    await patchSchedulerRef.current?.whenIdle();
  }

  async function runLyricsAction(change: { visible: boolean } | { locked: boolean }) {
    setLyricsBusy(true);
    try {
      await flushSettings();
      const lyrics = configRef.current?.overlays.lyrics;
      if (!lyrics?.enabled) return;
      if ("visible" in change) {
        await invoke("set_lyrics_overlay_visible", change);
        const current = configRef.current;
        if (current) applyConfig({
          ...current,
          overlays: { ...current.overlays, lyrics: { ...current.overlays.lyrics, ...change } },
        });
      } else {
        await invoke("set_lyrics_overlay_locked", change);
      }
    } catch (cause) {
      reportAlert(describeError(cause));
    } finally {
      setLyricsBusy(false);
    }
  }

  async function runOverlayAction(
    command: string,
    args: Record<string, unknown> | undefined,
    okText?: string,
  ) {
    setOverlayBusy(true);
    setNotice(null);
    try {
      if (command === "set_voice_overlay_locked") await flushSettings();
      const snapshot = await invoke<OverlayStateSnapshot>(command, args);
      overlayRef.current = snapshot;
      setOverlay(snapshot);
      syncLocalConfigFromOverlay(snapshot.voice);
      if (okText) showNotice(okText);
    } catch (cause) {
      reportAlert(describeError(cause));
    } finally {
      setOverlayBusy(false);
    }
  }

  function handleToggleVisible(visible: boolean) {
    void runOverlayAction(
      "set_voice_overlay_visible",
      { visible },
      visible ? t("语音悬浮窗已显示") : t("语音悬浮窗已隐藏"),
    );
  }

  function handleToggleLocked(locked: boolean) {
    const lyrics = configRef.current?.overlays.lyrics;
    const target = lyrics?.enabled && lyrics.lockMode === "linked" ? t("语音和歌词悬浮窗") : t("语音悬浮窗");
    void runOverlayAction(
      "set_voice_overlay_locked",
      { locked },
      locked ? t("{0}已锁定", { 0: target }) : t("已解锁，可拖动{0}", { 0: target }),
    );
  }

  function handleResetPosition() {
    void runOverlayAction(
      "reset_voice_overlay_position",
      undefined,
      t("语音悬浮窗已移到主屏左上角"),
    );
  }

  function handleRecoverTopmost() {
    void runOverlayAction(
      "recover_voice_overlay_topmost",
      undefined,
      t("已恢复语音悬浮窗置顶"),
    );
  }

  async function runMockCommand(command: string, args?: Record<string, unknown>) {
    setMockBusy(true);
    setNotice(null);
    try {
      if (command === "run_mock_script" && typeof args?.script === "string" && args.script.startsWith("m")) {
        patchSchedulerRef.current?.flush();
        await patchSchedulerRef.current?.whenIdle();
      }
      const next = await invoke<MockRuntimeState>(command, args);
      setMockState(next);
      void invoke<SourceStatus>("get_source_status").then(
        (status) => setSourceStatus(status),
        () => undefined,
      );
      return next;
    } catch (cause) {
      reportAlert(describeError(cause));
      return null;
    } finally {
      setMockBusy(false);
    }
  }

  async function changeDeveloperMode(enabled: boolean) {
    if (mockBusy) return;
    if (!enabled && (mockState?.enabled !== false || sourceStatus?.mockEnabled)) {
      const stopped = await runMockCommand("stop_mock");
      if (!stopped || stopped.enabled) return;
    }
    setDeveloperEnabled(enabled);
    if (!enabled) setPage((current) => current === "developer" ? "system" : current);
    try {
      localStorage.setItem(DEVELOPER_KEY, String(enabled));
    } catch {
      reportAlert(t("开发者选项仅在本次会话中生效，无法保存到本机。"), "warning");
    }
  }

  function handleMockPreset(preset: MockPreset) {
    void runMockCommand("start_mock_preset", { preset });
  }

  function handleMockScript(script: MockScriptId) {
    void runMockCommand("run_mock_script", {
      script,
      maxVisibleUsers: configRef.current?.overlays.voice.maxVisibleUsers ?? null,
    });
  }

  function handleMockRandom(seed: number | null) {
    void runMockCommand("start_mock_random", { seed });
  }

  function handleMockAction(action: MockAction) {
    void runMockCommand("trigger_mock_action", { action });
  }

  function handleMockStop() {
    void runMockCommand("stop_mock");
  }

  async function handleRepairTs6Pairing() {
    if (ts6RepairBusy || sourceStatus?.ts6.authState === "awaiting_approval") {
      return;
    }
    setTs6RepairBusy(true);
    setNotice(null);
    try {
      await invoke("repair_ts6_pairing");
      showNotice(t("已重新请求配对，请在 TS6 弹窗中确认授权"));
      void invoke<SourceStatus>("get_source_status").then(
        (status) => setSourceStatus(status),
        () => undefined,
      );
    } catch (cause) {
      reportAlert(describeError(cause));
    } finally {
      setTs6RepairBusy(false);
    }
  }

  const [legacyPluginNotice, setLegacyPluginNotice] = useState<"waiting" | "shown" | "dismissed">("waiting");
  const legacyPluginConnected = sourceStatus?.ts3.pluginAuthenticated === true
    && sourceStatus.ts3.bridgeProtocolVersion === 1;
  useEffect(() => {
    if (legacyPluginConnected) {
      setLegacyPluginNotice((current) => current === "waiting" ? "shown" : current);
    }
  }, [legacyPluginConnected]);

  const ts3Error = sourceStatus?.mode === "ts6" ? null : sourceStatus?.ts3.lastError;
  const ts6State = sourceStatus?.mode === "ts3" ? null : sourceStatus?.ts6.authState;
  const ts6Error = ts6State === "rejected" || ts6State === "incompatible"
    ? sourceStatus?.ts6.lastError
    : null;
  useEffect(() => {
    if (ts3Error) reportAlert(ts3Error, "warning");
  }, [ts3Error]);
  useEffect(() => {
    if (ts6Error) reportAlert(ts6Error, "warning");
  }, [ts6Error]);

  const alert = alerts[0];
  const modal = exiting ? null : closePrompt ? (
    <CloseBehaviorDialog busy={closeBusy} onDismiss={() => setClosePrompt(false)}
      onChoose={(minimizeToTray, remember) => void chooseCloseBehavior(minimizeToTray, remember)} />
  ) : alert ? (
    <SettingsAlert {...alert} onDismiss={() => setAlerts((pending) => pending.slice(1))} />
  ) : null;

  if (!config) {
    return (
      <div className="settings-root" inert={exiting}>
        <aside className="settings-sidebar" aria-label={t("设置导航")}>
          <SettingsBrand onAlert={reportAlert} />
        </aside>
        <main className="settings-content">
          <p className="settings-row-desc">{t("正在加载配置…")}</p>
        </main>
        {modal}
      </div>
    );
  }

  const navBadges = deriveNavBadges(sourceStatus, mockState, overlay?.voice ?? null, config?.overlays.lyrics.enabled);
  const shared = deriveSharedOverlayStatus(overlay?.voice ?? null, config);
  const lyricsControls: LyricsControls = {
    status: lyricsStatus,
    busy: lyricsBusy || lyricsModeBusy || overlayBusy,
    onVisible: (visible) => void runLyricsAction({ visible }),
    onLocked: (locked) => void runLyricsAction({ locked }),
  };
  const voiceReady = overlay?.voice.ready ?? false;

  return (
    <div className="settings-root" inert={exiting}>
      <aside className="settings-sidebar" aria-label={t("设置导航")}>
        <SettingsBrand onAlert={reportAlert} />

        <nav className="settings-nav" aria-label={t("设置页面")}>
          {NAV_ITEMS.map(({ id, label, Icon }) => (
            <button
              key={id}
              type="button"
              className="settings-nav-item"
              aria-current={page === id ? "page" : undefined}
              onClick={() => setPage(id)}
            >
              <Icon size={16} strokeWidth={2} aria-hidden="true" />
              <span className="settings-nav-label">{localize(label)}</span>
              {id === "system" && updateAvailable && (
                <span className="settings-nav-badge settings-nav-badge--ok">{t("有更新")}</span>
              )}
              {id !== "system" && (
                <span className={`settings-nav-badge settings-nav-badge--${navBadges[id].tone}`}>
                  {navBadges[id].label}
                </span>
              )}
            </button>
          ))}
          {developerEnabled && (
            <div className="settings-debug-group" role="group" aria-labelledby="debug-tools">
              <div id="debug-tools">{t("调试工具")}</div>
              <button
                type="button"
                className="settings-nav-item"
                aria-current={page === "developer" ? "page" : undefined}
                onClick={() => setPage("developer")}
              >
                <Code size={16} strokeWidth={1.7} aria-hidden="true" />
                <span className="settings-nav-label">{t("开发者与调试")}</span>
                <span className="settings-nav-badge settings-nav-badge--dev" aria-hidden="true">DEV</span>
              </button>
            </div>
          )}
        </nav>

        <QuickControls voice={shared} voiceDisabled={overlayBusy || lyricsModeBusy || !voiceReady}
          onVoiceVisible={handleToggleVisible} onVoiceLocked={handleToggleLocked}
          lyrics={config.overlays.lyrics} controls={lyricsControls} />
      </aside>

      <main ref={contentRef} className="settings-content">
        {legacyPluginNotice === "shown" && (
          <div className="settings-banner settings-status-guide">
            <p className="settings-row-desc" role="status">{t("当前 TS3 插件仅支持一个服务器。升级插件后即可同时显示多个 TS3 服务器，不影响 TS6。")}</p>
            <button type="button" className="settings-btn" onClick={() => setLegacyPluginNotice("dismissed")}>
              {t("关闭升级提示")}
            </button>
          </div>
        )}
        {page === "connections" && (
          <ConnectionsPage
            config={config}
            windowHandle={windowHandle}
            sourceStatus={sourceStatus}
            ts6RepairBusy={ts6RepairBusy}
            onDataSourceModeChange={(mode: DataSourceMode) =>
              updateConfigPatch(createDataSourcePatch({ mode }))
            }
            onPreferredSourceChange={(preferred: PreferredSource) =>
              updateConfigPatch(createDataSourcePatch({ defaultPreferred: preferred }))
            }
            onSaveTs6Port={(ts6Port) => updateConfigPatch(createDataSourcePatch({ ts6Port }))}
            onTs3PortSaved={syncBridgePort}
            onRepairTs6Pairing={() => void handleRepairTs6Pairing()}
            onAlert={reportAlert}
          />
        )}

        {developerEnabled && page === "developer" && (
          <DeveloperPage
            lyricsEnabled={config.overlays.lyrics.enabled}
            runtime={overlay?.voice ?? null}
            multiServerEnabled={config.overlays.voice.multiServer.enabled}
            mockState={mockState}
            mockBusy={mockBusy}
            onMockPreset={handleMockPreset}
            onMockScript={handleMockScript}
            onMockRandom={handleMockRandom}
            onMockAction={handleMockAction}
            onMockStop={handleMockStop}
            onAlert={reportAlert}
          />
        )}

        {page === "voice" && (
          <VoiceOverlayPage
            config={config}
            overlay={overlay}
            busy={overlayBusy || lyricsModeBusy}
            onSetVisible={handleToggleVisible}
            onSetLocked={handleToggleLocked}
            onResetPosition={handleResetPosition}
            onRecoverTopmost={handleRecoverTopmost}
            onAlert={reportAlert}
            onVoicePatch={(patch: VoiceOverlayConfigPatch) =>
              updateConfigPatch(createVoicePatch(patch))
            }
          />
        )}

        {page === "extensions" && <ExtensionsPage
          config={config.overlays.lyrics}
          onPatch={(lyrics) => updateConfigPatch({ overlays: { lyrics } })}
          beforeAction={flushSettings}
          controls={lyricsControls}
        />}

        <SystemPage lyrics={config.overlays.lyrics} windowHandle={windowHandle} active={page === "system"}
          onUpdateAvailable={setUpdateAvailable}
          developerEnabled={developerEnabled} mockBusy={mockBusy}
          onDeveloperChange={(enabled) => void changeDeveloperMode(enabled)}
          onAlert={reportAlert} modalOpen={modal !== null} />

        {voiceReady ? null : (
          <p className="settings-row-desc" aria-live="polite">
            {t("正在等待语音悬浮窗页面就绪…")}
          </p>
        )}
      </main>
      {notice && (
        <div key={notice.id} className="settings-toast" role="status" aria-atomic="true">
          <CircleCheck size={16} aria-hidden="true" />
          <span>{notice.message}</span>
        </div>
      )}
      {modal}
    </div>
  );
}
