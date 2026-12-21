import { t } from "../../i18n";
import { invoke } from "@tauri-apps/api/core";

export interface DiagnosticsInfo {
  logDirectory: string;
  logFileName: string;
  logLevel: string;
  maxFileBytes: number;
  maxFiles: number;
  redactionEnabled: boolean;
}

export async function openLogsDirectory(): Promise<string | null> {
  try {
    await invoke("open_logs_directory");
    return null;
  } catch (cause) {
    return typeof cause === "string" ? cause : t("打开日志目录失败，请稍后重试");
  }
}

export async function getDiagnosticsInfo(): Promise<DiagnosticsInfo | null> {
  try {
    return await invoke<DiagnosticsInfo>("get_diagnostics_info");
  } catch {
    return null;
  }
}

export function formatLogFileSize(bytes: number): string {
  if (bytes > 0 && bytes % (1024 * 1024) === 0) {
    return `${bytes / (1024 * 1024)} MB`;
  }
  return t("{0} 字节", { 0: bytes });
}

export function describeLogRotation(info: Pick<DiagnosticsInfo, "maxFileBytes" | "maxFiles">): string {
  return t("单文件上限 {0}，最多保留 {1} 个文件", { 0: formatLogFileSize(info.maxFileBytes), 1: info.maxFiles });
}
