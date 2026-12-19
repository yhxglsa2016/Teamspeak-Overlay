import { invoke } from "@tauri-apps/api/core";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, test, vi } from "vitest";

import type { SourceStatus } from "../../types/voice";
import { Ts3BridgeCard } from "./Ts3BridgeCard";
import { openTs3PluginDirectory, saveTs3BridgePort } from "./ts3BridgeActions";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const ipc = vi.mocked(invoke);

beforeEach(() => ipc.mockReset());

const base: SourceStatus = {
  mode: "auto",
  activeSource: "none",
  activeSources: [],
  mockEnabled: false,
  ts6: {
    authState: "disconnected",
    ready: false,
    inServer: false,
    readyConnectionCount: 0,
    syncing: false,
    lastError: null,
  },
  ts3: {
    port: 23580,
    serverListening: true,
    pluginConnected: false,
    pluginAuthenticated: false,
    inServer: false,
    syncing: false,
    ready: false,
    readyConnectionCount: 0,
    pluginVersion: null,
    bridgeProtocolVersion: null,
    lastError: null,
  },
};

function render(ts3: Partial<SourceStatus["ts3"]>, activeSource = base.activeSource) {
  return renderToStaticMarkup(
    <Ts3BridgeCard
      sourceStatus={{ ...base, ts3: { ...base.ts3, ...ts3 }, activeSource, activeSources: activeSource === "none" ? [] : [activeSource] }}
      configuredPort={23579}
      ts6Port={5899}
      onPortSaved={vi.fn()}
      onAlert={vi.fn()}
    />,
  );
}

test.each([
  ["监听中 · 等待插件", {}],
  ["插件已连接 · 鉴权中", { pluginConnected: true }],
  ["已认证 · 等待入服", { pluginConnected: true, pluginAuthenticated: true }],
  ["同步中", { pluginAuthenticated: true, syncing: true }],
  ["已就绪", { pluginAuthenticated: true, inServer: true, ready: true }],
  ["监听异常", { serverListening: false, lastError: "TS3 Bridge 端口已被占用" }],
] as const)("renders the TS3 state %s", (label, status) => {
  expect(render(status)).toContain(label);
});

test("shows the runtime port, authenticated version and Windows installation controls", () => {
  const markup = render({ pluginAuthenticated: true, pluginVersion: "1.2.3", bridgeProtocolVersion: 2, ready: true }, "ts3");
  expect(markup).toContain("<dt>监听端口</dt><dd>23580</dd>");
  expect(markup).toContain("<dt>插件版本</dt><dd>1.2.3</dd>");
  expect(markup).toContain('value="23580"');
  expect(markup).toContain("<dt>Bridge 协议版本</dt><dd>2</dd>");
  expect(markup).toContain("正在驱动语音悬浮窗");
  expect(markup).toContain("打开插件目录");
  expect(markup).toContain("package_inst.exe");
  expect(markup).toContain("ts_overlay_bridge.ts3_plugin");
  expect(render({ serverListening: false, lastError: "TS3 Bridge 端口已被占用" }))
    .not.toContain('role="alert"');
});

test("saves through the dedicated command and uses the backend's effective port", async () => {
  ipc.mockResolvedValueOnce(23581);
  await expect(saveTs3BridgePort(23581, 23580)).resolves.toEqual({ port: 23581, error: null });
  expect(ipc).toHaveBeenCalledExactlyOnceWith("set_ts3_bridge_port", { port: 23581 });
});

test("restores the active port and displays the backend's Chinese save error", async () => {
  const error = "TS3 Bridge 端口已被占用或不支持独占监听";
  ipc.mockRejectedValueOnce(error);
  await expect(saveTs3BridgePort(23581, 23580)).resolves.toEqual({ port: 23580, error });
});

test("opens the plugin directory without any user-supplied path and reports failures", async () => {
  ipc.mockResolvedValueOnce(undefined);
  await expect(openTs3PluginDirectory()).resolves.toBeNull();
  expect(ipc).toHaveBeenCalledExactlyOnceWith("open_ts3_plugin_directory");
  ipc.mockRejectedValueOnce("找不到插件安装包");
  await expect(openTs3PluginDirectory()).resolves.toBe("找不到插件安装包");
});
