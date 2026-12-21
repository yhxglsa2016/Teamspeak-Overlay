import { listen, TauriEvent } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import { describeLocation, lyricsCoordinates, watchOverlayMoves } from "./OverlayLocation";

const main = {
  name: "\\\\.\\DISPLAY3",
  position: { x: 0, y: 0 },
  size: { width: 1920, height: 1080 },
};
const left = {
  name: "\\\\.\\DISPLAY1",
  position: { x: -2560, y: -360 },
  size: { width: 2560, height: 1440 },
};
const windowRect = { physicalX: 24, physicalY: 0, width: 238, height: 172 };

test("按实际屏幕原点标识主屏，编号与主副屏无关", () => {
  expect(describeLocation(windowRect, [left, main])).toMatchObject({
    label: "显示器 3（主屏）", direction: "左上角",
  });
});

test("负坐标副屏按物理尺寸绘制，右下角标记贴边", () => {
  const result = describeLocation({ ...windowRect, physicalX: -238, physicalY: 908 }, [main, left])!;
  expect(result.label).toBe("显示器 1");
  expect(result.direction).toBe("右下角");
  expect(result.x.start + result.x.marker).toBeCloseTo(result.w);
  expect(result.y.start + result.y.marker).toBeCloseTo(result.h);
});

test("居中时不暴露设备路径，找不到屏幕时不猜测方位", () => {
  const centered = { ...windowRect, physicalX: 841, physicalY: 454 };
  expect(describeLocation(centered, [{ ...main, name: "unknown" }])).toMatchObject({
    label: "主屏", direction: "屏幕中央",
  });
  expect(describeLocation(centered, [left])).toBeNull();
});

vi.mock("@tauri-apps/api/event", async (original) => ({
  ...await original<typeof import("@tauri-apps/api/event")>(),
  listen: vi.fn(),
}));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

function setupPreview(label: "overlay-voice" | "overlay-lyrics" = "overlay-voice") {
  const unsubscribe = vi.fn();
  vi.mocked(listen).mockResolvedValue(unsubscribe);
  const request = vi.fn(() => 0);
  const cancel = vi.fn();
  vi.stubGlobal("requestAnimationFrame", request);
  vi.stubGlobal("cancelAnimationFrame", cancel);
  const render = vi.fn();
  const watcher = watchOverlayMoves(label, render);
  const [event, handler, options] = vi.mocked(listen).mock.calls[0];
  const move = (x: number, y: number) => handler({ event, id: 1, payload: { x, y } });
  return { event, options, move, watcher, render, request, cancel, unsubscribe };
}

test("仅订阅语音窗口，每帧绘制最新位置，跨屏无需等待保存", () => {
  const { event, options, move, watcher, render, request } = setupPreview();
  expect(event).toBe(TauriEvent.WINDOW_MOVED);
  expect(options).toEqual({ target: { kind: "Window", label: "overlay-voice" } });
  expect(request).not.toHaveBeenCalled();
  move(100, 200);
  move(-2500, -300);
  expect(request).toHaveBeenCalledTimes(1);
  expect(render).not.toHaveBeenCalled();
  vi.mocked(requestAnimationFrame).mock.calls[0][0](16);
  expect(render).toHaveBeenCalledExactlyOnceWith({ x: -2500, y: -300 });
  const { x, y } = render.mock.calls[0][0];
  expect(describeLocation({ ...windowRect, physicalX: x, physicalY: y }, [main, left]))
    .toMatchObject({ label: "显示器 1", direction: "左上角" });
  expect(request).toHaveBeenCalledTimes(1);
  move(600, 400);
  expect(request).toHaveBeenCalledTimes(2);
  watcher.dispose();
});

test("提交取消待绘帧，提前卸载也能清理异步订阅并忽略后续事件", async () => {
  const { move, watcher, request, cancel, unsubscribe } = setupPreview();
  move(30, 40);
  watcher.cancelFrame();
  expect(cancel).toHaveBeenCalledWith(0);
  move(50, 60);
  watcher.dispose();
  expect(cancel).toHaveBeenCalledTimes(2);
  move(70, 80);
  expect(request).toHaveBeenCalledTimes(2);
  await vi.waitFor(() => expect(unsubscribe).toHaveBeenCalledOnce());
});

test("歌词预览仅跟随歌词窗口，使用实际横向尺寸", () => {
  const { options, watcher } = setupPreview("overlay-lyrics");
  expect(options).toEqual({ target: { kind: "Window", label: "overlay-lyrics" } });
  const rect = { physicalX: 600, physicalY: 920, width: 720, height: 100 };
  const location = describeLocation(rect, [main])!;
  expect(location.direction).toBe("底部居中");
  expect(location.x.marker).toBeGreaterThan(location.y.marker);
  watcher.dispose();
});

test("歌词诊断以负坐标副屏工作区为原点，按实际 DPI 还原逻辑位置", () => {
  const screen = { ...left, workArea: { position: { x: -2500, y: -320 } } };
  const rect = { ...windowRect, physicalX: -2350, physicalY: -20, dpi: 144 };
  expect(lyricsCoordinates(rect, [screen])).toEqual({
    monitorId: left.name, logicalX: 100, logicalY: 200,
  });
  expect(lyricsCoordinates(rect, [])).toBeNull();
});
