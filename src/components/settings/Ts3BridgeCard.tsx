import { ConnectionDetails } from "./SettingsDialog";
import { t } from "../../i18n";
import { useEffect, useState } from "react";

import type { SourceStatus } from "../../types/voice";
import { SettingHelp, SettingsCard, StatusPill } from "./SettingsControls";
import { describeTs3Status, validatePorts } from "./settingsModel";
import { openTs3PluginDirectory, saveTs3BridgePort } from "./ts3BridgeActions";

interface Ts3BridgeCardProps {
  mode: SourceStatus["mode"];
  sourceStatus: SourceStatus | null;
  configuredPort: number;
  ts6Port: number;
  onPortSaved: (port: number) => void;
  onAlert: (message: string, tone?: "error" | "warning") => void;
}

export function Ts3BridgeCard({
  mode,
  sourceStatus,
  configuredPort,
  ts6Port,
  onPortSaved,
  onAlert,
}: Ts3BridgeCardProps) {
  const ts3 = sourceStatus?.ts3;
  const currentPort = ts3?.port ?? configuredPort;
  const [draft, setDraft] = useState(String(currentPort));
  const [saving, setSaving] = useState(false);
  useEffect(() => setDraft(String(currentPort)), [currentPort]);

  const details = describeTs3Status(sourceStatus, mode);
  const validation = validatePorts(String(ts6Port), draft);
  const canSave = mode !== "ts6" && !saving &&
    (draft.trim() !== String(currentPort) || Boolean(ts3 && !ts3.serverListening));

  async function save() {
    if (!canSave) return;
    if (!validation.ok) {
      onAlert(validation.error, "warning");
      return;
    }
    setSaving(true);
    const result = await saveTs3BridgePort(validation.ts3Port, currentPort);
    setDraft(String(result.port));
    if (result.error) onAlert(result.error);
    else onPortSaved(result.port);
    setSaving(false);
  }

  return (
    <SettingsCard>
      <div className="settings-card-head">
        <span className="settings-card-title">{t("TS3 桥接插件")}</span>
        <StatusPill model={details.pill} />
      </div>
      <div className="connection-guide">
        <p className="settings-row-desc" role="status">{details.guidance}</p>
        {mode !== "ts6" && (
          <ConnectionDetails client="TS3" guidance={details.guidance} error={ts3?.lastError}>
            <div><dt>{t("插件版本")}</dt><dd>{ts3?.pluginVersion ?? "—"}</dd></div>
            <div><dt>{t("Bridge 协议版本")}</dt><dd>{ts3?.bridgeProtocolVersion ?? "—"}</dd></div>
            <div><dt>{t("已同步连接数")}</dt><dd>{ts3?.readyConnectionCount ?? "—"}</dd></div>
            {ts3?.syncing && <div><dt>{t("同步状态")}</dt><dd>{t("有连接正在同步")}</dd></div>}
            <div><dt>{t("监听端口")}</dt><dd>{ts3?.serverListening ? currentPort : "—"}</dd></div>
          </ConnectionDetails>
        )}
      </div>
      {mode !== "ts6" && <>
        <form className="settings-row" onSubmit={(event) => { event.preventDefault(); void save(); }}>
          <div className="settings-row-text">
            <label className="settings-row-title" htmlFor="ts3-port">{t("TS3 Bridge 端口")}</label>
            <SettingHelp title={t("TS3 Bridge 端口")}>{t("范围 1024 ~ 65535，不能与 TS6 端口相同")}</SettingHelp>
          </div>
          <div className="settings-control-cluster">
            <input
              id="ts3-port"
              className={`settings-input settings-input--mono${validation.ok ? "" : " settings-input--invalid"}`}
              inputMode="numeric"
              value={draft}
              disabled={saving}
              aria-invalid={!validation.ok}
              onChange={(event) => setDraft(event.currentTarget.value)}
            />
            <button type="submit" className="settings-btn settings-btn--primary" disabled={!canSave}>
              {saving ? t("保存中…") : t("保存端口")}
            </button>
          </div>
        </form>
      </>}
      <div className="settings-row">
        <div className="settings-row-text">
          <div className="settings-row-title">{t("安装插件")} <SettingHelp title={t("安装插件")}>
            {t("双击")} <code>ts_overlay_bridge.ts3_plugin</code>{t("。若未关联文件类型，请用 TS3 安装目录中的")} <code>package_inst.exe</code> {t("打开安装包，然后在 TS3 插件设置中启用。")}
          </SettingHelp>
          </div>
        </div>
        <button type="button" className="settings-btn"
          onClick={async () => {
            const error = await openTs3PluginDirectory();
            if (error) onAlert(error);
          }}>
          {t("打开插件目录")}
        </button>
      </div>
    </SettingsCard>
  );
}
