import { useEffect, useState } from "react";

import type { AppConfig, DataSourceMode, PreferredSource } from "../../types/config";
import type { MockAction, MockPreset, MockRuntimeState, MockScriptId } from "../../types/mock";
import type { SourceStatus } from "../../types/voice";
import {
  DATA_SOURCE_MODE_OPTIONS,
  MOCK_MANUAL_ACTIONS,
  MOCK_PRESET_BUTTONS,
  MOCK_SCRIPT_BUTTONS,
  PREFERRED_SOURCE_OPTIONS,
  TS6_REVOKE_GUIDANCE,
  type StatusPillModel,
  describeActiveSource,
  describeMockState,
  describeTs6Status,
  parseOptionalSeed,
  ts3StatusPill,
  validatePorts,
} from "./settingsModel";
import {
  SegmentedControl,
  SettingRow,
  SettingsCard,
  StatusPill,
} from "./SettingsControls";

const LOADING_PILL: StatusPillModel = { label: "读取中", tone: "off" };

export interface ConnectionsPageProps {
  config: AppConfig;
  sourceStatus: SourceStatus | null;
  mockState: MockRuntimeState | null;
  mockBusy: boolean;
  ts6RepairBusy?: boolean;
  onDataSourceModeChange: (mode: DataSourceMode) => void;
  onPreferredSourceChange: (preferred: PreferredSource) => void;
  onSavePorts: (ts6Port: number, ts3Port: number) => void;
  onRepairTs6Pairing: () => void;
  onMockPreset: (preset: MockPreset) => void;
  onMockScript: (script: MockScriptId) => void;
  onMockRandom: (seed: number | null) => void;
  onMockAction: (action: MockAction) => void;
  onMockStop: () => void;
}

export function ConnectionsPage({
  config,
  sourceStatus,
  mockState,
  mockBusy,
  ts6RepairBusy = false,
  onDataSourceModeChange,
  onPreferredSourceChange,
  onSavePorts,
  onRepairTs6Pairing,
  onMockPreset,
  onMockScript,
  onMockRandom,
  onMockAction,
  onMockStop,
}: ConnectionsPageProps) {
  const [ts6Draft, setTs6Draft] = useState(String(config.dataSource.ts6Port));
  const [ts3Draft, setTs3Draft] = useState(String(config.dataSource.ts3BridgePort));
  const [seedDraft, setSeedDraft] = useState("");
  const [seedError, setSeedError] = useState("");

  useEffect(() => {
    setTs6Draft(String(config.dataSource.ts6Port));
  }, [config.dataSource.ts6Port]);

  useEffect(() => {
    setTs3Draft(String(config.dataSource.ts3BridgePort));
  }, [config.dataSource.ts3BridgePort]);

  const portValidation = validatePorts(ts6Draft, ts3Draft);
  const portsDirty =
    portValidation.ok &&
    (portValidation.ts6Port !== config.dataSource.ts6Port ||
      portValidation.ts3Port !== config.dataSource.ts3BridgePort);

  const ts6Details = describeTs6Status(sourceStatus, ts6RepairBusy);
  const ts6Pill = ts6Details.pill;
  const ts3Pill = sourceStatus ? ts3StatusPill(sourceStatus) : LOADING_PILL;
  const activeSource = describeActiveSource(sourceStatus);
  const mockSummary = describeMockState(mockState);
  const mockEnabled = mockState?.enabled ?? false;

  function applyPorts() {
    if (!portValidation.ok) return;
    onSavePorts(portValidation.ts6Port, portValidation.ts3Port);
  }

  function startRandom() {
    const parsed = parseOptionalSeed(seedDraft);
    if (!parsed.ok) {
      setSeedError(parsed.error);
      return;
    }
    setSeedError("");
    onMockRandom(parsed.value);
  }

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">连接与数据源</h1>
        <p className="settings-page-sub">
          实时接入 TS6 官方 Remote Apps 通道并统一仲裁；未连接 TeamSpeak 时可使用内置 Mock 离线预览
        </p>
      </header>

      <SettingsCard>
        <SettingRow
          title="当前活动数据源"
          description={`${activeSource.label} · ${activeSource.detail}`}
        >
          <StatusPill model={{ label: activeSource.label, tone: activeSource.tone }} />
        </SettingRow>
        <SettingRow
          title="数据源切换模式"
          description="自动模式在已就绪数据源间按优先级仲裁；手动模式仅展示所选数据源，未就绪时显示空状态且不会静默回退。"
        >
          <SegmentedControl
            ariaLabel="数据源切换模式"
            value={config.dataSource.mode}
            options={DATA_SOURCE_MODE_OPTIONS}
            onChange={onDataSourceModeChange}
          />
        </SettingRow>
        <SettingRow
          title="默认优先源"
          description="自动模式两端同时就绪且无自身发言计时时的默认优先选择。"
        >
          <SegmentedControl
            ariaLabel="默认优先源"
            value={config.dataSource.defaultPreferred}
            options={PREFERRED_SOURCE_OPTIONS}
            onChange={onPreferredSourceChange}
          />
        </SettingRow>
      </SettingsCard>

      <div className="settings-grid-2">
        <SettingsCard>
          <div className="settings-card-head">
            <span className="settings-card-title">TS6 官方通道</span>
            <StatusPill model={ts6Pill} />
          </div>
          <div className="settings-status-guide" role="status">
            <p className="settings-row-desc">{ts6Details.guidance}</p>
            {ts6Details.repair.showRevokeHint && (
              <p className="settings-revoke-hint">{TS6_REVOKE_GUIDANCE}</p>
            )}
            {ts6Details.lastError && (
              <p className="settings-inline-error" role="alert">
                脱敏诊断：{ts6Details.lastError}
              </p>
            )}
          </div>
          <dl className="settings-mock-meta">
            <div>
              <dt>在服状态</dt>
              <dd>{ts6Details.inServer === null ? "—" : ts6Details.inServer ? "在服" : "未入服"}</dd>
            </div>
            <div>
              <dt>同步就绪</dt>
              <dd>{ts6Details.ready === null ? "—" : ts6Details.ready ? "就绪" : "未就绪"}</dd>
            </div>
            <div>
              <dt>授权状态</dt>
              <dd>{sourceStatus ? sourceStatus.ts6.authState : "—"}</dd>
            </div>
          </dl>
          <div className="settings-row">
            <div className="settings-row-text">
              <div className="settings-row-title">Remote Apps 端口</div>
              <div className="settings-row-desc">范围 1024 ~ 65535，不可与 TS3 Bridge 端口相同</div>
            </div>
            <input
              className="settings-input settings-input--mono"
              aria-label="TS6 Remote Apps 端口"
              inputMode="numeric"
              value={ts6Draft}
              onChange={(event) => setTs6Draft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") applyPorts();
              }}
            />
          </div>
          <div className="settings-row">
            <div className="settings-row-text">
              <div className="settings-row-title">配对与授权</div>
              <div className="settings-row-desc">
                {ts6Details.repair.disabledReason ??
                  "清除本地 DPAPI 密钥并立即重新发起授权；授权成功后也可随时重新配对。"}
              </div>
            </div>
            <button
              type="button"
              className={
                sourceStatus?.ts6.authState === "rejected"
                  ? "settings-btn settings-btn--primary"
                  : "settings-btn"
              }
              disabled={ts6Details.repair.disabled}
              title={ts6Details.repair.disabledReason ?? undefined}
              onClick={onRepairTs6Pairing}
            >
              {ts6Details.repair.label}
            </button>
          </div>
        </SettingsCard>

        <SettingsCard>
          <div className="settings-card-head">
            <span className="settings-card-title">TS3 自制插件</span>
            <StatusPill model={ts3Pill} />
          </div>
          <div className="settings-row">
            <div className="settings-row-text">
              <div className="settings-row-title">本地 Bridge 端口</div>
              <div className="settings-row-desc">范围 1024 ~ 65535，不可与 TS6 端口相同</div>
            </div>
            <input
              className="settings-input settings-input--mono"
              aria-label="TS3 Bridge 端口"
              inputMode="numeric"
              value={ts3Draft}
              onChange={(event) => setTs3Draft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") applyPorts();
              }}
            />
          </div>
          <div className="settings-row">
            <div className="settings-row-text">
              <div className="settings-row-title">接入计划</div>
              <div className="settings-row-desc">
                TS3 插件与可信 TCP Bridge 将在 M3 接入，当前未接入真实 TS3 数据源。
              </div>
            </div>
            <StatusPill model={{ label: "M3 接入", tone: "wait" }} />
          </div>
        </SettingsCard>
      </div>

      <div className="settings-port-row">
        <p
          className={portValidation.ok ? "settings-row-desc" : "settings-inline-error"}
          role={portValidation.ok ? undefined : "alert"}
        >
          {portValidation.ok
            ? "端口范围 1024 ~ 65535，TS6 与 TS3 Bridge 端口不可相同；修改后需保存生效。"
            : portValidation.error}
        </p>
        <button
          type="button"
          className="settings-btn settings-btn--primary"
          disabled={!portValidation.ok || !portsDirty}
          onClick={applyPorts}
        >
          保存端口
        </button>
      </div>

      <SettingsCard className="settings-mock-card">
        <div className="settings-card-head">
          <div>
            <div className="settings-card-title">内置模拟预览 (Mock)</div>
            <div className="settings-row-desc">
              未开启 TeamSpeak 时，可一键模拟频道发言、成员状态与进出动态以调试悬浮窗样式
            </div>
          </div>
          <StatusPill model={mockSummary.badge} />
        </div>

        <dl className="settings-mock-meta">
          <div>
            <dt>当前模式</dt>
            <dd>{mockSummary.modeLabel}</dd>
          </div>
          <div>
            <dt>当前预设</dt>
            <dd>{mockSummary.presetLabel}</dd>
          </div>
          <div>
            <dt>当前剧本</dt>
            <dd>{mockSummary.scriptLabel}</dd>
          </div>
          <div>
            <dt>sessionId</dt>
            <dd>{mockSummary.sessionLabel}</dd>
          </div>
        </dl>

        <div className="settings-subsection">
          <div className="settings-subtitle">快捷预设</div>
          <div className="settings-button-grid">
            {MOCK_PRESET_BUTTONS.map((item) => (
              <button
                key={item.preset}
                type="button"
                className="settings-btn"
                disabled={mockBusy}
                onClick={() => onMockPreset(item.preset)}
              >
                {item.label}
              </button>
            ))}
            <button
              type="button"
              className="settings-btn"
              disabled={mockBusy}
              onClick={onMockStop}
            >
              停止并清空 Mock
            </button>
          </div>
        </div>

        <div className="settings-subsection">
          <div className="settings-subtitle">固定测试剧本</div>
          <div className="settings-button-grid">
            {MOCK_SCRIPT_BUTTONS.map((item) => (
              <button
                key={item.id}
                type="button"
                className="settings-btn"
                disabled={mockBusy}
                onClick={() => onMockScript(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>
          <div className="settings-random-row">
            <input
              className="settings-input settings-input--mono"
              aria-label="可控随机模拟种子"
              placeholder="可选随机种子 (seed)"
              value={seedDraft}
              onChange={(event) => setSeedDraft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") startRandom();
              }}
            />
            <button
              type="button"
              className="settings-btn"
              disabled={mockBusy}
              onClick={startRandom}
            >
              可控随机模拟
            </button>
          </div>
          {seedError && (
            <p className="settings-inline-error" role="alert">
              {seedError}
            </p>
          )}
        </div>

        <div className="settings-subsection">
          <div className="settings-subtitle">
            手动单步触发{mockEnabled ? "" : "（需先加载预设或运行剧本）"}
          </div>
          <div className="settings-button-grid">
            {MOCK_MANUAL_ACTIONS.map((item) => (
              <button
                key={item.label}
                type="button"
                className="settings-btn"
                disabled={
                  mockBusy ||
                  (item.action.type !== "reset" && !mockEnabled)
                }
                onClick={() => onMockAction(item.action)}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>
      </SettingsCard>
    </>
  );
}
