import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { LyricsOverlayConfig } from "../../types/config";

export type LyricsStatus = {
  status: "disabled" | "needsConfiguration" | "needsCredential" | "unsafeOrigin" |
    "connecting" | "selectBot" | "botUnavailable" | "idle" | "paused" |
    "playing" | "reconnecting" | "authenticationRequired";
  hasCredential: boolean;
  location?: {
    ready: boolean;
    locked: boolean;
    physicalX: number;
    physicalY: number;
    width: number;
    height: number;
    dpi: number;
    dragMoves: number;
    displayChanges: number;
  };
};

export function credentialRequest(mode: LyricsOverlayConfig["authMode"], secret: string, username: string) {
  return mode === "session" ? { mode, username, password: secret } : { mode, apiKey: secret };
}

export function subscribeLyricsStatus(
  window: Pick<WebviewWindow, "listen">,
  onStatus: (status: LyricsStatus) => void,
  onError: () => void,
): () => void {
  let disposed = false;
  let receivedEvent = false;
  let unlisten: (() => void) | undefined;
  void window.listen<LyricsStatus>("lyrics-status-changed", ({ payload }) => {
    receivedEvent = true;
    if (!disposed) onStatus(payload);
  }).then(async (stop) => {
    if (disposed) { stop(); return; }
    unlisten = stop;
    const result = await invoke<LyricsStatus>("get_lyrics_status");
    if (!receivedEvent && !disposed) onStatus(result);
  }).catch(() => { if (!disposed) onError(); });
  return () => { disposed = true; unlisten?.(); };
}

export interface LyricsControls {
  status?: LyricsStatus;
  busy: boolean;
  onVisible: (visible: boolean) => void;
  onLocked: (locked: boolean) => void;
}

export function lyricsLockDisabled(config: LyricsOverlayConfig, controls: LyricsControls) {
  const location = controls.status?.location;
  return controls.busy || !config.enabled || !location?.ready || (!config.visible && location.locked);
}
