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
  StatusPill,
  ToggleSwitch,
} from "./SettingsControls";

const MULTI_SERVER_LIMITS = [
  ["maxVisibleServers", "最多显示服务器", "组"],
  ["maxVisibleUsersPerGroup", "每组最多显示人数", "人"],
  ["maxVisibleUsersTotal", "全局最多显示人数", "人"],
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
          独立控制语音悬浮窗的显隐、锁定、位置、席位上限、进出动态条与外观样式
        </p>
      </header>

      <SettingsCard>
        <div className="settings-card-head">
          <div className="settings-card-title">多服务器同屏展示</div>
        </div>
        <SettingRow title="多服务器同屏展示" description="在同一个语音悬浮窗中按服务器分组显示。">
          <ToggleSwitch
            checked={voiceConfig.multiServer.enabled}
            onChange={(enabled) => onVoicePatch({ multiServer: { enabled } })}
            label="多服务器同屏展示"
          />
        </SettingRow>
        {MULTI_SERVER_LIMITS.map(([key, label, unit]) => {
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
      <SettingsCard>
        <div className="settings-card-head">
          <span className="settings-card-title">快捷控制与实时状态</span>
          <StatusPill model={shared.status} />
        </div>
        <SettingRow
          title="显示语音悬浮窗"
          description="与系统托盘「显示 / 隐藏 语音悬浮窗」共享同一运行状态，修改会持久化到配置。"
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
          description="关闭锁定穿透进入编辑模式，可拖动悬浮窗；锁定穿透时不抢焦点且不拦截鼠标。"
        >
          <ToggleSwitch
            checked={!shared.locked}
            disabled={controlsDisabled}
            onChange={(next) => onSetLocked(!next)}
            label="解锁拖动位置"
          />
        </SettingRow>
        <div className="settings-button-grid settings-quick-buttons">
          <button
            type="button"
            className="settings-btn"
            disabled={controlsDisabled}
            onClick={onResetPosition}
          >
            重置位置至主屏 (24, 24)
          </button>
          <button
            type="button"
            className="settings-btn"
            disabled={controlsDisabled}
            onClick={onRecoverTopmost}
          >
            恢复悬浮窗置顶
          </button>
        </div>

        {runtime ? (
          <dl className="settings-info-grid">
            <div>
              <dt>所属显示器</dt>
              <dd>
                {runtime.monitorId ?? "默认主屏"}
                {runtime.fellBackToPrimary ? " · 已回退主屏" : ""}
              </dd>
            </div>
            <div>
              <dt>逻辑坐标</dt>
              <dd>
                ({runtime.logicalX}, {runtime.logicalY})
              </dd>
            </div>
            <div>
              <dt>物理位置 / 尺寸</dt>
              <dd>
                ({runtime.physicalX}, {runtime.physicalY}) · {runtime.width}×{runtime.height}
              </dd>
            </div>
            <div>
              <dt>DPI</dt>
              <dd>{runtime.dpi} DPI</dd>
            </div>
          </dl>
        ) : (
          <p className="settings-row-desc">等待语音悬浮窗状态就绪…</p>
        )}
      </SettingsCard>

      <SettingsCard>
        <div className="settings-card-head">
          <span className="settings-card-title">成员与动态条</span>
        </div>
        <SettingRow
          title="最大显示人数 (N)"
          description="范围 3 ~ 20；超出后启用动态席位折叠，发言者自动顶入，其余成员保持稳定行位。"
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
        <SettingRow
          title="进出频道临时动态条"
          description="成员进入或离开当前频道时短暂提示，最多同时显示 3 条。"
        >
          <ToggleSwitch
            checked={voiceConfig.activityFeedEnabled}
            onChange={(next) => onVoicePatch({ activityFeedEnabled: next })}
            label="进出频道临时动态条"
          />
        </SettingRow>
        <SettingRow
          title="动态条停留时间"
          description="范围 2 ~ 10 秒，关闭动态条后不生效。"
        >
          <RangeControl
            min={2}
            max={10}
            step={1}
            value={voiceConfig.activityFeedDurationSec}
            ariaLabel="动态条停留时间"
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
          title="背景透明度"
          description="范围 0% ~ 90%，默认 58%；越低越通透。"
        >
          <RangeControl
            min={0}
            max={90}
            step={1}
            value={Math.round(voiceConfig.bgOpacity * 100)}
            ariaLabel="背景透明度"
            formatValue={(value) => `${value}%`}
            onChange={(value) => onVoicePatch({ bgOpacity: clampBgOpacity(value / 100) })}
          />
        </SettingRow>
        <SettingRow
          title="整体缩放"
          description="范围 75% ~ 150%，默认 100%；跨屏拖动时按基础尺寸与 DPI 重算。"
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
          title="屏幕位置对齐"
          description="放在屏幕右侧时建议切换为右对齐，成员行与动态条会整体镜像。"
        >
          <SegmentedControl
            ariaLabel="屏幕位置对齐"
            value={voiceConfig.align}
            options={ALIGN_OPTIONS}
            onChange={(align) => onVoicePatch({ align })}
          />
        </SettingRow>

        <div className="settings-subsection">
          <div className="settings-subtitle">主题高亮色</div>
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
                aria-label="自定义主题色 Hex"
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
  );
}
