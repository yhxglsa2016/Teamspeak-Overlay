
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState, type CSSProperties } from "react";
import type { ChannelMember } from "../../../../types/voice";
import { computeAvatarGradient, extractAvatarGlyph } from "./textSanitizer";

const PNG_PREFIX = "data:image/png;base64,";
const MAX_URL_LENGTH = PNG_PREFIX.length + Math.ceil((32 * 1024) / 3) * 4;
const pending = new Map<string, Promise<string | null>>();

function localPng(value: unknown): string | null {
  return typeof value === "string" && value.length <= MAX_URL_LENGTH &&
    /^data:image\/png;base64,iVBORw0KGgo[A-Za-z0-9+/]*={0,2}$/.test(value)
    ? value
    : null;
}

export function requestAvatar(version: string): Promise<string | null> {
  const existing = pending.get(version);
  if (existing) return existing;
  if (!/^av-[0-9a-f]{16}$/.test(version) || pending.size >= 32) return Promise.resolve(null);
  const request = Promise.resolve()
    .then(() => invoke<string | null>("get_local_avatar", { avatarHash: version }))
    .then(localPng, () => null)
    .finally(() => pending.delete(version));
  pending.set(version, request);
  return request;
}

type AvatarImageState = "loading" | "ready" | "failed";

export function AvatarContent({ url, glyph, state, setState }: {
  url: string | null;
  glyph: string;
  state: AvatarImageState;
  setState: (state: AvatarImageState) => void;
}) {
  return (
    <>
      <span style={{ visibility: state === "ready" && url ? "hidden" : "visible" }}>{glyph}</span>
      {url && state !== "failed" && (
        <img
          src={url}
          alt=""
          draggable={false}
          width={18}
          height={18}
          style={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            objectFit: "cover",
            visibility: state === "ready" ? "visible" : "hidden",
          }}
          onLoad={() => setState("ready")}
          onError={() => setState("failed")}
        />
      )}
    </>
  );
}

export function VoiceAvatar({ member, style }: { member: ChannelMember; style: CSSProperties }) {
  const explicitUrl = localPng(member.avatarUrl);
  const version = member.avatarHash;
  const [fetchedUrl, setFetchedUrl] = useState<string | null>(null);
  const [state, setState] = useState<AvatarImageState>("loading");

  useEffect(() => {
    if (explicitUrl || !version) return;
    let active = true;
    void requestAvatar(version).then((url) => {
      if (active) setFetchedUrl(url);
    });
    return () => { active = false; };
  }, [explicitUrl, version]);

  return (
    <span
      aria-hidden="true"
      className="shrink-0 overflow-hidden rounded-full"
      style={{ ...style, position: "relative", background: computeAvatarGradient(member.nickname) }}
    >
      <AvatarContent
        url={explicitUrl ?? fetchedUrl}
        glyph={extractAvatarGlyph(member.nickname)}
        state={state}
        setState={setState}
      />
    </span>
  );
}
