import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";

import { CloseBehaviorDialog, SettingsAlert } from "./SettingsDialog";

test("offers both close actions and leaves remembering opt-in", () => {
  const markup = renderToStaticMarkup(
    <CloseBehaviorDialog busy={false} onDismiss={vi.fn()} onChoose={vi.fn()} />,
  );
  expect(markup).toContain("<dialog");
  expect(markup).toContain("关闭设置窗口后，要让悬浮窗继续运行吗？");
  expect(markup).toContain("最小化到托盘");
  expect(markup).toContain("退出软件");
  expect(markup).toContain("记住我的选择，不再提示");
  expect(markup).toContain('type="checkbox"');
  expect(markup).not.toContain('checked=""');
});

test.each(["warning", "error"] as const)("renders %s feedback as an accessible dialog", (tone) => {
  const markup = renderToStaticMarkup(
    <SettingsAlert tone={tone} message="端口已被占用" onDismiss={vi.fn()} />,
  );
  expect(markup).toContain('role="alertdialog"');
  expect(markup).toContain("aria-describedby");
  expect(markup).toContain("端口已被占用");
  expect(markup).toContain("知道了");
  expect(markup).not.toContain("settings-banner");
});
