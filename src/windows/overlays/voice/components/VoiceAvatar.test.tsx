
import type { ComponentProps, ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChannelMember } from "../../../../types/voice";
import { AvatarContent, requestAvatar } from "./VoiceAvatar";
import { VoiceCapsule } from "./VoiceCapsule";

const mock = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => mock);

const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jS2kAAAAASUVORK5CYII=";
const VERSION = "av-0000000000000001";
const member: ChannelMember = {
  id: "mock:1:2", nickname: "Alice", isSelf: false, talkStatus: "silent",
  inputMuted: false, outputMuted: false, inputHardwareDisabled: false, away: false,
  isRecording: false, prioritySpeaker: false, talkStartedAtMs: null,
  lastTalkEndedAtMs: null, avatarHash: null, avatarUrl: null,
};

describe("语音胶囊头像", () => {
  beforeEach(() => mock.invoke.mockReset());

  it("Mock、编辑态和有图胶囊沿用同一 18px 圆形槽位及 26px 行高", () => {
    for (const [avatarUrl, talkStatus] of [[null, "silent"], [null, "talking"], [PNG, "talking"]] as const) {
      const markup = renderToStaticMarkup(<VoiceCapsule member={{ ...member, avatarUrl }} talkStatus={talkStatus} />);
      expect(markup).toContain("width:18px;height:18px;flex-shrink:0;border-radius:50%");
      expect(markup).toContain("height:26px");
      expect(markup).toContain("visibility:visible\">A</span>");
      if (avatarUrl) {
        expect(markup).toContain("object-fit:cover;visibility:hidden");
        expect(markup).toContain('width="18" height="18"');
      } else {
        expect(markup).not.toContain("<img");
      }
    }
    expect(mock.invoke).not.toHaveBeenCalled();
  });

  it("onLoad 显示图片，onError 恢复首字母并移除图片", () => {
    const props = { url: PNG, glyph: "A", state: "loading", setState: vi.fn() } as const;
    const fragment = AvatarContent(props) as ReactElement<{
      children: [ReactElement, ReactElement<ComponentProps<"img">>];
    }>;
    const image = fragment.props.children[1];
    image.props.onLoad?.({} as Parameters<NonNullable<ComponentProps<"img">["onLoad"]>>[0]);
    expect(props.setState).toHaveBeenLastCalledWith("ready");
    const ready = renderToStaticMarkup(<AvatarContent {...props} state="ready" />);
    expect(ready).toContain("object-fit:cover;visibility:visible");
    expect(ready).toContain("visibility:hidden\">A</span>");
    image.props.onError?.({} as Parameters<NonNullable<ComponentProps<"img">["onError"]>>[0]);
    expect(props.setState).toHaveBeenLastCalledWith("failed");
    const failed = renderToStaticMarkup(<AvatarContent {...props} state="failed" />);
    expect(failed).toContain("visibility:visible\">A</span>");
    expect(failed).not.toContain("<img");
  });

  it("合并在途请求，IPC 失败、缓存缺失或非法 URL 返回空值", async () => {
    mock.invoke.mockResolvedValueOnce(PNG);
    const first = requestAvatar(VERSION);
    expect(requestAvatar(VERSION)).toBe(first);
    await expect(first).resolves.toBe(PNG);
    expect(mock.invoke).toHaveBeenCalledExactlyOnceWith("get_local_avatar", { avatarHash: VERSION });

    mock.invoke.mockRejectedValueOnce(new Error()).mockResolvedValueOnce(null).mockResolvedValueOnce("https://invalid.example/avatar.png");
    for (let attempt = 0; attempt < 3; attempt += 1) {
      await expect(requestAvatar(VERSION)).resolves.toBeNull();
    }
    await expect(requestAvatar("../avatar.png")).resolves.toBeNull();
    expect(mock.invoke).toHaveBeenCalledTimes(4);
  });
});
