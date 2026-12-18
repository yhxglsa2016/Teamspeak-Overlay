import type { AppConfig } from "../../types/config";
import type { OverlayStateSnapshot } from "../../types/overlay";
import { SettingRow, SettingsCard, StatusPill } from "./SettingsControls";

export function ExtensionsPage({
  config,
  overlay,
}: {
  config: AppConfig;
  overlay: OverlayStateSnapshot | null;
}) {
  const lyrics = config.overlays.lyrics;
  const descriptor = overlay?.registry.find((entry) => entry.id === "lyrics");

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">扩展悬浮窗</h1>
        <p className="settings-page-sub">
          多悬浮窗彼此独立渲染与配置，互不干扰；v1.0 仅保留 v2.0 歌词悬浮窗的注册信息与配置节点
        </p>
      </header>

      <SettingsCard dashed>
        <div className="settings-card-head">
          <span className="settings-card-title">语音机器人歌词悬浮窗</span>
          <StatusPill model={{ label: "v2.0 规划预留", tone: "wait" }} />
        </div>
        <p className="settings-row-desc">
          架构层已预留独立窗口槽位与配置节点（v1.0 不创建 overlay-lyrics 窗口、不监听任何歌词端口）。
          后续接入语音机器人后，可与语音悬浮窗各自独立定位、独立开关。
        </p>
        <dl className="settings-info-grid">
          <div>
            <dt>注册表窗口标识</dt>
            <dd>{descriptor?.windowLabel ?? "overlay-lyrics"}</dd>
          </div>
          <div>
            <dt>窗口创建状态</dt>
            <dd>
              {descriptor
                ? descriptor.windowCreated
                  ? "已创建"
                  : "未创建（v1.0 不创建窗口）"
                : "等待 OverlayRegistry 就绪"}
            </dd>
          </div>
          <div>
            <dt>配置节点 overlays.lyrics</dt>
            <dd>
              enabled {String(lyrics.enabled)} · visible {String(lyrics.visible)}
            </dd>
          </div>
          <div>
            <dt>预留位置与外观</dt>
            <dd>
              ({lyrics.x}, {lyrics.y}) · {Math.round(lyrics.bgOpacity * 100)}% ·{" "}
              {Math.round(lyrics.scale * 100)}% · {lyrics.align === "left" ? "左对齐" : "右对齐"}
            </dd>
          </div>
        </dl>
      </SettingsCard>

      <SettingsCard>
        <SettingRow
          title="歌词悬浮窗接入状态"
          description="注册节点已保留且未实现，v1.0 不会创建对应窗口，也不会监听本地歌词通信端口。"
        >
          <StatusPill
            model={{
              label: descriptor?.implemented ? "已实现" : "未实现",
              tone: descriptor?.implemented ? "ok" : "wait",
            }}
          />
        </SettingRow>
      </SettingsCard>
    </>
  );
}
