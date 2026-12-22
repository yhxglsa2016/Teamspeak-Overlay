import { bilingual } from "../../../i18n/locale";
import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { OverlayAlign } from "../../../types/config";
import {
  OVERLAY_STATE_EVENT,
  type OverlayStateSnapshot,
  type VoiceOverlayRuntimeState,
} from "../../../types/overlay";
import { EDIT_PLACEHOLDER_MEMBERS, shouldShowEditPlaceholders } from "./editPlaceholders";
import {
  DEFAULT_ACTIVITY_TOP_THRESHOLD_PX,
  type ActivityFeedDirection,
} from "./activityFeed";
import { ActivityFeed } from "./components/ActivityFeed";
import { ExtraServersSummary } from "./components/ExtraServersSummary";
import { OverflowBadge } from "./components/OverflowBadge";
import { VoiceCapsule } from "./components/VoiceCapsule";
import { VoiceGroupHeader } from "./components/VoiceGroupHeader";
import { tauriVoiceCollectionTransport } from "./voiceTransport";
import { recordCommittedTalk } from "./voicePerf";
import {
  DEFAULT_VOICE_OVERLAY_SETTINGS,
  VoiceOverlayController,
  type VoiceOverlaySettings,
  type VoiceOverlayViewState,
} from "./voiceOverlayController";
import { bootstrapVoiceOverlay } from "./voiceBootstrap";
import {
  BELOW_ACTIVITY_RESERVED_HEIGHT_PX,
  EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX,
  GROUP_GAP_PX,
  GROUP_HEADER_MEMBER_GAP_PX,
  GROUP_OVERFLOW_RESERVED_HEIGHT_PX,
} from "./multiServerLayout";
import {
  ABOVE_ACTIVITY_SLOT_HEIGHT_PX,
  EDIT_BUTTON_HEIGHT_PX,
  EDIT_BUTTON_WIDTH_PX,
  EDIT_HEADER_GAP_PX,
  EDIT_HEADER_HEIGHT_PX,
  EDIT_HEADER_TOTAL_HEIGHT_PX,
  EDIT_HEADER_WIDTH_PX,
  EDIT_SURFACE_PADDING_PX,
  computeVoiceTopOffsetLogical,
  measureUnscaledContentSize,
  resolveEditSurfaceStyle,
} from "./voiceOverlayLayout";
import "./activityFeed.css";

const CONTENT_SIZE_DELAY_MS = 16;

export function scheduleVoiceContentMeasurement(
  timer: { current: ReturnType<typeof setTimeout> | null },
  measure: () => void,
): void {
  if (timer.current !== null) return;
  timer.current = setTimeout(() => {
    timer.current = null;
    measure();
  }, CONTENT_SIZE_DELAY_MS);
}

function settingsFromRuntime(state: VoiceOverlayRuntimeState): VoiceOverlaySettings {
  return {
    locked: state.locked,
    actuallyVisible: state.actuallyVisible,
    hasValidData: state.hasValidData,
    logicalY: state.logicalY,
    workAreaLogicalHeight: state.workAreaLogicalHeight,
    multiLayoutGeometry: state.multiLayoutGeometry ?? undefined,
    maxVisibleUsers: state.maxVisibleUsers,
    activityFeedEnabled: state.activityFeedEnabled,
    activityFeedDurationSec: state.activityFeedDurationSec,
    accentColor: state.accentColor,
    align: state.align,
    bgOpacity: state.bgOpacity,
    scale: state.scale,
  };
}

function clampScale(value: number): number {
  if (!Number.isFinite(value)) return 1;
  return Math.min(1.5, Math.max(0.75, value));
}

export function VoiceOverlay({ windowHandle }: { windowHandle: WebviewWindow }) {
  const [voiceState, setVoiceState] = useState<VoiceOverlayRuntimeState | null>(null);
  const [collectionHasValidData, setCollectionHasValidData] = useState(false);
  const [viewState, setViewState] = useState<VoiceOverlayViewState | null>(null);
  const controllerRef = useRef<VoiceOverlayController | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const lastSizeRef = useRef<{
    width: number;
    height: number;
    topOffsetLogical: number;
    layoutGeneration?: number;
  } | null>(null);
  const sizeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const topOffsetRef = useRef(0);
  const scaleRef = useRef(1);
  const layoutRequestRef = useRef<{ ready: boolean; generation?: number }>({ ready: true });
  const [belowFeedRenderedCount, setBelowFeedRenderedCount] = useState(0);
  const handleBelowFeedRendered = useCallback((count: number) => {
    setBelowFeedRenderedCount((previous) => (previous === count ? previous : count));
  }, []);

  useEffect(() => {
    let disposed = false;

    const controller = new VoiceOverlayController({
      collectionTransport: tauriVoiceCollectionTransport,
      settings: { ...DEFAULT_VOICE_OVERLAY_SETTINGS, actuallyVisible: false },
      onState: (state) => {
        if (!disposed) setViewState(state);
      },
      onCollectionState: (state) => setCollectionHasValidData(state.hasValidData),
      onError: () => console.error("语音状态事件订阅失败"),
    });
    controllerRef.current = controller;

    const bootstrap = bootstrapVoiceOverlay({
      verifyTransparentSurface: () => {
        // Hidden WebView can throttle animation frames; verify transparent styles right after mount.
        for (const element of [document.documentElement, document.body]) {
          if (getComputedStyle(element).backgroundColor !== "rgba(0, 0, 0, 0)") {
            throw new Error("悬浮窗页面透明样式尚未就绪");
          }
        }
      },
      listenOverlayState: (onVoiceState) =>
        windowHandle.listen<OverlayStateSnapshot>(OVERLAY_STATE_EVENT, ({ payload }) => {
          onVoiceState(payload.voice);
        }),
      startVoiceSync: () => controller.start(),
      invokeOverlayReady: () => invoke<OverlayStateSnapshot>("overlay_ready"),
      onOverlayState: (voice) => {
        if (disposed) return;
        setVoiceState(voice);
        controller.setOverlayState(settingsFromRuntime(voice));
      },
      onError: (step) => {
        console.error(`语音悬浮窗初始化步骤(${step})失败，将按退避策略重试`);
      },
    });

    return () => {
      disposed = true;
      bootstrap.dispose();
      controller.dispose();
      controllerRef.current = null;
    };
  }, [windowHandle]);

  const locked = voiceState?.locked ?? true;
  const hasValidData = collectionHasValidData;
  const accent = voiceState?.accentColor ?? "#22C55E";
  const bgOpacity = voiceState?.bgOpacity ?? 0.58;
  const alignRight = voiceState?.align === "right";
  const flushLeft = locked && !alignRight && voiceState?.logicalX === 0;
  const align: OverlayAlign = alignRight ? "right" : "left";
  const scale = clampScale(voiceState?.scale ?? 1);
  const paused = voiceState ? !voiceState.actuallyVisible : true;
  const committedView = useRef<VoiceOverlayViewState | null>(null);
  useLayoutEffect(() => {
    committedView.current = paused ? null : viewState;
    const cleanup = recordCommittedTalk(viewState, !paused, () => committedView.current);
    return () => {
      committedView.current = null;
      cleanup?.();
    };
  }, [viewState, paused]);

  const multiServer = viewState?.multiServer === true;
  const multiGeneration = voiceState?.multiLayoutGeometry?.generation;
  layoutRequestRef.current = {
    ready: multiServer
      ? multiGeneration !== undefined && viewState?.layoutGeneration === multiGeneration
      : multiGeneration === undefined,
    generation: multiGeneration,
  };
  const groups = multiServer ? (viewState?.groups ?? []) : [];
  const slots = viewState?.slots ?? [];
  const hasLiveMembers = multiServer ? groups.length > 0 : slots.length > 0;
  const reservePlaceholders = shouldShowEditPlaceholders(false, hasValidData || hasLiveMembers);
  const showMembers = hasLiveMembers;
  const hiddenCount = viewState?.hiddenCount ?? 0;
  const hiddenTalkingCount = viewState?.hiddenTalkingCount ?? 0;
  const activityItems = viewState?.activityItems ?? [];
  const fallbackDirection: ActivityFeedDirection =
    (voiceState?.logicalY ?? 0) >= Math.max(DEFAULT_ACTIVITY_TOP_THRESHOLD_PX,
      ABOVE_ACTIVITY_SLOT_HEIGHT_PX + EDIT_SURFACE_PADDING_PX) * scale
      ? "above"
      : "below";
  const feedDirection: ActivityFeedDirection =
    viewState?.activityDirection ?? fallbackDirection;
  const activityFeedEnabled = voiceState?.activityFeedEnabled ?? true;
  const showActivityFeed =
    activityFeedEnabled && (viewState?.showActivityFeed ?? true);
  const hasAboveActivitySlot = showActivityFeed && feedDirection === "above";
  const topOffsetLogical = computeVoiceTopOffsetLogical({
    activityFeedEnabled: showActivityFeed,
    feedDirection,
  });
  const feedSessionId = multiServer
    ? (viewState?.feedSessionId ?? null)
    : (viewState?.sessionId ?? null);
  topOffsetRef.current = topOffsetLogical;
  scaleRef.current = scale;

  const scheduleContentSizeSync = useCallback(() => {
    scheduleVoiceContentMeasurement(sizeTimerRef, () => {
      const element = contentRef.current;
      const { ready, generation: layoutGeneration } = layoutRequestRef.current;
      if (!element || !ready) return;
      // The multiserver layout has integer CSS dimensions. Reading it before
      // transform avoids rounding a float such as 216.00001 up by a full DIP.
      const { width, height } = layoutGeneration === undefined
        ? measureUnscaledContentSize(element, scaleRef.current)
        : { width: element.offsetWidth, height: element.offsetHeight };
      if (width <= 0 || height <= 0) return;
      const topOffsetLogical = topOffsetRef.current;
      const last = lastSizeRef.current;
      if (
        last &&
        last.width === width &&
        last.height === height &&
        last.topOffsetLogical === topOffsetLogical &&
        last.layoutGeneration === layoutGeneration
      ) {
        return;
      }
      const measurement = { width, height, topOffsetLogical, layoutGeneration };
      lastSizeRef.current = measurement;
      void invoke("set_voice_overlay_content_size", {
        logicalWidth: width,
        logicalHeight: height,
        topOffsetLogical,
        layoutGeneration,
      }).catch(() => {
        if (lastSizeRef.current === measurement) lastSizeRef.current = null;
        console.error("同步语音悬浮窗内容尺寸失败");
      });
    });
  }, []);

  useEffect(() => {
    scheduleContentSizeSync();
  }, [
    alignRight,
    showMembers,
    reservePlaceholders,
    activityItems.length,
    feedDirection,
    showActivityFeed,
    topOffsetLogical,
    scale,
    belowFeedRenderedCount,
    slots.length,
    hiddenCount,
    multiServer,
    multiGeneration,
    viewState,
    scheduleContentSizeSync,
  ]);

  useEffect(() => {
    const element = contentRef.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => scheduleContentSizeSync());
    observer.observe(element);
    return () => observer.disconnect();
  }, [scheduleContentSizeSync]);

  useEffect(
    () => () => {
      if (sizeTimerRef.current !== null) clearTimeout(sizeTimerRef.current);
      sizeTimerRef.current = null;
    },
    [],
  );

  function handleQuickLock() {
    void invoke<OverlayStateSnapshot>("lock_voice_overlay").then(
      (snapshot) => {
        setVoiceState(snapshot.voice);
        controllerRef.current?.setOverlayState(settingsFromRuntime(snapshot.voice));
      },
      () => console.error("快捷锁定语音悬浮窗失败"),
    );
  }

  const memberListClassName = `flex flex-col gap-[2px] ${alignRight ? "items-end" : "items-start"}`;
  const memberListStyle = { width: "max-content" } as const;

  return (
    <main
      className="voice-overlay-surface relative box-border h-screen w-screen select-none overflow-hidden"
      data-locked={locked}
      data-paused={paused}
    >
      <div
        ref={contentRef}
        style={{
          position: "absolute",
          top: 0,
          left: 0,
          boxSizing: "content-box",
          width: "max-content",
          display: "flex",
          flexDirection: "column",
          alignItems: alignRight ? "flex-end" : "flex-start",
          transform: `scale(${scale})`,
          transformOrigin: "top left",
        }}
      >
        {hasAboveActivitySlot && (
          <div
            data-testid="voice-activity-above-slot"
            aria-hidden={!locked}
            style={{
              position: "absolute",
              top: EDIT_SURFACE_PADDING_PX,
              insetInline: flushLeft ? 0 : EDIT_SURFACE_PADDING_PX,
              visibility: locked ? "visible" : "hidden",
              pointerEvents: "none",
              height: ABOVE_ACTIVITY_SLOT_HEIGHT_PX,
              display: "flex",
              flexDirection: "column",
              justifyContent: "flex-end",
              alignItems: alignRight ? "flex-end" : "flex-start",
            }}
          >
            <ActivityFeed
              items={activityItems}
              direction="above"
              align={align}
              paused={paused}
              enabled={showActivityFeed}
              sessionId={feedSessionId}
            />
          </div>
        )}

        <div
          style={{
            boxSizing: "content-box",
            width: multiServer ? EDIT_HEADER_WIDTH_PX : "max-content",
            // The header and its gap end at the same Y as the above-feed slot.
            marginTop: topOffsetLogical - EDIT_HEADER_TOTAL_HEIGHT_PX,
            // Keep the measured width and the unlocked header hit area unchanged.
            padding: flushLeft
              ? `${EDIT_SURFACE_PADDING_PX}px ${2 * EDIT_SURFACE_PADDING_PX}px ${EDIT_SURFACE_PADDING_PX}px 0`
              : EDIT_SURFACE_PADDING_PX,
            display: "flex",
            flexDirection: "column",
            alignItems: alignRight ? "flex-end" : "flex-start",
            ...(!locked ? resolveEditSurfaceStyle(accent) : undefined),
          }}
        >
          <header
            inert={locked}
            className="voice-edit-header flex shrink-0 items-center justify-between gap-1.5 rounded-full bg-black/75 text-[10.5px] text-white/90"
            style={{
              boxSizing: "border-box",
              alignSelf: "flex-start",
              width: EDIT_HEADER_WIDTH_PX,
              height: EDIT_HEADER_HEIGHT_PX,
              marginBottom: EDIT_HEADER_GAP_PX,
              paddingLeft: 8,
              paddingRight: 0,
            }}
          >
            <span className="truncate font-medium">{bilingual("拖动语音悬浮窗", "Drag voice overlay")}</span>
            <button
              type="button"
              onClick={handleQuickLock}
              style={{
                width: EDIT_BUTTON_WIDTH_PX,
                height: EDIT_BUTTON_HEIGHT_PX,
              }}
              className="flex shrink-0 items-center justify-center rounded-full bg-white/15 text-[10px] font-medium text-white hover:bg-white/25"
            >
              {bilingual("锁定位置", "Lock")}
            </button>
          </header>

          {reservePlaceholders && (
            <ul
              className={memberListClassName + " voice-edit-placeholders"}
              style={memberListStyle}
              aria-hidden={locked}
              aria-label={bilingual("编辑态占位成员", "Sample members")}
            >
              {EDIT_PLACEHOLDER_MEMBERS.map((member, index) => (
                <VoiceCapsule
                  key={member.id}
                  member={{ ...member, nickname: bilingual(member.nickname,
                    ["Leader Alpha", "Assault Bravo", "Support Charlie", "Scout Delta"][index] ?? member.nickname) }}
                  align={align}
                  accentColor={accent}
                  bgOpacity={bgOpacity}
                />
              ))}
            </ul>
          )}

          {showMembers && !multiServer && (
            <ul
              className={memberListClassName}
              style={memberListStyle}
              aria-label={bilingual("频道成员", "Channel members")}
            >
              {slots.map((seat) => (
                <VoiceCapsule
                  key={seat.member.id}
                  member={seat.member}
                  talkStatus={seat.visualTalkStatus}
                  align={align}
                  accentColor={accent}
                  bgOpacity={bgOpacity}
                />
              ))}
            </ul>
          )}

          {showMembers && !multiServer && hiddenCount > 0 && (
            <OverflowBadge
              hiddenCount={hiddenCount}
              hiddenTalkingCount={hiddenTalkingCount}
              align={align}
              accentColor={accent}
              bgOpacity={bgOpacity}
            />
          )}

          {showMembers && multiServer && (
            <div
              data-testid="voice-multi-server-groups"
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: alignRight ? "flex-end" : "flex-start",
                width: "max-content",
              }}
            >
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: GROUP_GAP_PX,
                  alignItems: alignRight ? "flex-end" : "flex-start",
                  width: "max-content",
                }}
              >
                {groups.map((group) => (
                  <section
                    key={group.keyId}
                    data-testid="voice-group"
                    data-group-key={group.keyId}
                    data-reconnecting={group.reconnecting ? "true" : undefined}
                    data-capacity={group.capacity}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      alignItems: alignRight ? "flex-end" : "flex-start",
                      width: "max-content",
                    }}
                  >
                    <VoiceGroupHeader
                      label={group.label}
                      micEvidence={group.micEvidence}
                      reconnecting={group.reconnecting}
                      align={align}
                      accentColor={accent}
                    />
                    <div aria-hidden="true" style={{ height: GROUP_HEADER_MEMBER_GAP_PX, flexShrink: 0 }} />
                    {group.reconnecting ? (
                      <div
                        data-testid="voice-group-reconnecting"
                        style={{
                          boxSizing: "border-box",
                          height: group.reservedRowsHeightPx,
                          minWidth: 104,
                          width: "fit-content",
                          padding: "0 10px",
                          borderRadius: 10,
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "center",
                          fontSize: 11,
                          lineHeight: 1,
                          color: "rgba(255, 255, 255, 0.68)",
                          background: "rgba(10, 12, 16, 0.48)",
                          border: "1px solid rgba(255, 255, 255, 0.06)",
                        }}
                      >
                        {bilingual("重连中", "Reconnecting")}
                      </div>
                    ) : (
                      <div style={{ height: group.reservedRowsHeightPx, width: "max-content" }}>
                        <ul
                          className={memberListClassName}
                          style={memberListStyle}
                          aria-label={`${group.label} ${bilingual("频道成员", "Channel members")}`}
                        >
                          {group.slots.map((seat) => (
                            <VoiceCapsule
                              key={seat.member.id}
                              member={seat.member}
                              talkStatus={seat.visualTalkStatus}
                              align={align}
                              accentColor={accent}
                              bgOpacity={bgOpacity}
                            />
                          ))}
                        </ul>
                      </div>
                    )}
                    {!viewState?.extreme && (
                      <div style={{ height: GROUP_OVERFLOW_RESERVED_HEIGHT_PX, display: "flex", flexDirection: "column" }}>
                        {!group.reconnecting && group.hiddenCount > 0 && (
                          <OverflowBadge
                            hiddenCount={group.hiddenCount}
                            hiddenTalkingCount={group.hiddenTalkingCount}
                            align={align}
                            accentColor={accent}
                            bgOpacity={bgOpacity}
                          />
                        )}
                      </div>
                    )}
                  </section>
                ))}
              </div>
              {viewState?.reserveEmptySummary && (
                <div aria-hidden style={{ height: EXTRA_SERVERS_SUMMARY_RESERVED_HEIGHT_PX }} />
              )}
              {(viewState?.overflowServerCount ?? 0) > 0 && (
                <ExtraServersSummary
                  count={viewState?.overflowServerCount ?? 0}
                  align={align}
                  bgOpacity={bgOpacity}
                />
              )}
            </div>
          )}

          {showActivityFeed && feedDirection === "below" && multiServer && showMembers && (
            <div style={{ height: BELOW_ACTIVITY_RESERVED_HEIGHT_PX, width: "max-content", visibility: locked ? "visible" : "hidden" }}>
              <ActivityFeed
                items={activityItems}
                direction="below"
                align={align}
                paused={paused}
                enabled={showActivityFeed}
                sessionId={feedSessionId}
              />
            </div>
          )}
          {showActivityFeed && feedDirection === "below" && !multiServer && (
            <ActivityFeed
              items={activityItems}
              direction="below"
              align={align}
              paused={paused}
              enabled={showActivityFeed}
              sessionId={feedSessionId}
              onRenderedCountChange={handleBelowFeedRendered}
            />
          )}
        </div>
      </div>
    </main>
  );
}
