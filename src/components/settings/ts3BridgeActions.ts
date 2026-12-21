import { t } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";

export async function saveTs3BridgePort(
  port: number,
  effectivePort: number,
): Promise<{ port: number; error: string | null }> {
  try {
    return { port: await invoke<number>("set_ts3_bridge_port", { port }), error: null };
  } catch (cause) {
    return {
      port: effectivePort,
      error: typeof cause === "string" ? cause : t("修改 TS3 Bridge 端口失败"),
    };
  }
}

export async function openTs3PluginDirectory(): Promise<string | null> {
  try {
    await invoke("open_ts3_plugin_directory");
    return null;
  } catch (cause) {
    return typeof cause === "string" ? cause : t("打开插件目录失败");
  }
}
