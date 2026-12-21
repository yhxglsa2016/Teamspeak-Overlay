import { t } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { ArrowRight } from "lucide-react";
import { useEffect, useState } from "react";

import type { VoiceConnectionsSnapshot, VoiceConnectionStatus } from "../../types/voice";
import { connectionKeyId, resolveServerLabel, sourceShortName } from "../../windows/overlays/voice/serverLabels";
import { SettingHelp, SettingRow, SettingsCard } from "./SettingsControls";

export function VoiceConnectionsCard({ windowHandle, onAlert, onOpenSetup }: {
  onOpenSetup: () => void;
  windowHandle: WebviewWindow;
  onAlert: (message: string, tone?: "error" | "warning") => void;
}) {
  const [snapshot, setSnapshot] = useState<VoiceConnectionsSnapshot | null>(null);
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refreshCount, setRefreshCount] = useState(0);

  useEffect(() => {
    let disposed = false;
    let request = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const id = ++request;
      try {
        const next = await invoke<VoiceConnectionsSnapshot>("get_voice_connections");
        if (disposed || id !== request) return;
        setSnapshot(next);
        setError(false);
      } catch {
        if (!disposed && id === request) setError(true);
      }
    }
    void windowHandle.listen("source://connections-changed", () => void refresh()).then(
      (stop) => {
        if (disposed) return stop();
        unlisten = stop;
        void refresh();
      },
      () => { if (!disposed) setError(true); },
    );
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [windowHandle, refreshCount]);

  async function toggle(connection: VoiceConnectionStatus) {
    setBusy(true);
    try {
      await invoke("set_voice_connection_hidden", { key: connection.key, hidden: !connection.hidden });
    } catch (cause) {
      onAlert(typeof cause === "string" ? cause : t("无法更新连接的显示状态，请重试。"));
    } finally {
      setRefreshCount((count) => count + 1);
      setBusy(false);
    }
  }

  return (
    <SettingsCard>
      <div className="settings-card-head">
        <div className="settings-card-title">{t("已连接会话")} <SettingHelp title={t("已连接会话")}>{t("隐藏后，悬浮窗将不再显示该会话。重启软件后恢复显示。")}</SettingHelp>
        </div>
      </div>
      {error ? (
        <SettingRow title={t("无法读取连接列表")}>
          <button type="button" className="settings-btn" onClick={() => setRefreshCount((count) => count + 1)}>
            {t("刷新")}
          </button>
        </SettingRow>
      ) : !snapshot ? (
        <p className="settings-row-desc">{t("正在读取连接…")}</p>
      ) : snapshot.connections.length === 0 ? (
        <div className="settings-connections-empty">
          <span>{t("暂未连接到客户端，请先检查 TS6 授权或 TS3 插件。")}</span>
          <button type="button" onClick={onOpenSetup}>
            {t("前往客户端设置")} <ArrowRight size={14} aria-hidden="true" />
          </button>
        </div>
      ) : snapshot.connections.map((connection) => {
        const { key, serverName, hidden, reconnecting, selected, syncState, inServer } = connection;
        const state = reconnecting ? t("重连中") : hidden ? t("已隐藏") :
          selected ? t("显示中") : !inServer ? t("未加入服务器") :
            syncState === "ready" ? t("未显示") : t("同步中");
        const label = resolveServerLabel(key, serverName).label;
        return (
          <SettingRow
            key={connectionKeyId(key)}
            title={`${sourceShortName(key.source)} · ${label}`}
            status={state}
          >
            <button type="button" className="settings-btn" disabled={busy}
              aria-label={`${hidden ? t("取消隐藏") : t("隐藏")} ${label}`}
              onClick={() => void toggle(connection)}>
              {hidden ? t("取消隐藏") : t("隐藏")}
            </button>
          </SettingRow>
        );
      })}
    </SettingsCard>
  );
}

