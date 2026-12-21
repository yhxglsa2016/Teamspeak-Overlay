import { OverlayLocation } from "./OverlayLocation";
import { useEffect, useState } from "react";

import { CONFIG_RANGES, type AppConfig, type VoiceOverlayConfigPatch } from "../../types/config";
import type { OverlayStateSnapshot } from "../../types/overlay";
import {
  ACCENT_PRESETS,
  ALIGN_OPTIONS,
  clampActivityFeedDurationSec,
  clampBgOpacity,
  clampMaxVisibleUsers,
  clampScale,
  deriveSharedOverlayStatus,
  normalizeHexColor,
} from "./settingsModel";
import {
  RangeControl,
  SegmentedControl,
  SettingRow,
  SettingsCard,
  SettingsTabs,
  StatusPill,
  ToggleSwitch,
} from "./SettingsControls";

const MULTI_SERVER_LIMITS = [
  ["maxVisibleServers", "最多显示的服务器数", "组"],
  ["maxVisibleUsersPerGroup", "每个服务器最多显示人数", "人"],
  ["maxVisibleUsersTotal", "所有服务器总人数上限", "人"],
] as const;

const SWATCH_CLASS: Record<string, string> = {
  "#22C55E": "settings-swatch--green",
  "#38BDF8": "settings-swatch--sky",
  "#A78BFA": "settings-swatch--violet",
  "#FB7185": "settings-swatch--rose",
  "#FACC15": "settings-swatch--amber",
};

export interface VoiceOverlayPageProps {
  config: AppConfig;
  overlay: OverlayStateSnapshot | null;
  busy: boolean;
  onSetVisible: (visible: boolean) => void;
  onSetLocked: (locked: boolean) => void;
  onResetPosition: () => void;
  onRecoverTopmost: () => void;
  onAlert: (message: string, tone?: "error" | "warning") => void;
  onVoicePatch: (patch: VoiceOverlayConfigPatch) => void;
}

export function VoiceOverlayPage({
  config,
  overlay,
  busy,
  onSetVisible,
  onSetLocked,
  onResetPosition,
  onRecoverTopmost,
  onVoicePatch,
  onAlert,
}: VoiceOverlayPageProps) {
  const voiceConfig = config.overlays.voice;
  const runtime = overlay?.voice ?? null;
  const shared = deriveSharedOverlayStatus(runtime, config);
  const ready = runtime?.ready ?? false;
  const controlsDisabled = busy || !ready;

  const [hexDraft, setHexDraft] = useState(voiceConfig.accentColor);
  const [hexError, setHexError] = useState("");

  useEffect(() => {
    setHexDraft(voiceConfig.accentColor);
    setHexError("");
  }, [voiceConfig.accentColor]);

  function handleHexChange(value: string) {
    setHexDraft(value);
    const normalized = normalizeHexColor(value);
    if (!normalized.ok) {
      setHexError(normalized.error);
      return;
    }
    setHexError("");
    if (normalized.value !== voiceConfig.accentColor) {
      onVoicePatch({ accentColor: normalized.value });
    }
  }

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">语音悬浮窗</h1>
        <p className="settings-page-sub">
          调整悬浮窗位置、显示人数、频道提示和外观。
        </p>
      </header>

      <SettingsTabs label="语音悬浮窗" labels={["布局与人数", "外观与动态"]}>
        <>
          <SettingsCard className="settings-voice-layout">
            <div className="settings-card-head">
              <span className="settings-card-title">显示与位置</span>
              <StatusPill model={shared.status} />
            </div>
            <SettingRow
              title="显示语音悬浮窗"
              description="也可以从系统托盘显示或隐藏悬浮窗。下次启动时会保留此设置。"
            >
              <ToggleSwitch
                checked={shared.userVisible}
                disabled={controlsDisabled}
                onChange={onSetVisible}
                label="显示语音悬浮窗"
              />
            </SettingRow>
            <SettingRow
              title="解锁拖动位置"
              status={config.overlays.lyrics.enabled && config.overlays.lyrics.lockMode === "linked"
                ? "与歌词悬浮窗同步" : undefined}
              description="开启后可拖动悬浮窗。锁定后，鼠标点击会直接作用于下方的窗口。"
            >
              <ToggleSwitch
                checked={!shared.locked}
                disabled={controlsDisabled}
                onChange={(next) => onSetLocked(!next)}
                label="解锁拖动位置"
              />
            </SettingRow>
            <div className="settings-position">
              <OverlayLocation runtime={runtime} />
              <div className="settings-button-grid">
                <button
                  type="button"
                  className="settings-btn"
                  disabled={controlsDisabled}
                  onClick={onResetPosition}
                >
                  重置到主屏左上角
                </button>
                <button
                  type="button"
                  className="settings-btn"
                  disabled={controlsDisabled}
                  onClick={onRecoverTopmost}
                >
                  恢复置顶
                </button>
              </div>
            </div>
          </SettingsCard>
          <SettingsCard className="settings-voice-layout">
            <SettingRow
              title="最大显示人数"
              description="可显示 3～20 人。超出上限时，优先显示正在发言的成员。"
            >
              <RangeControl
                min={3}
                max={20}
                step={1}
                value={voiceConfig.maxVisibleUsers}
                ariaLabel="最大显示人数"
                formatValue={(value) => `${value} 人`}
                onChange={(value) => onVoicePatch({ maxVisibleUsers: clampMaxVisibleUsers(value) })}
              />
            </SettingRow>
            <SettingRow title="同时显示多个服务器" description="在同一个语音悬浮窗中按服务器分组显示。">
              <ToggleSwitch
                checked={voiceConfig.multiServer.enabled}
                onChange={(enabled) => onVoicePatch({ multiServer: { enabled } })}
                label="同时显示多个服务器"
              />
            </SettingRow>
            {voiceConfig.multiServer.enabled && MULTI_SERVER_LIMITS.map(([key, label, unit]) => {
              const { min, max } = CONFIG_RANGES[key];
              return (
                <SettingRow key={key} title={label} description={`范围 ${min}～${max} ${unit}`}>
                  <RangeControl
                    min={min}
                    max={max}
                    step={1}
                    value={voiceConfig.multiServer[key]}
                    ariaLabel={label}
                    formatValue={(value) => `${value} ${unit}`}
                    onChange={(value) => {
                      if (Number.isInteger(value) && value >= min && value <= max) {
                        onVoicePatch({ multiServer: { [key]: value } });
                      }
                    }}
                  />
                </SettingRow>
              );
            })}
          </SettingsCard>
        </>
        <>
          <SettingsCard>
            <div className="settings-card-head">
              <span className="settings-card-title">频道动态</span>
            </div>
            <SettingRow
              title="显示成员进出提示"
              description="成员进入或离开当前频道时短暂提示，最多同时显示 3 条。"
            >
              <ToggleSwitch
                checked={voiceConfig.activityFeedEnabled}
                onChange={(next) => onVoicePatch({ activityFeedEnabled: next })}
                label="显示成员进出提示"
              />
            </SettingRow>
            <SettingRow
              title="提示停留时间"
              description="每条提示显示 2～10 秒。"
            >
              <RangeControl
                min={2}
                max={10}
                step={1}
                value={voiceConfig.activityFeedDurationSec}
                ariaLabel="提示停留时间"
                disabled={!voiceConfig.activityFeedEnabled}
                formatValue={(value) => `${value} s`}
                onChange={(value) =>
                  onVoicePatch({ activityFeedDurationSec: clampActivityFeedDurationSec(value) })
                }
              />
            </SettingRow>
          </SettingsCard>

          <SettingsCard>
            <div className="settings-card-head">
              <span className="settings-card-title">外观与对齐</span>
              <span className="settings-muted-value">{shared.accentColor}</span>
            </div>
            <SettingRow
              title="背景不透明度"
              description="数值越低，背景越透明。默认 58%。"
            >
              <RangeControl
                min={0}
                max={90}
                step={1}
                value={Math.round(voiceConfig.bgOpacity * 100)}
                ariaLabel="背景不透明度"
                formatValue={(value) => `${value}%`}
                onChange={(value) => onVoicePatch({ bgOpacity: clampBgOpacity(value / 100) })}
              />
            </SettingRow>
            <SettingRow
              title="整体缩放"
              description="按比例调整文字、头像和图标大小。默认 100%。"
            >
              <RangeControl
                min={75}
                max={150}
                step={1}
                value={Math.round(voiceConfig.scale * 100)}
                ariaLabel="整体缩放"
                formatValue={(value) => `${value}%`}
                onChange={(value) => onVoicePatch({ scale: clampScale(value / 100) })}
              />
            </SettingRow>
            <SettingRow
              title="内容对齐方式"
              description="悬浮窗靠右放置时，可选右对齐。成员和进出提示会一起调整。"
            >
              <SegmentedControl
                ariaLabel="内容对齐方式"
                value={voiceConfig.align}
                options={ALIGN_OPTIONS}
                onChange={(align) => onVoicePatch({ align })}
              />
            </SettingRow>

            <div className="settings-subsection">
              <div className="settings-subtitle">主题色</div>
              <div className="settings-color-row">
                <div className="settings-swatch-grid">
                  {ACCENT_PRESETS.map((preset) => (
                    <button
                      key={preset.color}
                      type="button"
                      className={`settings-swatch ${SWATCH_CLASS[preset.color] ?? ""}`}
                      aria-label={`主题色 ${preset.label} ${preset.color}`}
                      aria-pressed={voiceConfig.accentColor === preset.color}
                      title={`${preset.label} ${preset.color}`}
                      onClick={() => {
                        setHexError("");
                        onVoicePatch({ accentColor: preset.color });
                      }}
                    />
                  ))}
                </div>
                <div className="settings-hex-field">
                  <label htmlFor="accent-hex-input" className="settings-row-desc">
                    自定义 #RRGGBB
                  </label>
                  <input
                    id="accent-hex-input"
                    className={`settings-input settings-input--mono ${
                      hexError ? "settings-input--invalid" : ""
                    }`}
                    aria-label="自定义主题色（十六进制）"
                    aria-invalid={hexError !== ""}
                    maxLength={7}
                    spellCheck={false}
                    value={hexDraft}
                    onChange={(event) => handleHexChange(event.currentTarget.value)}
                    onBlur={() => {
                      const validation = normalizeHexColor(hexDraft);
                      if (!validation.ok) {
                        onAlert(validation.error, "warning");
                        setHexDraft(voiceConfig.accentColor);
                        setHexError("");
                      }
                    }}
                  />
                </div>
              </div>
            </div>
          </SettingsCard>
        </>
      </SettingsTabs>
    </>
  );
}
