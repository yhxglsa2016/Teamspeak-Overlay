import type { LyricsOverlayConfig } from "../../types/config";
import { ToggleSwitch } from "./SettingsControls";
import { lyricsLockDisabled, type LyricsControls } from "./lyricsSettings";

interface QuickControlsProps {
  voice: { userVisible: boolean; locked: boolean };
  voiceDisabled: boolean;
  onVoiceVisible: (visible: boolean) => void;
  onVoiceLocked: (locked: boolean) => void;
  lyrics: LyricsOverlayConfig;
  controls: LyricsControls;
}

function QuickRow({ label, title, ...props }: {
  label: string;
  title?: string;
  checked: boolean;
  disabled: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <div className="settings-quick-row" title={title}>
      <span>{label}</span>
      <ToggleSwitch label={label} {...props} />
    </div>
  );
}

export function QuickControls({
  voice, voiceDisabled, onVoiceVisible, onVoiceLocked, lyrics, controls,
}: QuickControlsProps) {
  const independent = lyrics.enabled && lyrics.lockMode === "independent";
  const linked = lyrics.enabled && lyrics.lockMode === "linked";
  return (
    <div className="settings-quick-card" role="group" aria-label="快捷控制">
      <div className="settings-quick-title">快捷控制</div>
      <QuickRow label="显示语音悬浮窗" checked={voice.userVisible}
        disabled={voiceDisabled} onChange={onVoiceVisible} />
      {lyrics.enabled && (
        <QuickRow label="显示歌词悬浮窗" checked={lyrics.visible}
          disabled={controls.busy} onChange={controls.onVisible} />
      )}
      <QuickRow label={independent ? "解锁语音拖动" : "解锁拖动位置"}
        title={linked ? "同时控制语音和歌词悬浮窗的位置锁定" : undefined}
        checked={!voice.locked} disabled={voiceDisabled || (linked && controls.busy)}
        onChange={(unlocked) => onVoiceLocked(!unlocked)} />
      {independent && (
        <QuickRow label="解锁歌词拖动"
          title={!lyrics.visible && controls.status?.location?.locked ? "请先显示歌词悬浮窗" : undefined}
          checked={controls.status?.location?.locked === false}
          disabled={lyricsLockDisabled(lyrics, controls)}
          onChange={(unlocked) => controls.onLocked(!unlocked)} />
      )}
    </div>
  );
}
