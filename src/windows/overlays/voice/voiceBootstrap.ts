import type { OverlayStateSnapshot, VoiceOverlayRuntimeState } from "../../../types/overlay";
import type { TimerHandle } from "./voiceOverlayController";

export type BootstrapStep = "transparent" | "overlay_state" | "voice_sync" | "overlay_ready";

export interface VoiceOverlayBootstrapOptions {
  /** 步骤 ①：验证 html、body 透明样式已生效 */
  verifyTransparentSurface: () => void;
  /** 步骤 ②：注册 overlay://state 监听 */
  listenOverlayState: (
    onState: (voice: VoiceOverlayRuntimeState) => void,
  ) => Promise<() => void>;
  /** 步骤 ③：完成语音事件监听注册与首次权威基线恢复 */
  startVoiceSync: () => Promise<void>;
  /** 步骤 ④：全部就绪后通知后端 overlay_ready */
  invokeOverlayReady: () => Promise<OverlayStateSnapshot>;
  /** 收到 overlay://state 或 overlay_ready 返回的运行态快照 */
  onOverlayState: (voice: VoiceOverlayRuntimeState) => void;
  /** 初始化失败回调（用于日志记录） */
  onError?: (step: BootstrapStep, error: unknown) => void;
  /** 受控退避初始延迟（ms），默认 250ms */
  initialRetryDelayMs?: number;
  /** 受控退避最大延迟（ms），默认 5000ms */
  maxRetryDelayMs?: number;
  setTimeout?: (callback: () => void, delayMs: number) => TimerHandle;
  clearTimeout?: (handle: TimerHandle) => void;
}

export interface VoiceOverlayBootstrapHandle {
  dispose(): void;
}

const DEFAULT_INITIAL_RETRY_DELAY_MS = 250;
const DEFAULT_MAX_RETRY_DELAY_MS = 5000;

function defaultSetTimeout(callback: () => void, delayMs: number): TimerHandle {
  return globalThis.setTimeout(callback, delayMs);
}

function defaultClearTimeout(handle: TimerHandle): void {
  globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>);
}

/**
 * 严格按 PRD §4.1 串行执行语音悬浮窗初始化握手：
 * 1. 确认 html、body 透明样式生效；
 * 2. 注册 overlay://state 监听；
 * 3. await startVoiceSync() 完成语音事件监听注册与首次权威基线恢复；
 * 4. 上述全部完成后才调用 overlay_ready。
 * 若任意步骤失败，绝不提前触发 overlay_ready，而是按受控指数退避重试直至握手成功。
 */
export function bootstrapVoiceOverlay(
  options: VoiceOverlayBootstrapOptions,
): VoiceOverlayBootstrapHandle {
  const initialDelay = Math.max(10, options.initialRetryDelayMs ?? DEFAULT_INITIAL_RETRY_DELAY_MS);
  const maxDelay = Math.max(initialDelay, options.maxRetryDelayMs ?? DEFAULT_MAX_RETRY_DELAY_MS);
  const setTimeoutFn = options.setTimeout ?? defaultSetTimeout;
  const clearTimeoutFn = options.clearTimeout ?? defaultClearTimeout;

  let disposed = false;
  let unlistenOverlayState: (() => void) | null = null;
  let voiceSynced = false;
  let retryAttempt = 0;
  let retryTimer: TimerHandle = null;
  let hasRetryTimer = false;

  function clearRetryTimer() {
    if (!hasRetryTimer) return;
    hasRetryTimer = false;
    const handle = retryTimer;
    retryTimer = null;
    clearTimeoutFn(handle);
  }

  function scheduleRetry() {
    if (disposed || hasRetryTimer) return;
    const delayMs = Math.min(maxDelay, initialDelay * 2 ** retryAttempt);
    retryAttempt += 1;
    hasRetryTimer = true;
    retryTimer = setTimeoutFn(() => {
      hasRetryTimer = false;
      retryTimer = null;
      if (!disposed) {
        void runAttempt();
      }
    }, delayMs);
  }

  async function runAttempt(): Promise<void> {
    if (disposed) return;

    // ① 确认 html、body 透明样式生效
    try {
      options.verifyTransparentSurface();
    } catch (error) {
      if (!disposed) {
        options.onError?.("transparent", error);
        scheduleRetry();
      }
      return;
    }

    // ② 注册 overlay://state 监听（重试时复用已注册监听，避免重复绑定）
    if (!unlistenOverlayState) {
      try {
        const stop = await options.listenOverlayState((voice) => {
          if (!disposed) options.onOverlayState(voice);
        });
        if (disposed) {
          stop();
          return;
        }
        unlistenOverlayState = stop;
      } catch (error) {
        if (!disposed) {
          options.onError?.("overlay_state", error);
          scheduleRetry();
        }
        return;
      }
    }

    // ③ 串行等待语音事件监听注册与首次权威基线恢复完成
    if (!voiceSynced) {
      try {
        await options.startVoiceSync();
        if (disposed) return;
        voiceSynced = true;
      } catch (error) {
        if (!disposed) {
          options.onError?.("voice_sync", error);
          scheduleRetry();
        }
        return;
      }
    }

    // ④ 上述全部完成后才通知后端 overlay_ready
    try {
      const snapshot = await options.invokeOverlayReady();
      if (!disposed) {
        options.onOverlayState(snapshot.voice);
      }
    } catch (error) {
      if (!disposed) {
        options.onError?.("overlay_ready", error);
        scheduleRetry();
      }
    }
  }

  void runAttempt();

  return {
    dispose() {
      if (disposed) return;
      disposed = true;
      clearRetryTimer();
      unlistenOverlayState?.();
      unlistenOverlayState = null;
    },
  };
}
