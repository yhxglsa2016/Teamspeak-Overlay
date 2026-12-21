import { t, localize } from "../../i18n";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";

import type { AppConfig, DataSourceMode, PreferredSource } from "../../types/config";
import type { SourceStatus } from "../../types/voice";
import {
  DATA_SOURCE_MODE_OPTIONS,
  PREFERRED_SOURCE_OPTIONS,
  TS6_AUTH_LABELS,
  TS6_REVOKE_GUIDANCE,
  describeActiveSource,
  describeTs6Status,
  validatePorts,
} from "./settingsModel";
import {
  SegmentedControl,
  SettingHelp,
  SettingRow,
  SettingsCard,
  SettingsTabs,
  StatusPill,
} from "./SettingsControls";

import { VoiceConnectionsCard } from "./VoiceConnectionsCard";
import { Ts3BridgeCard } from "./Ts3BridgeCard";

export interface ConnectionsPageProps {
  config: AppConfig;
  windowHandle?: WebviewWindow;
  sourceStatus: SourceStatus | null;
  ts6RepairBusy?: boolean;
  onDataSourceModeChange: (mode: DataSourceMode) => void;
  onPreferredSourceChange: (preferred: PreferredSource) => void;
  onSaveTs6Port: (ts6Port: number) => void;
  onTs3PortSaved: (port: number) => void;
  onRepairTs6Pairing: () => void;
  onAlert: (message: string, tone?: "error" | "warning") => void;
}

export function ConnectionsPage({
  config,
  windowHandle,
  sourceStatus,
  ts6RepairBusy = false,
  onDataSourceModeChange,
  onPreferredSourceChange,
  onSaveTs6Port,
  onTs3PortSaved,
  onRepairTs6Pairing,
  onAlert,
}: ConnectionsPageProps) {
  const [ts6Draft, setTs6Draft] = useState(String(config.dataSource.ts6Port));

  useEffect(() => {
    setTs6Draft(String(config.dataSource.ts6Port));
  }, [config.dataSource.ts6Port]);

  const portValidation = validatePorts(ts6Draft, String(config.dataSource.ts3BridgePort));
  const ts6PortDirty = ts6Draft.trim() !== String(config.dataSource.ts6Port);
  const ts6Paused = config.dataSource.mode === "ts3";
  const ts6Details = describeTs6Status(sourceStatus, ts6RepairBusy, config.dataSource.mode);
  const ts6Pill = ts6Details.pill;
  const activeSource = describeActiveSource(sourceStatus);

  function applyTs6Port() {
    if (!portValidation.ok) onAlert(portValidation.error, "warning");
    else if (ts6PortDirty) onSaveTs6Port(portValidation.ts6Port);
  }

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">{t("连接与数据源")}</h1>
        <p className="settings-page-sub">
          {t("连接 TS6 或 TS3 客户端，以同步频道和成员发言状态。")}
        </p>
      </header>

      <SettingsTabs label={t("连接与数据源")} labels={[t("连接概览"), t("客户端设置")]}>
        {(select) => <>
          <SettingsCard>
            <SettingRow
              title={t("当前使用")}
              description={`${activeSource.label} · ${activeSource.detail}`}
            >
              <StatusPill model={{ label: activeSource.label, tone: activeSource.tone }} />
            </SettingRow>
            <SettingRow
              title={t("客户端选择方式")}
              description={t("选「自动」时同时启用两个客户端。选「仅 TS6」或「仅 TS3」会暂停另一端的连接，断开后不会自动切换。")}
            >
              <SegmentedControl
                ariaLabel={t("客户端选择方式")}
                value={config.dataSource.mode}
                options={DATA_SOURCE_MODE_OPTIONS}
                onChange={onDataSourceModeChange}
              />
            </SettingRow>
            <SettingRow
              title={t("优先使用的客户端")}
              description={t("自动模式下，两个客户端都可用时，优先考虑你最近发言的客户端和当前连接，再按这里的选择决定。")}
            >
              <SegmentedControl
                ariaLabel={t("优先使用的客户端")}
                value={config.dataSource.defaultPreferred}
                options={PREFERRED_SOURCE_OPTIONS}
                onChange={onPreferredSourceChange}
              />
            </SettingRow>
          </SettingsCard>
          {windowHandle && (
            <VoiceConnectionsCard windowHandle={windowHandle} onAlert={onAlert}
              onOpenSetup={() => select(1)} />
          )}
        </>}
        <>
          <div className="settings-access">
            <SettingsCard>
              <div className="settings-card-head">
                <span className="settings-card-title">TS6 Remote Apps</span>
                <StatusPill model={ts6Pill} />
              </div>
              <div className="settings-status-guide" role="status">
                <p className="settings-row-desc">{ts6Details.guidance}</p>
                {ts6Details.lastError && (
                  <button type="button" className="settings-btn"
                    onClick={() => onAlert(ts6Details.lastError ?? "", "warning")}>
                    {t("查看连接诊断")}
                  </button>
                )}
                {ts6Details.repair.showRevokeHint && (
                  <p className="settings-revoke-hint">{t(TS6_REVOKE_GUIDANCE)}</p>
                )}
              </div>
              {!ts6Paused && <>
                <dl className="settings-mock-meta">
                  <div>
                    <dt>{t("服务器")}</dt>
                    <dd>{ts6Details.inServer === null ? "—" : ts6Details.inServer ? t("已加入") : t("未加入")}</dd>
                  </div>
                  <div>
                    <dt>{t("频道同步")}</dt>
                    <dd>{ts6Details.ready === null ? "—" : ts6Details.ready ? t("已完成") : t("未完成")}</dd>
                  </div>
                  <div><dt>{t("已同步连接数")}</dt><dd>{sourceStatus?.ts6.readyConnectionCount ?? "—"}</dd></div>
                  {sourceStatus?.ts6.syncing && <div><dt>{t("同步状态")}</dt><dd>{t("有连接正在同步")}</dd></div>}
                  <div>
                    <dt>{t("授权状态")}</dt>
                    <dd>{sourceStatus ? localize(TS6_AUTH_LABELS[sourceStatus.ts6.authState]) : "—"}</dd>
                  </div>
                </dl>
                <div className="settings-row">
                  <div className="settings-row-text">
                    <div className="settings-row-title">{t("Remote Apps 端口")} <SettingHelp title={t("Remote Apps 端口")}>{t("范围 1024 ~ 65535，不可与 TS3 Bridge 端口相同")}</SettingHelp>
                    </div>
                  </div>
                  <div className="settings-control-cluster">
                    <input
                      className="settings-input settings-input--mono"
                      aria-label={t("TS6 Remote Apps 端口")}
                      inputMode="numeric"
                      value={ts6Draft}
                      onChange={(event) => setTs6Draft(event.currentTarget.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") applyTs6Port();
                      }}
                    />
                    <button
                      type="button"
                      className="settings-btn settings-btn--primary"
                      disabled={!ts6PortDirty}
                      onClick={applyTs6Port}
                    >
                      {t("保存端口")}
                    </button>
                  </div>
                </div>
                <div className="settings-row">
                  <div className="settings-row-text">
                    <div className="settings-row-title">{t("配对与授权")} <SettingHelp title={t("配对与授权")}>{t("重新配对会清除已保存的 TS6 密钥，并请求重新授权。请在 TS6 弹窗中确认。")}</SettingHelp>
                    </div>
                    {ts6Details.repair.disabledReason && <div className="settings-row-desc">{localize(ts6Details.repair.disabledReason)}</div>}
                  </div>
                  <button
                    type="button"
                    className={
                      sourceStatus?.ts6.authState === "rejected"
                        ? "settings-btn settings-btn--primary"
                        : "settings-btn"
                    }
                    disabled={ts6Details.repair.disabled}
                    title={ts6Details.repair.disabledReason ? localize(ts6Details.repair.disabledReason) : undefined}
                    onClick={onRepairTs6Pairing}
                  >
                    {localize(ts6Details.repair.label)}
                  </button>
                </div>
              </>}
            </SettingsCard>

            <Ts3BridgeCard
              mode={config.dataSource.mode}
              sourceStatus={sourceStatus}
              configuredPort={config.dataSource.ts3BridgePort}
              ts6Port={config.dataSource.ts6Port}
              onPortSaved={onTs3PortSaved}
              onAlert={onAlert}
            />
          </div>
        </>
      </SettingsTabs>
    </>
  );
}
