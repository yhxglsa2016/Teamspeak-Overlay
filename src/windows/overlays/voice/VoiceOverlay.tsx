import { invoke } from "@tauri-apps/api/core";
import { useEffect } from "react";

export function VoiceOverlay() {
  useEffect(() => {
    async function ready() {
      // The hidden WebView can throttle animation frames. Reading computed style
      // verifies the transparent document after React commits.
      for (const element of [document.documentElement, document.body]) {
        if (getComputedStyle(element).backgroundColor !== "rgba(0, 0, 0, 0)") {
          throw new Error("悬浮窗页面透明样式尚未就绪");
        }
      }
      await invoke("overlay_ready");
    }

    void ready().catch(() => console.error("语音悬浮窗初始化失败"));
  }, []);

  return (
    <main className="p-2">
      <p className="flex h-[26px] w-fit max-w-[168px] items-center rounded-full bg-black/65 px-3 text-xs">
        语音悬浮窗
      </p>
    </main>
  );
}
