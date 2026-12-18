import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, test, vi } from "vitest";

import {
  describeLogRotation,
  formatLogFileSize,
  getDiagnosticsInfo,
  openLogsDirectory,
} from "./diagnosticsActions";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const ipc = vi.mocked(invoke);

beforeEach(() => ipc.mockReset());

test("opens the fixed log directory and surfaces readable backend errors", async () => {
  ipc.mockResolvedValueOnce(undefined);
  await expect(openLogsDirectory()).resolves.toBeNull();
  expect(ipc).toHaveBeenCalledExactlyOnceWith("open_logs_directory");

  ipc.mockRejectedValueOnce("无法在资源管理器中打开日志目录");
  await expect(openLogsDirectory()).resolves.toBe("无法在资源管理器中打开日志目录");
  ipc.mockRejectedValueOnce(new Error("unknown"));
  await expect(openLogsDirectory()).resolves.toBe("打开日志目录失败，请稍后重试");
});

test("loads diagnostics info and describes the 5 MB x 5 rotation policy", async () => {
  const info = {
    logDirectory: "C:\\Users\\demo\\AppData\\Roaming\\TeamSpeakOverlay\\logs",
    logFileName: "teamspeak-overlay.log",
    logLevel: "INFO",
    maxFileBytes: 5_242_880,
    maxFiles: 5,
    redactionEnabled: true,
  };
  ipc.mockResolvedValueOnce(info);
  await expect(getDiagnosticsInfo()).resolves.toEqual(info);
  expect(ipc).toHaveBeenCalledExactlyOnceWith("get_diagnostics_info");

  ipc.mockRejectedValueOnce("failed");
  await expect(getDiagnosticsInfo()).resolves.toBeNull();
  expect(formatLogFileSize(5_242_880)).toBe("5 MB");
  expect(formatLogFileSize(1024)).toBe("1024 字节");
  expect(describeLogRotation(info)).toBe("单文件上限 5 MB，最多保留 5 个文件");
});
