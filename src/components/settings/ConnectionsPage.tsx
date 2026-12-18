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
  type StatusPillModel,
  describeMockState,
  parseOptionalSeed,
  ts3StatusPill,
  ts6StatusPill,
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
  onDataSourceModeChange: (mode: DataSourceMode) => void;
  onPreferredSourceChange: (preferred: PreferredSource) => void;
  onSavePorts: (ts6Port: number, ts3Port: number) => void;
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
  onDataSourceModeChange,
  onPreferredSourceChange,
  onSavePorts,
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

  const ts6Pill = sourceStatus ? ts6StatusPill(sourceStatus) : LOADING_PILL;
  const ts3Pill = sourceStatus ? ts3StatusPill(sourceStatus) : LOADING_PILL;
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
          自动识别 TS6 官方通道与 TS3 自制插件，谁连入语音频道即自动接管；M1 阶段仅内置 Mock 离线预览可用
        </p>
      </header>

      <SettingsCard>
        <SettingRow
          title="数据源切换模式"
          description="自动模式下优先显示正在发言或已连入服务器的客户端；真实数据源仲裁将在 M2 / M3 接入。"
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
          description="自动模式两端同时满足条件时的默认优先选择。"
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
              <div className="settings-row-title">接入计划</div>
              <div className="settings-row-desc">
                TS6 Remote Apps 将在 M2 接入（认证、配对与事件解析），当前未连接。
              </div>
            </div>
            <StatusPill model={{ label: "M2 接入", tone: "wait" }} />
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
                TS3 插件与可信 TCP Bridge 将在 M3 接入，当前未连接。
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
