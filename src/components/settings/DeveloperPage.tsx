import { t, localize } from "../../i18n";
import type { VoiceOverlayRuntimeState } from "../../types/overlay";
import { useEffect, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { subscribeLyricsStatus, type LyricsStatus } from "./lyricsSettings";
import { lyricsCoordinates, useOverlayScreens } from "./OverlayLocation";
import type { MockAction, MockPreset, MockRuntimeState, MockScriptId } from "../../types/mock";
import {
  MOCK_MANUAL_ACTIONS,
  MOCK_PRESET_BUTTONS,
  MOCK_SCRIPT_BUTTONS,
  describeMockState,
  parseOptionalSeed,
} from "./settingsModel";
import { SettingHelp, SettingsCard, StatusPill } from "./SettingsControls";

interface DeveloperPageProps {
  runtime: VoiceOverlayRuntimeState | null;
  lyricsEnabled: boolean;
  multiServerEnabled: boolean;
  mockState: MockRuntimeState | null;
  mockBusy: boolean;
  onMockPreset: (preset: MockPreset) => void;
  onMockScript: (script: MockScriptId) => void;
  onMockRandom: (seed: number | null) => void;
  onMockAction: (action: MockAction) => void;
  onMockStop: () => void;
  onAlert: (message: string, tone?: "error" | "warning") => void;
}

export function DeveloperPage({
  runtime,
  lyricsEnabled,
  multiServerEnabled,
  mockState,
  mockBusy,
  onMockPreset,
  onMockScript,
  onMockRandom,
  onMockAction,
  onMockStop,
  onAlert,
}: DeveloperPageProps) {
  const [seedDraft, setSeedDraft] = useState("");
  const mockSummary = describeMockState(mockState);
  const mockEnabled = mockState?.enabled ?? false;
  const multiMockActive = mockState?.activeScript?.startsWith("m") ?? false;

  function startRandom() {
    const parsed = parseOptionalSeed(seedDraft);
    if (!parsed.ok) {
      onAlert(parsed.error, "warning");
      return;
    }
    onMockRandom(parsed.value);
  }

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">{t("开发者与调试")}</h1>
        <p className="settings-page-sub">{t("模拟期间，语音悬浮窗显示测试数据。停止模拟后恢复真实数据源。")}</p>
      </header>
      <SettingsCard className="settings-mock-card">
        <div className="settings-card-head">
          <div>
            <div className="settings-card-title">{t("内置模拟预览 (Mock)")} <SettingHelp title={t("内置模拟预览")}>{t("未开启 TeamSpeak 时，可一键模拟频道发言、成员状态与进出动态以调试悬浮窗样式。")}</SettingHelp>
            </div>
          </div>
          <StatusPill model={mockSummary.badge} />
        </div>

        <dl className="settings-mock-meta">
          <div>
            <dt>{t("当前模式")}</dt>
            <dd>{mockSummary.modeLabel}</dd>
          </div>
          <div>
            <dt>{t("当前预设")}</dt>
            <dd>{mockSummary.presetLabel}</dd>
          </div>
          <div>
            <dt>{t("当前剧本")}</dt>
            <dd>{localize(mockSummary.scriptLabel)}</dd>
          </div>
          <div>
            <dt>sessionId</dt>
            <dd>{mockSummary.sessionLabel}</dd>
          </div>
        </dl>

        <div className="settings-subsection">
          <div className="settings-subtitle">{t("快捷预设")}</div>
          <div className="settings-button-grid">
            {MOCK_PRESET_BUTTONS.map((item) => (
              <button
                key={item.preset}
                type="button"
                className="settings-btn"
                disabled={mockBusy}
                onClick={() => onMockPreset(item.preset)}
              >
                {localize(item.label)}
              </button>
            ))}
            <button
              type="button"
              className="settings-btn"
              disabled={mockBusy}
              onClick={onMockStop}
            >
              {t("停止并清空 Mock")}
            </button>
          </div>
        </div>

        <div className="settings-subsection">
          <div className="settings-subtitle">{t("固定测试剧本")}</div>
          <div className="settings-button-grid">
            {MOCK_SCRIPT_BUTTONS.map((item) => (
              <button
                key={item.id}
                type="button"
                className="settings-btn"
                disabled={mockBusy}
                onClick={() => onMockScript(item.id)}
              >
                {localize(item.label)}
              </button>
            ))}
          </div>
          <div className="settings-subtitle">{t("多服固定剧本")}</div>
          <p className="settings-row-desc">{t("请先在「语音悬浮窗」中开启「同时显示多个服务器」。模拟期间使用预设的人数和服务器数量。")}</p>
          <div className="settings-button-grid">
            {mockState?.scripts.filter(({ id }) => id.startsWith("m")).map((script) => (
              <button key={script.id} type="button" className="settings-btn" title={localize(script.description)}
                disabled={mockBusy || !multiServerEnabled}
                onClick={() => onMockScript(script.id)}>
                {localize(script.name)}
              </button>
            ))}
          </div>
          <div className="settings-random-row">
            <input
              className="settings-input settings-input--mono"
              aria-label={t("可控随机模拟种子")}
              placeholder={t("可选随机种子 (seed)")}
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
              {t("可控随机模拟")}
            </button>
          </div>
        </div>

        <div className="settings-subsection">
          <div className="settings-subtitle">
            {t("手动单步触发")}{mockEnabled ? "" : t("（需先加载预设或运行剧本）")}
          </div>
          <div className="settings-button-grid">
            {MOCK_MANUAL_ACTIONS.map((item) => (
              <button
                key={item.label}
                type="button"
                className="settings-btn"
                disabled={
                  mockBusy ||
                  (item.action.type !== "reset" && (!mockEnabled || multiMockActive))
                }
                onClick={() => onMockAction(item.action)}
              >
                {localize(item.label)}
              </button>
            ))}
          </div>
        </div>
      </SettingsCard>
      {runtime && (
        <SettingsCard>
          <div className="settings-card-title">{t("语音悬浮窗位置")}</div>
          <PositionGrid runtime={runtime} coordinates={runtime} voice />
        </SettingsCard>
      )}
      <SettingsCard>
        <div className="settings-card-title">{t("歌词悬浮窗位置")}</div>
        {lyricsEnabled ? <LyricsPosition /> : <p className="settings-row-desc">{t("歌词悬浮窗未启用")}</p>}
      </SettingsCard>
    </>
  );
}

function LyricsPosition() {
  const [status, setStatus] = useState<LyricsStatus | null>();
  useEffect(() => subscribeLyricsStatus(getCurrentWebviewWindow(), setStatus, () => setStatus(null)), []);
  const location = status?.location;
  const screens = useOverlayScreens(location ?? null);
  if (!location?.ready) {
    return <p className="settings-row-desc">
      {status === null ? t("读取歌词悬浮窗位置失败") : t("等待歌词悬浮窗就绪…")}
    </p>;
  }
  return <PositionGrid runtime={location} coordinates={lyricsCoordinates(location, screens)} />;
}

function PositionGrid({ runtime, coordinates, voice = false }: {
  runtime: Pick<VoiceOverlayRuntimeState, "physicalX" | "physicalY" | "width" | "height" | "dpi">;
  coordinates: (Pick<VoiceOverlayRuntimeState, "monitorId" | "logicalX" | "logicalY"> & {
    fellBackToPrimary?: boolean;
  }) | null;
  voice?: boolean;
}) {
  return (
    <dl className="settings-info-grid">
      <div>
        <dt>{t("所属显示器")}</dt>
        <dd>
          {coordinates?.monitorId ?? (voice ? t("默认主屏") : "—")}
          {coordinates?.fellBackToPrimary ? " " + t("· 已回退主屏") : ""}
        </dd>
      </div>
      <div>
        <dt>{voice ? t("内容锚点（逻辑）") : t("窗口左上角（逻辑）")}</dt>
        <dd>{coordinates ? `(${coordinates.logicalX}, ${coordinates.logicalY})` : "—"}</dd>
      </div>
      <div>
        <dt>{t("窗口位置 / 尺寸（像素）")}</dt>
        <dd>({runtime.physicalX}, {runtime.physicalY}) · {runtime.width}×{runtime.height}</dd>
      </div>
      <div>
        <dt>DPI</dt>
        <dd>{runtime.dpi} DPI</dd>
      </div>
    </dl>
  );
}
