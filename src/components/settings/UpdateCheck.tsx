import { t, localizeError } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";
import { ExternalLink } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { version } from "../../../package.json";
import { SettingRow, SettingsCard, ToggleSwitch } from "./SettingsControls";

export interface ReleaseInfo {
  latestVersion: string;
  updateAvailable: boolean;
  notes: string;
  installerSha256: string | null;
  pluginSha256: string | null;
}

export async function checkUpdates(manual: boolean) {
  try {
    const result = await invoke<ReleaseInfo | null>("check_for_updates");
    const release = result?.updateAvailable ? result : null;
    const message = !manual || release ? "" : result ? "未发现更新的正式版。" : "暂未发布正式版。";
    return { release, message };
  } catch (error) {
    const reason = typeof error === "string" ? error : "检查更新失败，请稍后重试。";
    return { message: manual ? reason : "", release: undefined };
  }
}

export function scheduleCheck(enabled: boolean, check: () => void) {
  if (!enabled) return;
  const timer = setTimeout(check, 15_000);
  return () => clearTimeout(timer);
}

export function useUpdateCheck(enabled: boolean, onAvailable: (value: boolean) => void) {
  const [release, setRelease] = useState<ReleaseInfo | null>(null);
  const [message, setMessage] = useState("");
  const [checking, setChecking] = useState(false);
  const started = useRef(false);
  const pending = useRef(false);

  const check = useCallback(async (manual: boolean) => {
    if (pending.current || (!manual && started.current)) return;
    pending.current = started.current = true;
    setChecking(true);
    setMessage("");
    const result = await checkUpdates(manual);
    if (result.release !== undefined) {
      setRelease(result.release);
      onAvailable(result.release !== null);
    }
    setMessage(result.message);
    pending.current = false;
    setChecking(false);
  }, [onAvailable]);

  useEffect(() => scheduleCheck(enabled && !started.current, () => void check(false)), [enabled, check]);
  return { release, message, checking, check };
}

export function UpdateCheck({ updates, enabled, disabled, onChange, onAlert }: {
  updates: ReturnType<typeof useUpdateCheck>;
  enabled: boolean;
  disabled: boolean;
  onChange: (value: boolean) => void;
  onAlert: (message: string) => void;
}) {
  const { release, checking, message, check } = updates;
  return (
    <SettingsCard>
      <SettingRow title={t("启动后自动检查更新")} status={t("仅检查 GitHub 正式版，不会自动下载或安装。")}>
        <div className="settings-control-cluster">
          <button type="button" className="settings-btn" disabled={checking} onClick={() => void check(true)}>
            {checking ? t("正在检查…") : t("立即检查更新")}
          </button>
          <ToggleSwitch label={t("启动后自动检查更新")} checked={enabled} disabled={disabled} onChange={onChange} />
        </div>
      </SettingRow>
      <p role="status" className="settings-row-desc">{localizeError(message)}</p>
      {release && <>
        <SettingRow title={t("发现新版本　v{0} → v{1}", { 0: version, 1: release.latestVersion })}>
          <button type="button" className="settings-btn settings-btn--primary"
            onClick={() => void invoke("open_release_page", { version: release.latestVersion })
              .catch(() => onAlert(t("无法打开 GitHub，请检查系统默认浏览器设置。")))}>
            {t("前往下载")} <ExternalLink size={14} aria-hidden="true" />
          </button>
        </SettingRow>
        <details className="settings-release">
          <summary>{t("更新日志与 SHA-256 校验值")}</summary>
          <p>{release.notes.trim() || t("此版本未提供更新日志。")}</p>
          <div>{t("安装程序")}<code>{release.installerSha256 ?? t("未获取到校验值")}</code></div>
          <div>{t("TS3 插件")}<code>{release.pluginSha256 ?? t("未获取到校验值")}</code></div>
        </details>
      </>}
    </SettingsCard>
  );
}
