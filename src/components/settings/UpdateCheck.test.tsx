import { invoke } from "@tauri-apps/api/core";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, test, vi } from "vitest";
import { checkUpdates, scheduleCheck, UpdateCheck } from "./UpdateCheck";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const ipc = vi.mocked(invoke);
afterEach(() => {
  vi.useRealTimers();
  ipc.mockReset();
});

test("startup is delayed, cancellable and only checks once", () => {
  vi.useFakeTimers();
  const check = vi.fn();
  scheduleCheck(false, check);
  const cancel = scheduleCheck(true, check);
  vi.advanceTimersByTime(14_999);
  expect(check).not.toHaveBeenCalled();
  cancel?.();
  vi.advanceTimersByTime(30_000);
  expect(check).not.toHaveBeenCalled();
  scheduleCheck(true, check);
  vi.advanceTimersByTime(60_000);
  expect(check).toHaveBeenCalledTimes(1);
});

test("automatic and manual checks use the same source but only manual failures are shown", async () => {
  ipc.mockRejectedValue("GitHub 访问受限");
  expect((await checkUpdates(false)).message).toBe("");
  expect((await checkUpdates(true)).message).toBe("GitHub 访问受限");
  expect(ipc.mock.calls).toEqual([["check_for_updates"], ["check_for_updates"]]);
  ipc.mockResolvedValueOnce(null).mockResolvedValueOnce({ updateAvailable: false });
  expect((await checkUpdates(true)).message).toBe("暂未发布正式版。");
  expect((await checkUpdates(true)).message).toBe("未发现更新的正式版。");
});

test("a new release offers a manual download with escaped notes and no invented checksum", async () => {
  const release = {
    latestVersion: "2.3.1", updateAvailable: true, notes: "<img src=x> 更新说明",
    installerSha256: "a".repeat(64), pluginSha256: null,
  };
  ipc.mockResolvedValue(release);
  expect((await checkUpdates(false)).release).toEqual(release);
  expect((await checkUpdates(true)).release).toEqual(release);
  const card = renderToStaticMarkup(<UpdateCheck enabled disabled={false} onAlert={vi.fn()} onChange={vi.fn()}
    updates={{ release, checking: false, message: "", check: vi.fn() }} />);
  expect(card).toContain("v2.3.1");
  expect(card).toContain("前往下载");
  expect(card).toContain("&lt;img src=x&gt; 更新说明");
  expect(card).toContain(release.installerSha256);
  expect(card).toContain("未获取到校验值");
});
