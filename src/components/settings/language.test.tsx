import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, test, vi } from "vitest";
import { setLocale } from "../../i18n";
import { settingsEn } from "../../i18n/settings";
import { createDefaultConfig } from "../../types/config";
import { VoiceOverlayPage } from "./VoiceOverlayPage";
import { CloseBehaviorDialog } from "./SettingsDialog";
import { describeActiveSource } from "./settingsModel";

afterEach(() => setLocale("zh-CN"));

test("English messages preserve all interpolation parameters", () => {
  const params = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();
  for (const [source, target] of Object.entries(settingsEn)) {
    expect(params(target), source).toEqual(params(source));
    expect(target, source).not.toMatch(/[一-龥]/);
  }
});

test("English voice settings and close dialog include accessible labels and live values", () => {
  const config = createDefaultConfig();
  config.overlays.voice.multiServer.enabled = true;
  const render = () => renderToStaticMarkup(
    <>
      <VoiceOverlayPage config={config} overlay={null} busy={false} onSetVisible={vi.fn()}
        onSetLocked={vi.fn()} onResetPosition={vi.fn()} onRecoverTopmost={vi.fn()}
        onAlert={vi.fn()} onVoicePatch={vi.fn()} />
      <CloseBehaviorDialog busy={false} onDismiss={vi.fn()} onChoose={vi.fn()} />
    </>,
  );
  setLocale("en-US");
  const markup = render();
  expect(markup).toContain("Voice overlay");
  expect(markup).toContain("Minimize to tray");
  expect(markup).toContain("members");
  expect(markup).not.toMatch(/[一-龥]|\{\d+\}/);
  expect(describeActiveSource(null).detail).toBe("Checking client connections…");
  setLocale("zh-CN");
  expect(render()).toContain("最小化到托盘");
});
