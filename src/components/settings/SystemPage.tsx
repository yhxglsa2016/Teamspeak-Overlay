import type { AppConfig } from "../../types/config";
import { SettingRow, SettingsCard, StatusPill, ToggleSwitch } from "./SettingsControls";

const M4_PILL = { label: "M4 启用", tone: "wait" } as const;

export function SystemPage({ config }: { config: AppConfig }) {
  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">通用与系统</h1>
        <p className="settings-page-sub">
          托盘常驻、启动行为、快捷键与诊断日志；当前为 M1 离线预览阶段，系统级能力将在 M4 正式启用
        </p>
      </header>

      <SettingsCard>
        <SettingRow
          title="开机自动启动"
          description="随 Windows 登录自动在后台托盘运行；M1 未注册任何系统启动项，将在 M4 接入。"
        >
          <div className="settings-control-cluster">
            <StatusPill model={M4_PILL} />
            <ToggleSwitch
              checked={config.system.autoStart}
              disabled
              onChange={() => undefined}
              label="开机自动启动（M4 启用）"
            />
          </div>
        </SettingRow>
        <SettingRow
          title="关闭窗口时最小化到系统托盘"
          description="M4 启用后仅通过托盘右键菜单「退出程序」彻底退出；当前关闭主窗口会直接退出应用。"
        >
          <div className="settings-control-cluster">
            <StatusPill model={M4_PILL} />
            <ToggleSwitch
              checked={config.system.minimizeToTrayOnClose}
              disabled
              onChange={() => undefined}
              label="关闭窗口时最小化到系统托盘（M4 启用）"
            />
          </div>
        </SettingRow>
        <SettingRow
          title="全局快捷键切换锁定 / 编辑"
          description="默认禁用，避免与游戏键位冲突；M1 不注册任何全局热键或全局输入 Hook，将在 M4 接入启用与录制。"
        >
          <div className="settings-control-cluster">
            <StatusPill model={M4_PILL} />
            <ToggleSwitch
              checked={config.system.hotkeyEnabled}
              disabled
              onChange={() => undefined}
              label="全局快捷键切换锁定/编辑（M4 启用）"
            />
          </div>
        </SettingRow>
        <SettingRow
          title="快捷键录制"
          description={`当前记录值：${config.system.toggleLockHotkey ?? "未录制"}`}
        >
          <button
            type="button"
            className="settings-btn"
            disabled
            title="全局快捷键录制将在 M4 启用"
          >
            录制快捷键（M4 启用）
          </button>
        </SettingRow>
        <SettingRow
          title="脱敏协议诊断日志"
          description="M1 已初始化基础 tracing 与全级别日志脱敏 helper；5 MB × 5 轮转日志与诊断目录入口将在 M4 接入。"
        >
          <div className="settings-control-cluster">
            <StatusPill model={{ label: "M1 基础 · M4 完善", tone: "wait" }} />
            <button
              type="button"
              className="settings-btn"
              disabled
              title="日志目录入口将在 M4 启用"
            >
              打开日志目录（M4 启用）
            </button>
          </div>
        </SettingRow>
      </SettingsCard>

      <SettingsCard>
        <div className="settings-card-head">
          <span className="settings-card-title">M1 离线预览阶段说明</span>
          <StatusPill model={{ label: "M4 启用", tone: "wait" }} />
        </div>
        <p className="settings-row-desc">
          当前版本仅提供离线 Mock 预览与语音悬浮窗、设置页及托盘基础控制。开机自启、关闭最小化到托盘、
          全局快捷键录制与结构化轮转诊断日志均保留设置行与接入位，不会产生虚假成功提示，将在 M4-T1 / M4-T2 正式启用。
        </p>
      </SettingsCard>
    </>
  );
}
