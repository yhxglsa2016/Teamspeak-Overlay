import { invoke } from "@tauri-apps/api/core";
import type { VoiceDeltaEvent, VoiceSnapshot } from "../../../types/voice";
import { TALK_END_VISUAL_HOLD_MS } from "./seatAllocator";
import type { VoiceOverlayViewState } from "./voiceOverlayController";

interface FrameProbe {
  seq: number;
  receivedUs: number;
}

export type MeasuredDelta = VoiceDeltaEvent & { perfFrame?: FrameProbe };

// No WeakMap or frame callbacks are allocated before an instrumented delta arrives.
let pending: WeakMap<VoiceSnapshot, FrameProbe & { memberId: string }> | undefined;

export function tagTalkFrame(
  next: VoiceSnapshot,
  previous: VoiceSnapshot,
  delta: MeasuredDelta,
): void {
  const probe = delta.perfFrame;
  if (!probe) return;
  const member = previous.members.find(({ id }) => id === delta.memberId);
  if (
    member?.talkStatus !== "silent" ||
    (member.lastTalkEndedAtMs !== null &&
      delta.timestampMs - member.lastTalkEndedAtMs < TALK_END_VISUAL_HOLD_MS)
  ) return;
  pending ??= new WeakMap();
  pending.set(next, { ...probe, memberId: delta.memberId });
}

export function recordCommittedTalk(
  view: VoiceOverlayViewState | null,
  visible: boolean,
): (() => void) | undefined {
  if (!pending || !visible || !view?.snapshot || view.paused) return;
  const snapshot = view.snapshot;
  const probe = pending.get(snapshot);
  if (!probe || !view.slots.some(({ member }) => member.id === probe.memberId)) return;

  // React 已提交这次更新。首个 rAF 后的任务贴近该帧的绘制机会。
  let afterFrame: ReturnType<typeof setTimeout> | undefined;
  const frame = requestAnimationFrame(() => {
    afterFrame = setTimeout(() => {
      pending?.delete(snapshot);
      if (document.visibilityState !== "visible") return;
      const elapsedUs = Date.now() * 1000 - probe.receivedUs;
      if (Number.isSafeInteger(elapsedUs) && elapsedUs >= 0 && elapsedUs <= 5_000_000) {
        void invoke("record_perf_frame", { seq: probe.seq, elapsedUs }).catch(() => {
          console.warn("性能帧数据未写入");
        });
      }
    }, 0);
  });
  return () => {
    cancelAnimationFrame(frame);
    clearTimeout(afterFrame);
  };
}
