import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";

const windowHandle = getCurrentWebviewWindow();
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

interface Snapshot {
  ready: boolean;
  locked: boolean;
  visible: boolean;
  previousForegroundPreserved: boolean | null;
  activations: number;
  recoveries: {
    show: number;
    foreground: number;
    display: number;
    dpi: number;
    resume: number;
    manual: number;
  };
  lastRecoveryError: number | null;
  dragMoves: number;
  exStyle: string;
  transparent: boolean;
  layered: boolean;
  toolWindow: boolean;
  appWindow: boolean;
  noActivate: boolean;
  topmost: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
  dpi: number;
}

function readSnapshot() {
  return invoke<Snapshot>("snapshot");
}

function Overlay() {
  const [locked, setLocked] = useState(true);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let receivedMode = false;

    async function ready() {
      unlisten = await windowHandle.listen<boolean>("overlay-mode", ({ payload }) => {
        receivedMode = true;
        setLocked(payload);
      });
      if (disposed) {
        unlisten();
        return;
      }

      const snapshot = await readSnapshot();
      if (disposed) return;
      if (!receivedMode) setLocked(snapshot.locked);
      // The hidden webview can throttle animation frames. Confirm the applied CSS after React commits.
      for (const element of [document.documentElement, document.body]) {
        if (getComputedStyle(element).backgroundColor !== "rgba(0, 0, 0, 0)") {
          throw new Error("悬浮窗页面透明样式尚未就绪");
        }
      }
      await invoke("overlay_ready");
    }

    void ready().catch(console.error);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return (
    <main className={locked ? "overlay" : "overlay overlay--editing"}>
      {!locked && <div className="drag-handle">按住拖动位置</div>}
      <div className="capsule">
        <span className="avatar" aria-hidden="true">M</span>
        <span className="nickname">悬浮窗测试</span>
      </div>
    </main>
  );
}

function cycleMatches(state: Snapshot, locked: boolean) {
  return state.locked === locked && state.transparent === locked && state.layered === locked &&
    state.visible && state.noActivate && state.toolWindow && !state.appWindow && state.topmost;
}

function ControlPanel() {
  const [state, setState] = useState<Snapshot>();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    async function refresh() {
      try {
        const snapshot = await readSnapshot();
        if (!disposed) setState(snapshot);
      } catch (cause) {
        if (!disposed) setError(String(cause));
      }
    }

    async function connect() {
      unlisten = await windowHandle.listen("overlay-ready", () => void refresh());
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
  }, []);

  async function run(action: () => Promise<Snapshot>) {
    setBusy(true);
    setResult("");
    setError("");
    try {
      setState(await action());
    } catch (cause) {
      setError(String(cause));
      try {
        setState(await readSnapshot());
      } catch {
        setState(undefined);
      }
    } finally {
      setBusy(false);
    }
  }

  function toggleLock(locked: boolean) {
    return invoke<Snapshot>("set_locked", { locked });
  }

  async function stress() {
    let current = await readSnapshot();
    if (!current.locked) current = await toggleLock(true);
    const initialActivations = current.activations;
    let completed = 0;
    try {
      for (let i = 1; i <= 100; i++) {
        const locked = i % 2 === 0;
        await toggleLock(locked);
        await delay(40);
        current = await readSnapshot();
        setState(current);
        if (!cycleMatches(current, locked) || current.activations !== initialActivations) {
          throw new Error(`第 ${i} 次切换出现样式、可见性或激活异常（${current.exStyle}）`);
        }
        completed = i;
        setResult(`已核对 ${completed} / 100 次`);
      }
    } catch (cause) {
      try {
        await toggleLock(true);
      } catch (lockError) {
        throw new Error(`${String(cause)}；恢复锁定失败：${String(lockError)}`);
      }
      throw cause;
    }
    setResult("100 / 100 次样式检查通过，已恢复锁定");
    return current;
  }

  const disabled = busy || !state?.ready;
  const flags = state && [
    ["TOPMOST", state.topmost],
    ["NOACTIVATE", state.noActivate],
    ["TOOLWINDOW", state.toolWindow],
    ["APPWINDOW", state.appWindow],
    ["TRANSPARENT", state.transparent],
    ["LAYERED", state.layered],
  ] as const;

  return (
    <main className="control">
      <header>
        <h1>M0 窗口诊断</h1>
        <p>窗口样式、鼠标穿透和置顶恢复</p>
      </header>
      <section className="panel" aria-label="悬浮窗操作">
        <div className="panel-heading">
          <h2>悬浮窗</h2>
          <strong>
            {!state?.ready ? "等待页面就绪" : state.locked ? "锁定穿透" : "解锁编辑"}
            {state?.ready && !state.visible && " · 已隐藏"}
          </strong>
        </div>
        <div className="actions">
          <button className="primary" disabled={disabled} onClick={() => void run(() => toggleLock(!state?.locked))}>
            {state?.locked === false ? "锁定穿透" : "解锁编辑"}
          </button>
          <button disabled={disabled || !state?.visible} onClick={() => void run(stress)}>切换 100 次</button>
          <button disabled={disabled} onClick={() => void run(() => invoke("set_visible", { visible: !state?.visible }))}>
            {state?.visible ? "隐藏悬浮窗" : "显示悬浮窗"}
          </button>
        </div>
        <p role="status" className="result">
          {result || (state?.locked === false ? "在悬浮窗内按住拖拽条移动，观察原前台是否保留焦点。" : "锁定时可点击胶囊下方的应用。")}
        </p>
      </section>
      <section className="panel" aria-label="置顶恢复诊断">
        <div className="panel-heading">
          <h2>置顶与样式</h2>
          <code>{state?.exStyle ?? "—"}</code>
        </div>
        <div className="actions">
          <button disabled={disabled || !state?.visible} onClick={() => void run(() => invoke("simulate_style_loss"))}>模拟置顶与样式丢失</button>
          <button disabled={disabled || !state?.visible} onClick={() => void run(() => invoke("recover_topmost"))}>恢复置顶</button>
          <button disabled={busy} onClick={() => void run(readSnapshot)}>读取状态</button>
        </div>
        {state && (
          <>
            <ul className="flags" aria-label="Win32 扩展样式">
              {flags && flags.map(([label, on]) => (
                <li key={label} data-on={on}>{label} {on ? "开" : "关"}</li>
              ))}
            </ul>
            <dl className="details">
              <dt>首次显示保留前台</dt><dd>{state.previousForegroundPreserved === null ? "—" : state.previousForegroundPreserved ? "是" : "否"}</dd>
              <dt>悬浮窗激活</dt><dd>{state.activations} 次</dd>
              <dt>位置及尺寸</dt><dd>({state.x}, {state.y}) · {state.width} × {state.height} · {state.dpi} DPI</dd>
              <dt>拖拽移动</dt><dd>{state.dragMoves} 次</dd>
              <dt>置顶恢复</dt>
              <dd>
                显示 {state.recoveries.show} · 前台 {state.recoveries.foreground} ·
                显示器 {state.recoveries.display} · DPI {state.recoveries.dpi} ·
                唤醒 {state.recoveries.resume} · 手动 {state.recoveries.manual}
              </dd>
            </dl>
            {state.lastRecoveryError !== null && <p role="alert">最近一次置顶失败，Win32 错误 {state.lastRecoveryError}</p>}
          </>
        )}
        {error && <p role="alert">{error}</p>}
      </section>
    </main>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("缺少页面根节点");

const isOverlay = windowHandle.label === "overlay-voice";
if (!isOverlay) document.documentElement.classList.add("control-document");
createRoot(root).render(isOverlay ? <Overlay /> : <ControlPanel />);
