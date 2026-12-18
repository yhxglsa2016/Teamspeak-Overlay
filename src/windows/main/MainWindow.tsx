import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import {
  OVERLAY_STATE_EVENT,
  type OverlayStateSnapshot,
  type VoiceOverlayRuntimeState,
} from "../../types/overlay";

const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function cycleMatches(state: VoiceOverlayRuntimeState, locked: boolean): boolean {
  const expectedVisible = locked ? state.userVisible && state.hasValidData : state.userVisible;
  return (
    state.locked === locked &&
    state.transparent === locked &&
    state.layered === locked &&
    state.actuallyVisible === expectedVisible &&
    state.noActivate &&
    state.toolWindow &&
    !state.appWindow
  );
}

export function MainWindow({ windowHandle }: { windowHandle: WebviewWindow }) {
  const [snapshot, setSnapshot] = useState<OverlayStateSnapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    async function refresh() {
      try {
        const current = await invoke<OverlayStateSnapshot>("get_overlay_state");
        if (!disposed) setSnapshot(current);
      } catch (cause) {
        if (!disposed) setError(String(cause));
      }
    }

    async function connect() {
      unlisten = await windowHandle.listen<OverlayStateSnapshot>(
        OVERLAY_STATE_EVENT,
        ({ payload }) => {
          if (!disposed) setSnapshot(payload);
        },
      );
      if (disposed) {
        unlisten();
        return;
      }
      await refresh();
    }

    void connect().catch((cause: unknown) => {
      if (!disposed) setError(String(cause));
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [windowHandle]);

  async function runAction(action: () => Promise<OverlayStateSnapshot>, okText?: string) {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const next = await action();
      setSnapshot(next);
      if (okText) setMessage(okText);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function runLockStress() {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      let current = await invoke<OverlayStateSnapshot>("get_overlay_state");
      if (!current.voice.userVisible) {
        current = await invoke<OverlayStateSnapshot>("set_voice_overlay_visible", {
          visible: true,
        });
      }
      if (!current.voice.locked) {
        current = await invoke<OverlayStateSnapshot>("set_voice_overlay_locked", { locked: true });
      }
      const initialActivations = current.voice.activations;
      for (let i = 1; i <= 100; i++) {
        const locked = i % 2 === 0;
        current = await invoke<OverlayStateSnapshot>("set_voice_overlay_locked", { locked });
        await delay(25);
        current = await invoke<OverlayStateSnapshot>("get_overlay_state");
        setSnapshot(current);
        if (!cycleMatches(current.voice, locked) || current.voice.activations !== initialActivations) {
          throw new Error(
            `第 ${i} 次切换校验异常（exStyle=${current.voice.exStyle}, activations=${current.voice.activations}）`,
          );
        }
        setMessage(`已核对 ${i} / 100 次`);
      }
      setMessage("100 / 100 次锁定切换通过，已恢复锁定穿透");
    } catch (cause) {
      setError(String(cause));
      try {
        const recovered = await invoke<OverlayStateSnapshot>("set_voice_overlay_locked", {
          locked: true,
        });
        setSnapshot(recovered);
      } catch {
        // Keep original error visible.
      }
    } finally {
      setBusy(false);
    }
  }

  const voice = snapshot?.voice;
  const controlsDisabled = busy || !voice?.ready;

  return (
    <div className="grid min-h-screen grid-cols-[212px_minmax(0,1fr)] bg-[#202020] text-[#F9FAFB]">
      <aside className="px-3 py-6" aria-label="设置导航">
        <p className="px-3 text-base font-semibold">TeamSpeak Overlay</p>
        <nav className="mt-6" aria-label="设置页面">
          <a
            href="#overlay-manager"
            aria-current="page"
            className="relative flex h-9 items-center rounded-[5px] bg-white/[0.07] pl-4 text-[13px] before:absolute before:inset-y-[9px] before:left-0 before:w-[3px] before:rounded-full before:bg-[#22C55E]"
          >
            多悬浮窗管理
          </a>
        </nav>
      </aside>
      <main
        id="overlay-manager"
        className="mt-2 rounded-tl-lg border-t border-l border-white/[0.06] bg-[#272727] px-6 py-5"
      >
        <h1 className="text-2xl font-semibold">多悬浮窗管理（M1-T4）</h1>
        <p className="mt-1 text-xs text-[#8B93A1]">
          无有效语音数据时锁定自动隐藏；解锁进入编辑态并显示 4 条静态占位成员，支持跨屏拖拽与 300ms 防抖保存。
        </p>

        <section
          aria-label="语音悬浮窗控制"
          className="mt-5 rounded-md border border-white/[0.06] bg-[#2E2E2E] p-4 text-[13px]"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="font-semibold">语音悬浮窗控制</h2>
            <span className="rounded-full bg-white/[0.07] px-2.5 py-0.5 text-[11px] text-[#D1D5DB]">
              {!voice?.ready
                ? "等待页面就绪"
                : voice.locked
                  ? voice.actuallyVisible
                    ? "锁定穿透 · 显示中"
                    : "锁定穿透 · 无数据自动隐藏"
                  : "解锁编辑 · 显示占位"}
            </span>
          </div>

          <div className="mt-3 flex flex-wrap gap-2">
            <button
              type="button"
              disabled={controlsDisabled}
              onClick={() =>
                void runAction(() =>
                  invoke<OverlayStateSnapshot>("set_voice_overlay_locked", {
                    locked: !(voice?.locked ?? true),
                  }),
                )
              }
              className="rounded bg-[#22C55E] px-3 py-1.5 text-xs font-medium text-[#0B120E] disabled:opacity-50"
            >
              {voice?.locked === false ? "锁定穿透" : "解锁编辑"}
            </button>
            <button
              type="button"
              disabled={controlsDisabled}
              onClick={() =>
                void runAction(() =>
                  invoke<OverlayStateSnapshot>("set_voice_overlay_visible", {
                    visible: !(voice?.userVisible ?? true),
                  }),
                )
              }
              className="rounded border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs text-[#F9FAFB] disabled:opacity-50"
            >
              {voice?.userVisible ? "隐藏悬浮窗" : "启用显示"}
            </button>
            <button
              type="button"
              disabled={controlsDisabled}
              onClick={() =>
                void runAction(
                  () => invoke<OverlayStateSnapshot>("reset_voice_overlay_position"),
                  "已重置至主屏安全位置 (24, 24)",
                )
              }
              className="rounded border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs text-[#F9FAFB] disabled:opacity-50"
            >
              重置位置
            </button>
            <button
              type="button"
              disabled={controlsDisabled}
              onClick={() =>
                void runAction(
                  () => invoke<OverlayStateSnapshot>("recover_voice_overlay_topmost"),
                  "已执行事件驱动置顶恢复",
                )
              }
              className="rounded border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs text-[#F9FAFB] disabled:opacity-50"
            >
              恢复置顶
            </button>
            <button
              type="button"
              disabled={controlsDisabled}
              onClick={() => void runLockStress()}
              className="rounded border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs text-[#F9FAFB] disabled:opacity-50"
            >
              切换 100 次 (W02)
            </button>
          </div>

          {message && (
            <p role="status" className="mt-2.5 text-xs text-[#4ADE80]">
              {message}
            </p>
          )}
          {error && (
            <p role="alert" className="mt-2.5 text-xs text-[#F87171]">
              {error}
            </p>
          )}
        </section>

        {voice && (
          <section
            aria-label="多屏与原生样式状态"
            className="mt-4 rounded-md border border-white/[0.06] bg-[#2E2E2E] p-4 text-xs"
          >
            <h2 className="text-[13px] font-semibold">实时状态与多屏 DPI</h2>
            <dl className="mt-3 grid grid-cols-2 gap-x-6 gap-y-2 text-[#D1D5DB]">
              <div>
                <dt className="text-[#8B93A1]">所属显示器 / 逻辑坐标</dt>
                <dd className="font-mono">
                  {voice.monitorId ?? "默认主屏"} · ({voice.logicalX}, {voice.logicalY})
                  {voice.fellBackToPrimary ? " · 已主屏回退" : ""}
                </dd>
              </div>
              <div>
                <dt className="text-[#8B93A1]">物理矩形 / DPI</dt>
                <dd className="font-mono">
                  ({voice.physicalX}, {voice.physicalY}) · {voice.width}×{voice.height} ·{" "}
                  {voice.dpi} DPI
                </dd>
              </div>
              <div>
                <dt className="text-[#8B93A1]">扩展样式 / 激活次数 / 拖拽移动</dt>
                <dd className="font-mono">
                  {voice.exStyle} · 激活 {voice.activations} 次 · 拖拽 {voice.dragMoves} 次
                </dd>
              </div>
              <div>
                <dt className="text-[#8B93A1]">置顶恢复计数</dt>
                <dd className="font-mono">
                  显示 {voice.recoveries.show} · 前台 {voice.recoveries.foreground} · 显示器{" "}
                  {voice.recoveries.display} · DPI {voice.recoveries.dpi} · 唤醒{" "}
                  {voice.recoveries.resume} · 手动 {voice.recoveries.manual}
                </dd>
              </div>
            </dl>
          </section>
        )}

        {snapshot && (
          <section
            aria-label="悬浮窗注册表"
            className="mt-4 rounded-md border border-white/[0.06] bg-[#2E2E2E] p-4 text-xs"
          >
            <h2 className="text-[13px] font-semibold">OverlayRegistry（多悬浮窗注册表）</h2>
            <ul className="mt-2 divide-y divide-white/5">
              {snapshot.registry.map((entry) => (
                <li key={entry.id} className="flex items-center justify-between py-2">
                  <span>
                    {entry.title} <code className="text-[#8B93A1]">({entry.windowLabel})</code>
                  </span>
                  <span className="text-[#8B93A1]">
                    {entry.implemented
                      ? entry.windowCreated
                        ? "已创建独立窗口"
                        : "已实现"
                      : "v2.0 预留 · 未创建窗口"}
                  </span>
                </li>
              ))}
            </ul>
          </section>
        )}
      </main>
    </div>
  );
}
