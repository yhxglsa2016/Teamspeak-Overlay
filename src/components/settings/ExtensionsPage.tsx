import { OverlayLocation } from "./OverlayLocation";
import { invoke } from "@tauri-apps/api/core";
import { credentialRequest, subscribeLyricsStatus, type LyricsStatus } from "./lyricsSettings";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import type { AppConfigPatch, LyricsOverlayConfig } from "../../types/config";
import { RangeControl, SegmentedControl, SettingRow, SettingsCard, SettingsTabs, ToggleSwitch } from "./SettingsControls";

type LyricsPatch = NonNullable<NonNullable<AppConfigPatch["overlays"]>["lyrics"]>;

const phases = {
  disabled: "未启用",
  needsConfiguration: "请填写服务地址",
  needsCredential: "请保存登录信息",
  unsafeOrigin: "连接其他设备时请使用 HTTPS 或 WSS",
  connecting: "正在连接",
  selectBot: "请填写机器人 ID",
  botUnavailable: "所选机器人不可用",
  idle: "已连接 · 空闲",
  paused: "已连接 · 已暂停",
  playing: "已连接 · 播放中",
  reconnecting: "正在重连",
  authenticationRequired: "验证失败，请检查登录信息",
};

export function validLyricsServiceUrl(value: string): boolean {
  if (!value) return true;
  if (new TextEncoder().encode(value).length > 2048 || /[\s\p{Cc}\\?#]/u.test(value)) return false;
  const match = /^(https?|wss?):\/\/([^/]+)(\/ws|\/)?$/i.exec(value);
  if (!match) return false;
  const [, scheme, authority, path] = match;
  if (authority.includes("@") || authority.endsWith(":") ||
      (path === "/ws" && !/^wss?$/i.test(scheme))) return false;
  try {
    const url = new URL(value);
    return !!url.hostname && url.port !== "0";
  } catch {
    return false;
  }
}

const appearanceRanges = [
  { key: "fontSize", label: "字体大小", min: 12, max: 64, step: 1, format: (n: number) => n + " px" },
  { key: "outlineStrength", label: "描边与阴影", min: 0, max: 4, step: 1, format: String },
  { key: "opacity", label: "整体不透明度", min: 0, max: 1, step: 0.01, format: (n: number) => Math.round(n * 100) + "%" },
  { key: "maxWidth", label: "最大宽度", min: 240, max: 1920, step: 10, format: (n: number) => n + " px" },
] as const;

interface ExtensionsProps {
  config: LyricsOverlayConfig;
  onPatch: (patch: LyricsPatch) => void;
  beforeAction: () => Promise<void>;
  onVisibilityChanged: (visible: boolean) => void;
}

export function ExtensionsPage({ config, onPatch, beforeAction, onVisibilityChanged }: ExtensionsProps) {
  const [status, setStatus] = useState<LyricsStatus>();
  const [urlDraft, setUrlDraft] = useState(config.serviceUrl ?? "");
  const [botDraft, setBotDraft] = useState(config.botId ?? "");
  const [secret, setSecret] = useState("");
  const [username, setUsername] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => { setUrlDraft(config.serviceUrl ?? ""); }, [config.serviceUrl]);
  useEffect(() => { setBotDraft(config.botId ?? ""); }, [config.botId]);
  useEffect(() => {
    setSecret("");
    setUsername("");
  }, [config.authMode, config.serviceUrl]);
  useEffect(() => subscribeLyricsStatus(
    getCurrentWebviewWindow(),
    setStatus,
    () => setError("读取歌词连接状态失败"),
  ), []);

  async function act(command: string, args?: Record<string, unknown>, done?: () => void) {
    setBusy(true);
    setError("");
    try {
      await beforeAction();
      await invoke(command, args);
      done?.();
    } catch (cause) {
      // Rust formats fixed, redacted errors for these commands.
      setError(typeof cause === "string" ? cause : "歌词操作失败");
    } finally {
      setBusy(false);
    }
  }

  const location = status?.location;
  const linked = config.lockMode === "linked";
  const url = urlDraft.trim();
  const botId = botDraft.trim();
  const urlValid = validLyricsServiceUrl(url);
  const botValid = new TextEncoder().encode(botId).length <= 128 && !/[\p{Cc}]/u.test(botId);
  const sourceDirty = url !== (config.serviceUrl ?? "") || botId !== (config.botId ?? "");
  const session = config.authMode === "session";
  const saveCredential = () => {
    const credential = credentialRequest(config.authMode, secret, username);
    void act("set_lyrics_credential", { credential, expectedServiceUrl: url }, () => {
      setSecret("");
      setUsername("");
    });
  };

  return (
    <>
      <header className="settings-page-header">
        <h1 className="settings-page-title">歌词悬浮窗</h1>
        <p className="settings-page-sub">连接歌词机器人，调整歌词的位置和外观。</p>
      </header>
      <SettingsTabs label="歌词悬浮窗" labels={["显示与位置", "机器人连接", "歌词外观"]}>
        <>
          <SettingsCard>
            <SettingRow title="启用歌词悬浮窗">
              <ToggleSwitch label="启用歌词悬浮窗" checked={config.enabled} disabled={busy}
                onChange={(enabled) => onPatch({ enabled })} />
            </SettingRow>
            <SettingRow title="显示歌词悬浮窗">
              <ToggleSwitch label="显示歌词悬浮窗" checked={config.visible} disabled={busy || !config.enabled}
                onChange={(visible) => void act("set_lyrics_overlay_visible", { visible },
                  () => onVisibilityChanged(visible))} />
            </SettingRow>
            <SettingRow title="锁定方式">
              <SegmentedControl ariaLabel="歌词锁定方式" value={config.lockMode} disabled={busy}
                options={[{ value: "linked", label: "与语音联动" }, { value: "independent", label: "独立锁定" }]}
                onChange={(lockMode) => onPatch({ lockMode })} />
            </SettingRow>
            <SettingRow title="解锁拖动位置"
              status={linked ? "与语音悬浮窗同步" : "仅控制歌词悬浮窗"}
              description="解锁后可拖动示例歌词，松手后自动保存位置。">
              <ToggleSwitch label="解锁拖动位置" checked={location?.locked === false}
                disabled={busy || !config.enabled || !location?.ready || (!config.visible && location.locked)}
                onChange={(unlocked) => void act("set_lyrics_overlay_locked", { locked: !unlocked })} />
            </SettingRow>
            <div className="settings-position">
              {config.enabled ? (
                <OverlayLocation label="overlay-lyrics" runtime={location ?? null} />
              ) : (
                <span className="settings-row-desc">启用后可查看歌词位置</span>
              )}
              <button type="button" className="settings-btn" disabled={busy}
                onClick={() => void act("reset_lyrics_overlay_position")}>重置到主屏底部</button>
            </div>
          </SettingsCard>
        </>
        <>
          <SettingsCard className="settings-bot-connection">
            <SettingRow title="服务地址" description="例如 http://127.0.0.1:3000。连接其他设备时请使用 HTTPS 或 WSS。">
              <input className="settings-input" aria-label="服务地址" value={urlDraft} disabled={busy}
                aria-invalid={!urlValid} onChange={(event) => setUrlDraft(event.currentTarget.value)} />
            </SettingRow>
            {!urlValid && <p role="alert">请输入有效的服务地址，地址可包含端口，WS 地址可带 /ws。</p>}
            <SettingRow title="机器人 ID" description="只有一个可用机器人时可以留空。需要指定时，填写机器人的 botId。">
              <input className="settings-input" aria-label="机器人 ID" value={botDraft} disabled={busy}
                aria-invalid={!botValid} onChange={(event) => setBotDraft(event.currentTarget.value)} />
            </SettingRow>
            {!botValid && <p role="alert">机器人 ID 最多 128 字节，不能包含换行符等控制字符。</p>}
            <SettingRow title="服务配置">
              <button className="settings-btn" disabled={busy || !sourceDirty || !urlValid || !botValid}
                onClick={() => onPatch({ serviceUrl: url || null, botId: botId || null })}>保存服务配置</button>
            </SettingRow>
            <SettingRow title="登录方式">
              <SegmentedControl ariaLabel="歌词登录方式" value={config.authMode} disabled={busy}
                options={[{ value: "apiKey", label: "API Key" }, { value: "session", label: "用户名和密码" }]}
                onChange={(authMode) => onPatch({ authMode })} />
            </SettingRow>
            {session && <SettingRow title="机器人 WebUI 用户名">
              <input className="settings-input" aria-label="机器人 WebUI 用户名" value={username}
                autoComplete="off" disabled={busy} onChange={(event) => setUsername(event.currentTarget.value)} />
            </SettingRow>}
            <SettingRow title={session ? "机器人 WebUI 密码" : "API Key"}
              description={session ? "使用用户名和密码登录机器人管理页，仅保存登录会话。" : undefined}>
              <input type="password" className="settings-input" aria-label={session ? "机器人 WebUI 密码" : "API Key"}
                value={secret} autoComplete="new-password" disabled={busy}
                onChange={(event) => setSecret(event.currentTarget.value)} />
            </SettingRow>
            <SettingRow title="登录信息" status={status?.hasCredential ? "已保存" : "未保存"}>
              <div className="settings-seg">
                <button className="settings-btn" disabled={busy || sourceDirty || !url || !secret || (session && !username)}
                  onClick={saveCredential}>保存登录信息</button>
                <button className="settings-btn" disabled={busy || !status?.hasCredential}
                  onClick={() => void act("clear_lyrics_credential", undefined, () => {
                    setSecret("");
                    setUsername("");
                  })}>清除登录信息</button>
              </div>
            </SettingRow>
            <SettingRow title="连接状态">
              <span role="status">{status ? phases[status.status] : "正在读取状态"}</span>
              <button className="settings-btn" disabled={busy || sourceDirty || !config.enabled}
                onClick={() => void act("reconnect_lyrics")}>重新连接</button>
            </SettingRow>
            {error && <p role="alert">{error}</p>}
          </SettingsCard>
        </>
        <>
          <SettingsCard className="settings-lyrics-appearance">
            <div className="settings-card-head"><h2 className="settings-card-title">歌词外观</h2></div>
            <SettingRow title="显示模式">
              <SegmentedControl ariaLabel="歌词显示模式" value={config.displayMode} disabled={busy}
                options={[{ value: "doubleLine", label: "双行" }, { value: "singleLine", label: "单行" }]}
                onChange={(displayMode) => onPatch({ displayMode })} />
            </SettingRow>
            {(["primaryColor", "secondaryColor"] as const).map((key) => {
              const label = key === "primaryColor" ? "主歌词颜色" : "副歌词颜色";
              return <SettingRow key={key} title={label}>
                <input type="color" aria-label={label} value={config[key]} disabled={busy}
                  onChange={(event) => onPatch({ [key]: event.currentTarget.value })} />
              </SettingRow>;
            })}
            {appearanceRanges.map(({ key, label, min, max, step, format }) =>
              <SettingRow key={key} title={label}>
                <RangeControl min={min} max={max} step={step} value={config[key]} disabled={busy}
                  ariaLabel={label} formatValue={format} onChange={(value) => onPatch({ [key]: value })} />
              </SettingRow>
            )}
          </SettingsCard>
        </>
      </SettingsTabs>
    </>
  );
}
