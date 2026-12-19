import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { AudioLines, Cable, Layers, SlidersHorizontal } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { ConnectionsPage } from "../../components/settings/ConnectionsPage";
import { ExtensionsPage } from "../../components/settings/ExtensionsPage";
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
import { ToggleSwitch } from "../../components/settings/SettingsControls";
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

type SettingsPage = "connections" | "voice" | "extensions" | "system";

const NAV_ITEMS: readonly { id: SettingsPage; label: string; Icon: typeof Cable }[] = [
  { id: "connections", label: "连接与数据源", Icon: Cable },
  { id: "voice", label: "语音悬浮窗", Icon: AudioLines },
  { id: "extensions", label: "扩展悬浮窗", Icon: Layers },
  { id: "system", label: "通用与系统", Icon: SlidersHorizontal },
];

function describeError(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message;
  return "操作失败，请稍后重试";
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
  const [page, setPage] = useState<SettingsPage>("connections");
  const [mockBusy, setMockBusy] = useState(false);
  const [ts6RepairBusy, setTs6RepairBusy] = useState(false);
  const [overlayBusy, setOverlayBusy] = useState(false);
  const [alerts, setAlerts] = useState<{ message: string; tone: "error" | "warning" }[]>([]);
  const [closePrompt, setClosePrompt] = useState(false);
  const [closeBusy, setCloseBusy] = useState(false);
  const closePending = useRef(false);
  const [notice, setNotice] = useState("");
  const [exiting, setExiting] = useState(false);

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
        applyConfig(await invoke<AppConfig>("get_config"));
        reportAlert(describeError(cause));
      } catch (refreshCause) {
        reportAlert(describeError(cause) + "\n刷新配置失败：" + describeError(refreshCause));
      }
    }
  }

  function updateConfigPatch(patch: AppConfigPatch) {
    const current = configRef.current;
    if (!current) return;
    applyConfig(applyConfigPatch(current, patch));
    patchSchedulerRef.current?.enqueue(patch);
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

  async function runOverlayAction(
    command: string,
    args: Record<string, unknown> | undefined,
    okText?: string,
  ) {
    setOverlayBusy(true);
    setNotice("");
    try {
      const snapshot = await invoke<OverlayStateSnapshot>(command, args);
      overlayRef.current = snapshot;
      setOverlay(snapshot);
      syncLocalConfigFromOverlay(snapshot.voice);
      if (okText) setNotice(okText);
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
      visible ? "语音悬浮窗已显示" : "语音悬浮窗已隐藏",
    );
  }

  function handleToggleLocked(locked: boolean) {
    void runOverlayAction(
      "set_voice_overlay_locked",
      { locked },
      locked ? "已切换为锁定穿透" : "已解锁编辑模式，可拖动悬浮窗位置",
    );
  }

  function handleResetPosition() {
    void runOverlayAction(
      "reset_voice_overlay_position",
      undefined,
      "已重置位置至主屏安全位置 (24, 24)",
    );
  }

  function handleRecoverTopmost() {
    void runOverlayAction(
      "recover_voice_overlay_topmost",
      undefined,
      "已执行事件驱动置顶恢复",
    );
  }

  async function runMockCommand(command: string, args?: Record<string, unknown>) {
    setMockBusy(true);
    setNotice("");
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
    } catch (cause) {
      reportAlert(describeError(cause));
    } finally {
      setMockBusy(false);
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
    setNotice("");
    try {
      await invoke("repair_ts6_pairing");
      setNotice("已清除本地密钥并重新发起连接，请在 TS6 客户端确认授权");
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

  const ts3Error = sourceStatus?.ts3.lastError;
  const ts6State = sourceStatus?.ts6.authState;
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
        <aside className="settings-sidebar" aria-label="设置导航">
          <div className="settings-brand">
            <span className="settings-brand-mark">
              <AudioLines size={15} strokeWidth={2} aria-hidden="true" />
            </span>
            <span>TeamSpeak Overlay</span>
          </div>
        </aside>
        <main className="settings-content">
          <p className="settings-row-desc">正在加载配置…</p>
        </main>
        {modal}
      </div>
    );
  }

  const navBadges = deriveNavBadges(sourceStatus, mockState, overlay?.voice ?? null, config?.overlays.lyrics.enabled);
  const shared = deriveSharedOverlayStatus(overlay?.voice ?? null, config);
  const quickDisabled = overlayBusy || !(overlay?.voice.ready ?? false);
  const voiceReady = overlay?.voice.ready ?? false;

  return (
    <div className="settings-root" inert={exiting}>
      <aside className="settings-sidebar" aria-label="设置导航">
        <div className="settings-brand">
          <span className="settings-brand-mark">
            <AudioLines size={15} strokeWidth={2} aria-hidden="true" />
          </span>
          <span>TeamSpeak Overlay</span>
        </div>

        <nav className="settings-nav" aria-label="设置页面">
          {NAV_ITEMS.map(({ id, label, Icon }) => (
            <button
              key={id}
              type="button"
              className="settings-nav-item"
              aria-current={page === id ? "page" : undefined}
              onClick={() => setPage(id)}
            >
              <Icon size={16} strokeWidth={2} aria-hidden="true" />
              <span className="settings-nav-label">{label}</span>
              {id !== "system" && (
                <span className={`settings-nav-badge settings-nav-badge--${navBadges[id].tone}`}>
                  {navBadges[id].label}
                </span>
              )}
            </button>
          ))}
        </nav>

        <div className="settings-quick-card" aria-label="快捷控制">
          <div className="settings-quick-title">快捷控制</div>
          <div className="settings-quick-row">
            <span>语音悬浮窗显隐</span>
            <ToggleSwitch
              checked={shared.userVisible}
              disabled={quickDisabled}
              onChange={handleToggleVisible}
              label="语音悬浮窗显隐"
            />
          </div>
          <div className="settings-quick-row">
            <span>解锁拖动位置</span>
            <ToggleSwitch
              checked={!shared.locked}
              disabled={quickDisabled}
              onChange={(next) => handleToggleLocked(!next)}
              label="解锁拖动位置"
            />
          </div>
        </div>
      </aside>

      <main className="settings-content">
        {notice && (
          <div className="settings-banner settings-banner--ok" role="status">
            {notice}
          </div>
        )}

        {legacyPluginNotice === "shown" && (
          <div className="settings-banner settings-status-guide">
            <p className="settings-row-desc" role="status">已连接旧版 TS3 插件（协议 v1）。请升级桥接插件以启用 TS3 多服务器支持。TS6 多服可继续使用。</p>
            <button type="button" className="settings-btn" onClick={() => setLegacyPluginNotice("dismissed")}>
              关闭升级提示
            </button>
          </div>
        )}
        {page === "connections" && (
          <ConnectionsPage
            config={config}
            windowHandle={windowHandle}
            sourceStatus={sourceStatus}
            mockState={mockState}
            mockBusy={mockBusy}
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
            busy={overlayBusy}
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
          beforeAction={async () => {
            patchSchedulerRef.current?.flush();
            await patchSchedulerRef.current?.whenIdle();
          }}
          onVisibilityChanged={(visible) => {
            const current = configRef.current;
            if (current) applyConfig({
              ...current,
              overlays: { ...current.overlays, lyrics: { ...current.overlays.lyrics, visible } },
            });
          }}
        />}

        <SystemPage windowHandle={windowHandle} active={page === "system"}
          onAlert={reportAlert} modalOpen={modal !== null} />

        {voiceReady ? null : (
          <p className="settings-row-desc" aria-live="polite">
            正在等待语音悬浮窗页面就绪…
          </p>
        )}
      </main>
      {modal}
    </div>
  );
}
