import { invoke } from "@tauri-apps/api/core";
import type { VoiceCollectionDeltaEvent, VoiceCollectionGroup, VoiceDeltaEvent, VoiceSnapshot } from "../../../types/voice";
import { TALK_END_VISUAL_HOLD_MS, type AllocatedSeat } from "./seatAllocator";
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

export type MeasuredCollectionDelta = VoiceCollectionDeltaEvent & { perfFrame?: FrameProbe };

export interface CollectionTalkFrame extends FrameProbe {
  memberId: string;
  scheduled: boolean;
  finished: boolean;
}

// An applied group object binds the sample to its connection, admission and cursor.
let collectionPending: WeakMap<VoiceCollectionGroup, CollectionTalkFrame[]> | undefined;

export function tagCollectionTalkFrames(
  next: VoiceCollectionGroup,
  previous: VoiceCollectionGroup,
  delta: MeasuredCollectionDelta,
): void {
  const carried = collectionPending?.get(previous);
  const probe = delta.perfFrame;
  if (!probe && !carried) return;
  const frames = carried?.filter((frame) => !frame.finished &&
    next.snapshot.members.some(({ id, talkStatus }) => id === frame.memberId && talkStatus === "talking")) ?? [];
  const member = previous.snapshot.members.find(({ id }) => id === delta.memberId);
  if (probe && delta.kind === "talk_changed" && delta.patch?.talkStatus === "talking" &&
    member?.talkStatus === "silent" && (member.lastTalkEndedAtMs === null ||
      delta.timestampMs - member.lastTalkEndedAtMs >= TALK_END_VISUAL_HOLD_MS)) {
    frames.push({ ...probe, memberId: member.id, scheduled: false, finished: false });
  }
  if (frames.length) {
    collectionPending ??= new WeakMap();
    collectionPending.set(next, frames);
  }
}

export function collectionTalkFrames(
  group: VoiceCollectionGroup,
  slots: readonly AllocatedSeat[],
): CollectionTalkFrame[] | undefined {
  return collectionPending?.get(group)?.filter((frame) => !frame.finished &&
    slots.some(({ member, visualTalkStatus }) =>
      member.id === frame.memberId && visualTalkStatus === "talking"));
}

export function discardCollectionTalkFrames(group: VoiceCollectionGroup): void {
  collectionPending?.delete(group);
}

function recordFrame(probe: FrameProbe): void {
  if (document.visibilityState !== "visible") return;
  const elapsedUs = Date.now() * 1000 - probe.receivedUs;
  if (Number.isSafeInteger(elapsedUs) && elapsedUs >= 0 && elapsedUs <= 5_000_000) {
    void invoke("record_perf_frame", { seq: probe.seq, elapsedUs }).catch(() => {
      console.warn("性能帧数据未写入");
    });
  }
}

export function recordCommittedTalk(
  view: VoiceOverlayViewState | null,
  visible: boolean,
  currentView: () => VoiceOverlayViewState | null = () => view,
): (() => void) | undefined {
  if (!visible || !view || view.paused) return;
  for (const probe of view.collectionFrames ?? []) {
    if (probe.scheduled) continue;
    probe.scheduled = true;
    requestAnimationFrame(() => setTimeout(() => {
      probe.finished = true;
      if (currentView()?.collectionFrames?.includes(probe)) recordFrame(probe);
    }, 0));
  }
  if (!pending || !view.snapshot) return;
  const snapshot = view.snapshot;
  const probe = pending.get(snapshot);
  if (!probe || !view.slots.some(({ member }) => member.id === probe.memberId)) return;

  let afterFrame: ReturnType<typeof setTimeout> | undefined;
  const frame = requestAnimationFrame(() => {
    afterFrame = setTimeout(() => {
      pending?.delete(snapshot);
      recordFrame(probe);
    }, 0);
  });
  return () => {
    cancelAnimationFrame(frame);
    clearTimeout(afterFrame);
  };
}
