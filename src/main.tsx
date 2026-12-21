import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { MainWindow } from "./windows/main/MainWindow";
import { LyricsOverlay } from "./windows/overlays/lyrics/LyricsOverlay";
import { VoiceOverlay } from "./windows/overlays/voice/VoiceOverlay";
import { resolveWindow } from "./windows/resolveWindow";
import { syncLanguage, useLocale } from "./i18n/locale";
import "./styles/index.css";

const windowHandle = getCurrentWebviewWindow();
const windowLabel = resolveWindow(windowHandle.label);
const root = document.getElementById("root");

if (!root) throw new Error("缺少页面根节点");

function LocalizedWindow() {
  const locale = useLocale();
  useLayoutEffect(() => {
    document.documentElement.lang = locale;
    if (windowLabel === "main") {
      document.title = locale === "zh-CN" ? "TeamSpeak 悬浮窗设置" : "TeamSpeak Overlay Settings";
    } else if (windowLabel === "overlay-lyrics") {
      document.title = locale === "zh-CN" ? "歌词悬浮窗" : "Lyrics overlay";
    } else {
      document.title = locale === "zh-CN" ? "语音悬浮窗" : "Voice overlay";
    }
  }, [locale]);
  return windowLabel === "main" ? (
    <MainWindow windowHandle={windowHandle} />
  ) : windowLabel === "overlay-lyrics" ? (
    <LyricsOverlay />
  ) : (
    <VoiceOverlay windowHandle={windowHandle} />
  );
}

if (windowLabel) {
  document.documentElement.dataset.window = windowLabel;
  const dispose = syncLanguage(windowLabel === "main", new BroadcastChannel("overlay-language"));
  import.meta.hot?.dispose(dispose);
  createRoot(root).render(<LocalizedWindow />);
}
