# M0 Windows 透明悬浮窗验证

依据 [PRD §4.1～§4.2、§9](../PRD.md) 和 [TASKS M0-T1、G0](../TASKS.md)。当前状态为自动化门禁通过，游戏和多显示器观察待补。

## 验证环境

| 项目 | 实测版本 |
| :--- | :--- |
| Windows | Windows 11 专业工作站版 x64，26H2，OS Build 26300.9974 |
| Microsoft Edge WebView2 Runtime | 159.0.4402.55 |
| Rust / Cargo | rustc 1.99.1 / cargo 1.99.1，`stable-x86_64-pc-windows-msvc` |
| Node.js / pnpm | v26.13.0 / 12.16.1 |
| Tauri | Rust 2.13.1 / CLI 2.13.1 / 前端 API 2.13.0 |
| 桌面窗口 | 启动位置 `(24, 24)`，窗口 `184 × 72` 物理像素，启动时 96 DPI |

Windows 版本取自系统 CIM 与系统版本注册表，WebView2 版本取自 EdgeUpdate Runtime 登记。

## 自动化与桌面结果

在仓库根目录执行前两条命令，在 `src-tauri` 执行三条 Cargo 命令。

| 命令 | 结果 |
| :--- | :--- |
| `pnpm install --frozen-lockfile` | PASS，冻结锁文件安装成功 |
| `pnpm exec tauri build --no-bundle` | PASS，包含严格 TypeScript 检查和 Vite 生产构建，生成 Release EXE |
| `cargo fmt --check` | PASS |
| `cargo clippy --all-targets -- -D warnings` | PASS |
| `cargo test` | PASS，3 项 Rust 单测通过，覆盖窗口样式、穿透位切换和负坐标命中解析 |
| `pnpm exec tauri dev` | PASS，开发版启动并显示锁定穿透胶囊，检查就绪与窗口样式后退出 |

- Release 启动和显示通过。启动先校验隐藏 HWND，页面挂载后确认 HTML 和 body 的透明样式，注册监听并读取快照，随后无激活显示。显示前后前台 HWND 一致，悬浮窗激活次数为 0。实际读取 `GWL_EXSTYLE = 0x080801B8`，含 `TOPMOST`、`NOACTIVATE`、`TOOLWINDOW`、`LAYERED`、`TRANSPARENT`，`APPWINDOW` 关闭。
- W01 桌面诊断通过。模拟清除置顶和工具窗口样式后，手动恢复与合成前台窗口事件均把 `0x08080130` 恢复为 `0x080801B8`。隐藏后重新显示保留了无激活行为。合成前台通知用于验证回调与原生恢复路径。
- W02 桌面诊断通过。操作台跑完 100 次切换，每次核对扩展样式、可见性和激活次数，结束后锁定。Windows 原生命中检查显示，锁定时胶囊中心下的鼠标命中越过了悬浮窗。解锁后 `LAYERED`、`TRANSPARENT` 均关闭，`NOACTIVATE` 与 `TOOLWINDOW` 保留。
- 桌面拖拽通过。鼠标分别将悬浮窗从 `(24, 24)` 移到 `(56, 48)` 和 `(224, 120)`，拖拽前后的前台 HWND 相同，悬浮窗激活次数仍为 0。早期 WebView2 点击路径出现过一次瞬时激活。当前实现让自有 WebView 子窗口负责渲染，把拖拽交给顶层 Win32 窗口的非客户区命中与鼠标捕获。 [微软 EnableWindow 文档](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enablewindow)
- W04 桌面平台预检通过。结束处于解锁编辑态的 Release 进程后重启，恢复为锁定穿透，窗口激活次数为 0。
- 验证过诊断写入命令只对诊断窗口开放。悬浮窗 IPC 只用于就绪通知、监听编辑态和读取窗口快照。原生消息处理自身拖拽。

前台事件订阅只接收 `EVENT_SYSTEM_FOREGROUND` 的进程外系统通知。显示器消息、DPI、唤醒、重新显示和手动恢复均走同一条无激活恢复路径。诊断用的样式清除也仅针对本应用自有 HWND。 [微软 WinEvent 文档](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook) · [微软 SetWindowPos 文档](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos)

## 实机观察步骤

### 启动

在仓库根目录执行 `pnpm exec tauri dev`。验收画面优先使用 Release 产物 `src-tauri/target/release/teamspeak-overlay-m0.exe`，避免开发服务器重载影响观察。

进程显示 **M0 窗口诊断** 和独立的 **悬浮窗测试** 胶囊。诊断窗口可正常切换，胶囊默认锁定穿透。关闭诊断窗口会退出本次验证。点 **读取状态** 可读取最新原生状态和各来源的置顶恢复计数。

### W01 · 游戏切换、置顶、白闪与焦点

1. 进入无边框窗口模式的游戏。冷启动 PoC，以及点击诊断窗口的 **隐藏悬浮窗 → 显示悬浮窗**，观察胶囊周围是否露出游戏背景以及首次出现或重新出现时是否有白闪、黑框。
2. 确认任务栏和 Alt+Tab 仅列出 **M0 窗口诊断**，没有独立的 **M0 悬浮窗**。游戏与桌面之间连续 Alt+Tab 50 次，检查每次回到游戏后胶囊的可见性、置顶和游戏焦点。
3. 在诊断窗口点 **模拟置顶与样式丢失**，确认 `TOPMOST`、`TOOLWINDOW` 关闭。切换到游戏再回来，点 **读取状态**，确认两位恢复且「前台」计数增加。重复一次并直接点 **恢复置顶** 可单独核对手动恢复路径。

### W02 · 穿透、100 次切换与解锁拖拽

1. 定位到胶囊下方有可点击元素的桌面应用或游戏测试界面。锁定时点击胶囊覆盖的位置，确认点击由下层接收，前台应用保持焦点。
2. 点击诊断窗口的 **切换 100 次**，观察过程中有没有黑框、白闪或异常跳动。显示「100 / 100 次样式检查通过」后再次点击胶囊下方，检查是否有残留拦截。
3. 点击 **解锁编辑** 后，把焦点切回测试应用。按住胶囊上方的 **按住拖动位置** 拖动，确认悬浮窗移动并保留原前台焦点。读状态确认 `NOACTIVATE`、`TOOLWINDOW` 开启，`TRANSPARENT`、`LAYERED` 关闭，位置和「拖拽移动」计数更新且激活次数不增加。重新锁定后再次检查穿透。

### W03 · 双屏混合 DPI 与拔屏预检

1. 使用两台不同缩放比例的显示器，例如主屏 100%、副屏 150%。把副屏布置到主屏左侧，解锁拖过屏幕边界。记录负坐标、两边显示比例、是否出现跳动、DPI 与相应恢复计数。
2. 把胶囊留在副屏再拔掉副屏，记录显示器恢复计数、可见性和位置。若胶囊留在屏外，关闭诊断窗口并重启恢复初始位置。
3. M0 预检记录原生消息和窗口行为。完整矩形可见性校验、主屏回退及多屏坐标持久化属于 M1-T4 的完整验收。

### W04 · 编辑态强杀与默认锁定

1. 启动单个 Release 实例，点击 **解锁编辑** 并拖动到新位置。
2. 在任务管理器找到本次测试的 `teamspeak-overlay-m0.exe`，执行「结束任务」，再运行同一个 EXE。
3. 确认首次出现即为锁定穿透，没有拖拽条。实际点击胶囊下方，并检查 `TRANSPARENT`、`LAYERED`、`NOACTIVATE`、`TOOLWINDOW` 开启。PoC 每次启动从固定验证位置开始。

## 已知限制与记录

- 目前仅有本机 Windows/WebView2 组合的桌面样式与行为证据。真实无边框游戏中的 50 次切换、窗口列表、鼠标穿透、黑框与白闪仍待用户观察。独占全屏超出本 PoC 验证范围。
- 显示器拓扑变化和实际休眠唤醒未实测。可在锁定时休眠并唤醒，读取「唤醒」恢复计数并记录胶囊状态。
- 切换压力入口核对 HWND 样式和激活次数。画面合成与现场焦点仍以人工观察为准。记录时可附上游戏及显示模式、Windows/WebView2、显示器缩放、用例编号、结果和复现步骤。
- G0 的 TS6 采样及 TS3 插件验证由 M0-T2、M0-T3 独立交付。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 新增 M0-T1 Windows 环境、门禁结果、桌面行为与 W01～W04 操作记录。 |
