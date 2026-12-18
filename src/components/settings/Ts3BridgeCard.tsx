import { useEffect, useState } from "react";

import type { SourceStatus } from "../../types/voice";
import { SettingsCard, StatusPill } from "./SettingsControls";
import { describeTs3Status, validatePorts } from "./settingsModel";
import { openTs3PluginDirectory, saveTs3BridgePort } from "./ts3BridgeActions";

interface Ts3BridgeCardProps {
  sourceStatus: SourceStatus | null;
  configuredPort: number;
  ts6Port: number;
  onPortSaved: (port: number) => void;
}

export function Ts3BridgeCard({
  sourceStatus,
  configuredPort,
  ts6Port,
  onPortSaved,
}: Ts3BridgeCardProps) {
  const ts3 = sourceStatus?.ts3;
  const currentPort = ts3?.port ?? configuredPort;
  const [draft, setDraft] = useState(String(currentPort));
  const [saving, setSaving] = useState(false);
  const [portError, setPortError] = useState<string | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);

  useEffect(() => setDraft(String(currentPort)), [currentPort]);

  const details = describeTs3Status(sourceStatus);
  const validation = validatePorts(String(ts6Port), draft);
  const canSave = !saving && validation.ok &&
    (validation.ts3Port !== currentPort || Boolean(ts3 && !ts3.serverListening));

  async function save() {
    if (!canSave || !validation.ok) return;
    setSaving(true);
    setPortError(null);
    const result = await saveTs3BridgePort(validation.ts3Port, currentPort);
    setDraft(String(result.port));
    setPortError(result.error);
    if (result.error === null) onPortSaved(result.port);
    setSaving(false);
  }

  return (
    <SettingsCard>
      <div className="settings-card-head">
        <span className="settings-card-title">TS3 自制插件</span>
        <StatusPill model={details.pill} />
      </div>
      <div className="settings-status-guide" role="status">
        <p className="settings-row-desc">{details.guidance}</p>
        {ts3?.lastError && <p className="settings-inline-error" role="alert">{ts3.lastError}</p>}
      </div>
      <dl className="settings-mock-meta">
        <div><dt>插件版本</dt><dd>{ts3?.pluginVersion ?? "—"}</dd></div>
        <div><dt>监听端口</dt><dd>{ts3?.serverListening ? currentPort : "—"}</dd></div>
      </dl>
      <form className="settings-row settings-bridge-port" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <div className="settings-row-text">
          <label className="settings-row-title" htmlFor="ts3-port">TS3 Bridge 端口</label>
          <div className="settings-row-desc">范围 1024 ~ 65535，不能与 TS6 端口相同</div>
        </div>
        <div className="settings-control-cluster">
          <input
            id="ts3-port"
            className={`settings-input settings-input--mono${validation.ok ? "" : " settings-input--invalid"}`}
            inputMode="numeric"
            value={draft}
            disabled={saving}
            aria-invalid={!validation.ok}
            onChange={(event) => { setDraft(event.currentTarget.value); setPortError(null); }}
          />
          <button type="submit" className="settings-btn settings-btn--primary" disabled={!canSave}>
            {saving ? "保存中…" : "保存端口"}
          </button>
        </div>
      </form>
      {(!validation.ok || portError) && (
        <p className="settings-inline-error" role="alert">{validation.ok ? portError : validation.error}</p>
      )}
      <div className="settings-row settings-bridge-port">
        <div className="settings-row-text">
          <div className="settings-row-title">安装插件</div>
          <div className="settings-row-desc">
            双击 <code>ts_overlay_bridge.ts3_plugin</code>。若未关联文件类型，请用 TS3 安装目录中的
            <code>package_inst.exe</code> 打开安装包，然后在 TS3 插件设置中启用。
          </div>
        </div>
        <button type="button" className="settings-btn"
          onClick={async () => setOpenError(await openTs3PluginDirectory())}>
          打开插件目录
        </button>
      </div>
      {openError && <p className="settings-inline-error" role="alert">{openError}</p>}
    </SettingsCard>
  );
}
