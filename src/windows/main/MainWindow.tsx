import { invoke } from "@tauri-apps/api/core";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";

export function MainWindow({ windowHandle }: { windowHandle: WebviewWindow }) {
  const [status, setStatus] = useState("等待悬浮窗页面就绪");

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    async function connect() {
      unlisten = await windowHandle.listen("overlay-ready", () => {
        if (!disposed) setStatus("已就绪 · 锁定穿透");
      });
      if (disposed) {
        unlisten();
        return;
      }

      const ready = await invoke<boolean>("overlay_status");
      if (!disposed && ready) setStatus("已就绪 · 锁定穿透");
    }

    void connect().catch(() => {
      if (!disposed) setStatus("无法读取悬浮窗状态");
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [windowHandle]);

  return (
    <div className="grid min-h-screen grid-cols-[212px_minmax(0,1fr)] bg-[#202020]">
      <aside className="px-3 py-6" aria-label="设置导航">
        <p className="px-3 text-base font-semibold">TeamSpeak Overlay</p>
        <nav className="mt-6" aria-label="设置页面">
          <a href="#overview" aria-current="page" className="relative flex h-9 items-center rounded-[5px] bg-white/[0.07] pl-4 text-[13px] before:absolute before:inset-y-[9px] before:left-0 before:w-[3px] before:rounded-full before:bg-[#60cdff]">
            工程概览
          </a>
        </nav>
      </aside>
      <main id="overview" className="mt-2 rounded-tl-lg border-t border-l border-white/[0.06] bg-[#272727] px-6 py-5">
        <h1 className="text-2xl font-semibold">工程概览</h1>
        <section aria-label="窗口与启动" className="mt-5 rounded-md border border-white/[0.06] bg-[#2e2e2e] px-4 text-[13px]">
          <dl className="divide-y divide-white/5">
            <div className="flex items-center justify-between gap-4 py-[15px]">
              <dt>单实例启动</dt>
              <dd className="text-[#c5c5c5]">再次启动时唤起此设置窗口</dd>
            </div>
            <div className="flex items-center justify-between gap-4 py-[15px]">
              <dt>语音悬浮窗</dt>
              <dd role="status" className="text-[#c5c5c5]">{status}</dd>
            </div>
          </dl>
        </section>
        <section aria-labelledby="pending-heading" className="mt-7">
          <h2 id="pending-heading" className="text-base font-semibold">待接入模块</h2>
          <p className="mt-2 rounded-md border border-white/[0.06] bg-[#2e2e2e] px-4 py-[15px] text-[13px] text-[#c5c5c5]">
            TeamSpeak 6 / 3 数据源、模拟预览、悬浮窗设置与系统托盘
          </p>
        </section>
      </main>
    </div>
  );
}
