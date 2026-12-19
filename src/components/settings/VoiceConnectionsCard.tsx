import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useRef, useState } from "react";

import type { VoiceConnectionsSnapshot, VoiceConnectionStatus } from "../../types/voice";
import { connectionKeyId, ServerLabelRegistry, sourceShortName } from "../../windows/overlays/voice/serverLabels";
import { SettingRow, SettingsCard } from "./SettingsControls";

export function VoiceConnectionsCard({ windowHandle, onAlert }: {
  windowHandle: WebviewWindow;
  onAlert: (message: string, tone?: "error" | "warning") => void;
}) {
  const [snapshot, setSnapshot] = useState<VoiceConnectionsSnapshot | null>(null);
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refreshCount, setRefreshCount] = useState(0);
  const labels = useRef(new ServerLabelRegistry());

  useEffect(() => {
    let disposed = false;
    let request = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const id = ++request;
      try {
        const next = await invoke<VoiceConnectionsSnapshot>("get_voice_connections");
        if (disposed || id !== request) return;
        labels.current.ingest(next.connections);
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
      onAlert(typeof cause === "string" ? cause : "无法更新连接的显示状态，请重试。");
    } finally {
      setRefreshCount((count) => count + 1);
      setBusy(false);
    }
  }

  return (
    <SettingsCard>
      <div className="settings-card-head">
        <div className="settings-card-title">连接管理</div>
      </div>
      <p className="settings-row-desc">隐藏设置仅本次运行有效（重启后恢复）。</p>
      {error ? (
        <SettingRow title="无法读取连接列表">
          <button type="button" className="settings-btn" onClick={() => setRefreshCount((count) => count + 1)}>
            刷新
          </button>
        </SettingRow>
      ) : !snapshot?.connections.length ? (
        <p className="settings-row-desc">{snapshot ? "暂无在线连接" : "正在读取连接…"}</p>
      ) : snapshot.connections.map((connection) => {
        const { key, serverName, hidden, reconnecting, selected, syncState, inServer } = connection;
        const state = reconnecting ? "重连中" : hidden ? "已隐藏" :
          selected ? "正在展示" : !inServer ? "未入服" :
            syncState === "ready" ? "未入选" : "同步中";
        const label = labels.current.labelFor(key) ?? serverName ?? `#${key.connectionId}`;
        return (
          <SettingRow
            key={connectionKeyId(key)}
            title={`${sourceShortName(key.source)} · ${label}`}
            description={state}
          >
            <button type="button" className="settings-btn" disabled={busy}
              aria-label={`${hidden ? "取消隐藏" : "隐藏"} ${label}`}
              onClick={() => void toggle(connection)}>
              {hidden ? "取消隐藏" : "隐藏"}
            </button>
          </SettingRow>
        );
      })}
    </SettingsCard>
  );
}

