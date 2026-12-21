import { t, localize } from "../../i18n";
import { listen, TauriEvent } from "@tauri-apps/api/event";
import { availableMonitors, type Monitor } from "@tauri-apps/api/window";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { VoiceOverlayRuntimeState } from "../../types/overlay";

type ScreenInfo = {
  name: Monitor["name"];
  position: { x: number; y: number };
  size: { width: number; height: number };
};
type Placement = Pick<VoiceOverlayRuntimeState, "physicalX" | "physicalY" | "width" | "height">;

const directions = [
  ["左上角", "顶部居中", "右上角"],
  ["左侧居中", "屏幕中央", "右侧居中"],
  ["左下角", "底部居中", "右下角"],
];

function screenForPlacement<T extends ScreenInfo>(window: Placement, screens: T[]) {
  const { physicalX, physicalY, width, height } = window;
  if (width <= 0 || height <= 0) return undefined;
  return screens.find(({ position, size }) =>
    physicalX + width / 2 >= position.x && physicalX + width / 2 < position.x + size.width &&
    physicalY + height / 2 >= position.y && physicalY + height / 2 < position.y + size.height
  );
}

export function lyricsCoordinates(
  window: Placement & { dpi: number },
  screens: (ScreenInfo & { workArea: { position: ScreenInfo["position"] } })[],
) {
  const screen = screenForPlacement(window, screens);
  if (!screen) return null;
  const origin = screen.workArea.position;
  const logical = (pixels: number) =>
    Math.sign(pixels) * Math.round(Math.abs(pixels) * 96 / (window.dpi || 96));
  return {
    monitorId: screen.name,
    logicalX: logical(window.physicalX - origin.x),
    logicalY: logical(window.physicalY - origin.y),
  };
}

export function describeLocation(window: Placement, screens: ScreenInfo[]) {
  const { physicalX, physicalY, width, height } = window;
  const screen = screenForPlacement(window, screens);
  if (!screen) return null;

  const { position, size } = screen;
  // Windows 虚拟桌面以主屏左上角为原点，副屏坐标可能为负。
  const primary = position.x === 0 && position.y === 0;
  const number = /DISPLAY(\d+)$/i.exec(screen.name ?? "")?.[1];
  const label = number ? t("显示器") + " " + number + (primary ? t("（主屏）") : '') : primary ? t("主屏") : t("副屏");
  const scale = Math.min(72 / size.width, 42 / size.height);
  const w = size.width * scale;
  const h = size.height * scale;
  function axis(offset: number, length: number, total: number) {
    const ratio = length >= total ? 0.5 : Math.max(0, Math.min(1, offset / (total - length)));
    const marker = Math.min(total * scale, Math.max(5, length * scale));
    return { index: Math.min(2, Math.floor(ratio * 3)), start: ratio * (total * scale - marker), marker };
  }
  const x = axis(physicalX - position.x, width, size.width);
  const y = axis(physicalY - position.y, height, size.height);
  return { label, direction: directions[y.index][x.index], w, h, x, y };
}

type OverlayLabel = "overlay-voice" | "overlay-lyrics";
type LocationState = Placement & Pick<VoiceOverlayRuntimeState, "ready" | "locked" | "dpi" | "dragMoves"> & {
  recoveries?: { display: number };
  displayChanges?: number;
  monitorId?: string | null;
  fellBackToPrimary?: boolean;
};

type Move = { x: number; y: number };

export function watchOverlayMoves(label: OverlayLabel, render: (position: Move) => void) {
  let active = true;
  let frame: number | null = null;
  let latest: Move;
  const subscription = listen<Move>(
    TauriEvent.WINDOW_MOVED,
    ({ payload }) => {
      if (!active) return;
      latest = payload;
      if (frame !== null) return;
      frame = requestAnimationFrame(() => {
        frame = null;
        render(latest);
      });
    },
    { target: { kind: "Window", label } },
  ).catch(() => null); // 监听不可用时仍能通过原有状态快照显示提交后的位置。

  function cancelFrame() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
  }

  return {
    cancelFrame,
    dispose() {
      active = false;
      cancelFrame();
      void subscription.then((unlisten) => unlisten?.());
    },
  };
}

function useOverlayPreview(label: OverlayLabel, runtime: LocationState | null) {
  const enabled = runtime?.ready && !runtime.locked;
  const [preview, setPreview] = useState<Move | null>(null);
  const watcher = useRef<ReturnType<typeof watchOverlayMoves> | null>(null);
  useLayoutEffect(() => {
    if (!enabled) return;
    const current = watchOverlayMoves(label, setPreview);
    watcher.current = current;
    return () => {
      current.dispose();
      watcher.current = null;
    };
  }, [enabled, label]);

  // 松手后以实际落点为准，防止上一帧覆盖跨屏校正、回退或重置结果。
  useLayoutEffect(() => {
    watcher.current?.cancelFrame();
    setPreview(null);
  }, [enabled, label, runtime?.physicalX, runtime?.physicalY, runtime?.dragMoves, runtime?.monitorId]);
  return preview;
}

export function useOverlayScreens(runtime: LocationState | null) {
  const [screens, setScreens] = useState<Monitor[]>([]);
  const display = runtime?.recoveries?.display ?? runtime?.displayChanges;
  const dpi = runtime?.dpi;
  const monitor = runtime?.monitorId;
  useEffect(() => {
    let active = true;
    async function refresh() {
      try {
        const next = await availableMonitors();
        if (active) setScreens(next);
      } catch {
        if (active) setScreens([]);
      }
    }
    void refresh();
    return () => { active = false; };
  }, [display, dpi, monitor]);

  return screens;
}

export function OverlayLocation({ runtime, label = "overlay-voice" }: { runtime: LocationState | null; label?: OverlayLabel }) {
  const screens = useOverlayScreens(runtime);
  const preview = useOverlayPreview(label, runtime);
  const placement = runtime?.ready && preview
    ? { physicalX: preview.x, physicalY: preview.y, width: runtime.width, height: runtime.height }
    : runtime;
  const location = runtime?.ready && placement ? describeLocation(placement, screens) : null;
  if (!location) {
    return <span className="settings-row-desc">{runtime?.ready ? t("暂时无法获取屏幕位置") : t("正在获取悬浮窗位置…")}</span>;
  }
  const { label: screenLabel, direction, w, h, x, y } = location;
  return (
    <div className="settings-location">
      <svg viewBox="0 0 76 46" aria-hidden="true">
        <g transform={'translate(' + (76 - w) / 2 + ' ' + (46 - h) / 2 + ')'}>
          <rect width={w} height={h} rx="3" fill="#17191c" stroke="#858b94" />
          <rect x={x.start} y={y.start} width={x.marker} height={y.marker} rx="1.5" fill="currentColor" />
        </g>
      </svg>
      <div>
        {screenLabel}
        <small>{localize(direction)}{!preview && runtime?.fellBackToPrimary && " " + t("· 已自动移至主屏")}</small>
      </div>
    </div>
  );
}
