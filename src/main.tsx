import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { createRoot } from "react-dom/client";
import { MainWindow } from "./windows/main/MainWindow";
import { LyricsOverlay } from "./windows/overlays/lyrics/LyricsOverlay";
import { VoiceOverlay } from "./windows/overlays/voice/VoiceOverlay";
import { resolveWindow } from "./windows/resolveWindow";
import "./styles/index.css";

const windowHandle = getCurrentWebviewWindow();
const windowLabel = resolveWindow(windowHandle.label);
const root = document.getElementById("root");

if (!root) throw new Error("缺少页面根节点");

if (windowLabel) {
  document.documentElement.dataset.window = windowLabel;
  createRoot(root).render(
    windowLabel === "main" ? (
      <MainWindow windowHandle={windowHandle} />
    ) : windowLabel === "overlay-lyrics" ? (
      <LyricsOverlay />
    ) : (
      <VoiceOverlay windowHandle={windowHandle} />
    ),
  );
}
