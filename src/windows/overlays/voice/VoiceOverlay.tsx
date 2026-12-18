import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import {
  OVERLAY_STATE_EVENT,
  type OverlayStateSnapshot,
  type VoiceOverlayRuntimeState,
} from "../../../types/overlay";
import { EDIT_PLACEHOLDER_MEMBERS, shouldShowEditPlaceholders } from "./editPlaceholders";
import { VoiceCapsule } from "./components/VoiceCapsule";

export function VoiceOverlay({ windowHandle }: { windowHandle: WebviewWindow }) {
  const [voiceState, setVoiceState] = useState<VoiceOverlayRuntimeState | null>(null);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    async function bootstrap() {
      unlisten = await windowHandle.listen<OverlayStateSnapshot>(
        OVERLAY_STATE_EVENT,
        ({ payload }) => {
          if (!disposed) {
            setVoiceState(payload.voice);
          }
        },
      );
      if (disposed) {
        unlisten();
        return;
      }

      // Hidden WebView can throttle animation frames; verify transparent styles right after mount.
      for (const element of [document.documentElement, document.body]) {
        if (getComputedStyle(element).backgroundColor !== "rgba(0, 0, 0, 0)") {
          throw new Error("悬浮窗页面透明样式尚未就绪");
        }
      }

      const snapshot = await invoke<OverlayStateSnapshot>("overlay_ready");
      if (!disposed) {
        setVoiceState(snapshot.voice);
      }
    }

    void bootstrap().catch(() => console.error("语音悬浮窗初始化失败"));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [windowHandle]);

  const locked = voiceState?.locked ?? true;
  const hasValidData = voiceState?.hasValidData ?? false;
  const accent = voiceState?.accentColor ?? "#22C55E";
  const bgOpacity = voiceState?.bgOpacity ?? 0.58;
  const alignRight = voiceState?.align === "right";
  const showPlaceholders = shouldShowEditPlaceholders(locked, hasValidData);

  function handleQuickLock() {
    void invoke<OverlayStateSnapshot>("lock_voice_overlay").then(
      (snapshot) => setVoiceState(snapshot.voice),
      () => console.error("快捷锁定语音悬浮窗失败"),
    );
  }

  return (
    <main
      className="box-border h-screen w-screen select-none overflow-hidden p-2"
      style={
        !locked
          ? {
              backgroundColor: "rgba(34, 197, 94, 0.06)",
              outline: `1.5px dashed ${accent}`,
              outlineOffset: "-4px",
              borderRadius: "10px",
            }
          : undefined
      }
    >
      {!locked && (
        <header className="mb-1.5 flex h-6 items-center justify-between gap-1.5 rounded-full bg-black/75 px-2 text-[10.5px] text-white/90">
          <span className="truncate font-medium">语音悬浮窗 · 按住拖动位置</span>
          <button
            type="button"
            onClick={handleQuickLock}
            className="shrink-0 rounded-full bg-white/15 px-2 py-0.5 text-[10px] font-medium text-white hover:bg-white/25"
          >
            锁定穿透
          </button>
        </header>
      )}

      {showPlaceholders && (
        <ul
          className={`flex flex-col gap-[2px] ${alignRight ? "items-end" : "items-start"}`}
          aria-label="编辑态占位成员"
        >
          {EDIT_PLACEHOLDER_MEMBERS.map((member) => (
            <VoiceCapsule
              key={member.id}
              member={member}
              align={alignRight ? "right" : "left"}
              accentColor={accent}
              bgOpacity={bgOpacity}
            />
          ))}
        </ul>
      )}
    </main>
  );
}
