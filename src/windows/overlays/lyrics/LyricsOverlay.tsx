import { bilingual } from "../../../i18n/locale";
import { Channel, invoke } from "@tauri-apps/api/core";
import { type CSSProperties, useEffect, useState } from "react";
import type { LyricsOverlayConfig } from "../../../types/config";
import "./lyricsOverlay.css";

export interface LyricsProjection extends Pick<LyricsOverlayConfig,
  "displayMode" | "fontSize" | "primaryColor" | "secondaryColor" |
  "outlineStrength" | "opacity" | "maxWidth"> {
  visible: boolean;
  locked: boolean;
  primary: string | null;
  secondary: string | null;
}

export function LyricsSurface({ projection, onLock }: {
  projection: LyricsProjection | null;
  onLock: () => void;
}) {
  if (!projection?.visible || !projection.primary) return null;
  const { locked, fontSize, primaryColor, secondaryColor, outlineStrength, opacity, maxWidth } = projection;
  const style = {
    "--lyrics-size": fontSize + "px",
    "--lyrics-primary": primaryColor,
    "--lyrics-secondary": secondaryColor,
    "--lyrics-outline": outlineStrength + "px",
    "--lyrics-opacity": opacity,
    maxWidth,
  } as CSSProperties;
  return (
    <main className="lyrics-surface" data-editing={!locked} style={style}>
      {!locked && <div className="lyrics-edit-header">
        <span>{bilingual("拖动调整位置", "Drag to move")}</span>
        <button type="button" onClick={onLock}>{bilingual("锁定", "Lock")}</button>
      </div>}
      <div className="lyrics-lines">
        <div className="lyrics-primary">{locked ? projection.primary : bilingual(projection.primary, "Sample lyrics · Follow the beat")}</div>
        {(!locked || projection.displayMode === "doubleLine") &&
          <div className="lyrics-secondary">{locked ? projection.secondary : bilingual(projection.secondary ?? "", "Drag the window to move the lyrics")}</div>}
      </div>
    </main>
  );
}

export function LyricsOverlay() {
  const [projection, setProjection] = useState<LyricsProjection | null>(null);
  useEffect(() => {
    let disposed = false;
    const updates = new Channel<{ event: "lyrics-update"; payload: LyricsProjection }>(({ payload }) => {
      if (!disposed) setProjection(payload);
    });
    void invoke("lyrics_overlay_ready", { updates }).catch(() => {
      if (!disposed) setProjection(null);
    });
    return () => { disposed = true; };
  }, []);
  return <LyricsSurface projection={projection} onLock={() => {
    void invoke("lock_lyrics_overlay").catch(() => undefined);
  }} />;
}
