import { invoke } from "@tauri-apps/api/core";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";
import { version } from "../../../src-tauri/tauri.conf.json";
import { AboutProject, openProjectLink, SettingsBrand } from "./ProjectInfo";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

test("sidebar link has an accessible name and the same hover hint", () => {
  const brand = renderToStaticMarkup(<SettingsBrand onAlert={vi.fn()} />);
  expect(brand).toContain('aria-label="访问 GitHub 项目主页"');
  expect(brand).toContain('title="访问 GitHub 项目主页"');
});

test("about displays the desktop version, author and both project actions", () => {
  const about = renderToStaticMarkup(<AboutProject onAlert={vi.fn()} />);
  expect(about).toContain(`版本 ${version}`);
  expect(about).toContain("作者 yhxglsa2016");
  expect(about).toContain("访问 GitHub");
  expect(about).toContain("查看问题");
});

test("only named targets are sent to the native command and failures are readable", async () => {
  const alert = vi.fn();
  const ipc = vi.mocked(invoke);
  ipc.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("ShellExecuteW"));
  await openProjectLink("repository", alert);
  expect(alert).not.toHaveBeenCalled();
  await openProjectLink("issues", alert);
  expect(ipc.mock.calls).toEqual([
    ["open_project_link", { target: "repository" }],
    ["open_project_link", { target: "issues" }],
  ]);
  expect(alert).toHaveBeenCalledExactlyOnceWith("无法打开 GitHub，请检查系统默认浏览器设置。");
});
