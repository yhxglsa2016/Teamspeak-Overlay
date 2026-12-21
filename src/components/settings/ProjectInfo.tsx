import { t } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";
import { AudioLines, ExternalLink } from "lucide-react";
import type { ReactNode } from "react";
import { author, version } from "../../../package.json";
import appIcon from "../../../src-tauri/icons/64x64.png";
import { SettingRow, SettingsCard } from "./SettingsControls";

type ProjectTarget = "repository" | "issues";
type ProjectProps = { onAlert: (message: string) => void };

export async function openProjectLink(target: ProjectTarget, onAlert: ProjectProps["onAlert"]) {
  try {
    await invoke<void>("open_project_link", { target });
  } catch {
    onAlert(t("无法打开 GitHub，请检查系统默认浏览器设置。"));
  }
}

export function SettingsBrand({ onAlert }: ProjectProps) {
  return (
    <div className="settings-brand">
      <span className="settings-brand-mark">
        <AudioLines size={15} strokeWidth={2} aria-hidden="true" />
      </span>
      <span>TeamSpeak Overlay</span>
      <button type="button" className="settings-github" aria-label={t("访问 GitHub 项目主页")}
        title={t("访问 GitHub 项目主页")} onClick={() => void openProjectLink("repository", onAlert)} />
    </div>
  );
}

export function AboutProject({ onAlert, children }: ProjectProps & { children?: ReactNode }) {
  return (
    <>
      <SettingsCard>
        <div className="settings-project-heading">
          <img src={appIcon} alt="" width={48} height={48} />
          <div>
            <h2>TeamSpeak Overlay</h2>
            <p className="settings-row-desc">{t("版本")} {version}　{t("·　作者")} {author}</p>
          </div>
        </div>
      </SettingsCard>
      {children}
      <SettingsCard>
        <SettingRow title={t("项目主页")} status={t("在 GitHub 查看源代码、使用说明和发布记录。")}>
          <button type="button" className="settings-btn"
            onClick={() => void openProjectLink("repository", onAlert)}>
            {t("访问 GitHub")} <ExternalLink size={14} aria-hidden="true" />
          </button>
        </SettingRow>
        <SettingRow title={t("问题反馈")} status={t("在 GitHub Issues 搜索已有问题或提交反馈。")}>
          <button type="button" className="settings-btn"
            onClick={() => void openProjectLink("issues", onAlert)}>
            {t("查看问题")} <ExternalLink size={14} aria-hidden="true" />
          </button>
        </SettingRow>
      </SettingsCard>
    </>
  );
}
