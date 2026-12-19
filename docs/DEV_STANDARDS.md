# TeamSpeak Overlay — 工程开发规范与编码红线（Development Standards）

> **文档版本**：v1.0 Final
> **适用范围**：本项目全仓库（Tauri v2 Rust 后端、React 19 + TS 前端、C++17 TS3 插件及构建脚本）
> **配套文档**：[PRD.md](./PRD.md) · [UI_SPEC.md](./UI_SPEC.md) · 视觉原稿：`assets/icons/raw/`

---

## 1. 工具链与环境锁定

| 层级 | 锁定工具链与版本要求 | 强制约束 |
| :--- | :--- | :--- |
| **前端** | Node.js `22+` · **`pnpm`** · TypeScript `5.x` (`strict: true`) · React `19` · Tailwind CSS `v4` · Vitest | 禁止混用 `npm` / `yarn`，仓库仅维护 `pnpm-lock.yaml`；禁止隐式或显式 `any`、禁止 `@ts-ignore`（确需绕过必须使用 `@ts-expect-error` 并附原因）。 |
| **桌面后端** | Rust `stable` (`edition = "2021"`) · Tauri `v2` | 锁定 `Cargo.lock`；所有代码必须通过 `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`。 |
| **TS3 插件** | CMake `3.25+` · MSVC `x64 Release` · C++17 · Windows SDK (`ws2_32.lib`) | 强制静态链接 CRT（`/MT`），警告级别 `/W4`；通过 `CMake FetchContent` 锁定 TS3 SDK API 26 提交并支持 `-DTS3_SDK_DIR` 离线覆盖。 |
| **打包产物** | Tauri `NSIS` 安装包 + `ts_overlay_bridge.ts3_plugin` | `.ts3_plugin` 必须由 `ts3-plugin/scripts/pack-plugin.ps1` 自动生成，禁止手工打 ZIP。 |

---

## 2. 跨语言数据契约规范（Contract First）

1. **字段命名与精度**：
   - Rust 领域模型统一使用 `#[serde(rename_all = "camelCase")]`，与 `src/types/` 中的 TypeScript 接口字段保持 1:1 同步。
   - 所有跨边界 64 位整数 ID（`connectionId`、`channelId`、`clientId`、`sessionId`）统一序列化为 **十进制字符串**。
2. **增量更新语义**：
   - 增量事件中的普通可选属性在 Rust 端使用 `Option<T>`：`None` 表示“本次未下发，保持原值”，`Some(false)` 显式覆盖布尔值。
   - 可空时间戳与头像字段用三态 `PatchField<T>` 表示缺失、显式 `null` 与具体值，缺失保持原值，显式 `null` 清空。
3. **配置唯一真相源与原子写入**：
   - 统一数据目录：`%APPDATA%\TeamSpeakOverlay\`（Rust 与 TS3 插件路径解析严格一致）。
   - `config.json` 必须包含 `schemaVersion: 1`；所有写盘采用**写临时文件 → `sync_all()` → 原子 `rename`**，防止断电或强杀导致配置损坏。
   - 读取到损坏 JSON 时，自动备份为 `config.corrupt.<timestamp>.json` 并安全回退默认配置，不得导致程序闪退。
   - `ts3_bridge.ini` 为纯派生文件，仅由 Rust 在主配置提交成功后同步重写，TS3 插件只读。

---

## 3. 分栈编码红线

### 3.1 Rust / Tauri v2 后端红线
- **安全与反作弊边界**：严禁引入或调用任何游戏进程注入、内存读取（`OpenProcess` / `ReadProcessMemory`）、图形 API Hook 或全局键盘/鼠标 Hook。
- **单实例优先**：`tauri-plugin-single-instance` 必须是 Tauri Builder 中**第一个注册的插件**。
- **最小权限 Capabilities 与 Command 鉴权**：按窗口显式划分权限（`src-tauri/capabilities/`），且所有敏感自定义 Tauri Commands 在 Rust 侧显式校验 `window.label()`：
  - `overlay-voice`：仅允许只读拉取快照、保存自身拖拽坐标与触发自身锁定；**严禁**赋予修改全局配置、密钥配对、打开本地文件目录等高权限命令。
  - `main`：允许完整配置管理、Mock 控制与诊断操作。
- **密钥与 DPAPI 保护**：`config.json` 不包含任何密钥。TS6 `apiKey` 仅由 Rust 后端通过 Windows DPAPI（CurrentUser）加解密管理；Bridge 共享密钥由 Rust 加密后以 `tokenDpapi`（Base64 DPAPI 密文）写入 `ts3_bridge.ini`，C++ 插件通过 `CryptUnprotectData` 仅在内存中解密使用，严禁落盘明文、下发前端或打印日志。
- **窗口管理约束**：
  - 所有悬浮窗必须隐藏创建（`visible: false`），初始化透明样式并收到有效数据（或进入编辑态）后再无激活显示。
  - `locked` 仅作运行时交互状态，进程每次启动默认强制恢复鼠标穿透锁定。
  - 置顶恢复必须采用事件驱动调用 Win32 `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)`，**禁止**使用常驻高频定时器轮询置顶。
- **网络健壮性**：TS3 TCP Server 强制仅绑定 `127.0.0.1` 并启用 `SO_EXCLUSIVEADDRUSE`；流式读取严格限制单帧字节上限，防止恶意或异常超长帧导致 OOM。

### 3.2 React / TypeScript 前端红线
- **UI 像素红线**：严格遵循 [UI_SPEC.md](./UI_SPEC.md)——语音悬浮窗单行高 `26px`、`18px` 圆形头像槽位、`max-width: 168px`、右侧状态图标最多 2 槽位（`27px`）；**严禁在说话高亮切换时变更 `font-weight` 或增减边框宽度**，防止胶囊抖动。
- **纯函数可测性**：超过 `N` 人的动态席位分配与行位稳定算法（`src/windows/overlays/voice/seatAllocator.ts`）必须写成**无副作用纯函数**，当前时间戳作为参数 `nowMs` 传入，禁止内部直接调用 `Date.now()`，以便 Vitest 确定性覆盖所有时间边界（250ms / 1500ms / 15s）。
- **防竞态与断序恢复**：悬浮窗挂载时必须先完成 Tauri 事件监听注册并暂存增量，再调用 `invoke` 拉取当前快照；按 `sessionId`、`revision` 与 `sequence` 顺序合入，一旦检测到 `sequence` 断层立即触发重拉最新快照。
- **安全渲染**：所有成员昵称与频道名按纯文本渲染，禁止 `dangerouslySetInnerHTML`；渲染前剥离不可见异常控制字符（`U+0000`~`U+001F`, `U+202A`~`U+202E` 双向文本欺骗字符等）。
- **图标规范**：12px 状态图标按 `assets/icons/raw/status-icons-sheet.jpg` 风格重绘为 `viewBox="0 0 24 24"` 的轻量 SVG 组件，设置页图标使用 `lucide-react` 2px 线性风格，禁止用 Emoji 替代功能图标。

### 3.3 C++17 TS3 插件红线
- **C ABI 绝对安全**：所有导出给 TS3 的回调必须使用 `extern "C"` 且外层包裹 `try { ... } catch (...) {}`，**严禁任何 C++ 异常跨越 DLL/C ABI 边界**。
- **头文件顺序**：包含 Windows 网络头时必须先定义 `WIN32_LEAN_AND_MEAN` 并先 `#include <winsock2.h>` / `<ws2tcpip.h>`，再 `#include <windows.h>`。
- **线程职责隔离**：
  - TS3 回调线程：只读必要 SDK 数据并深拷贝为纯值对象入队，**严禁**执行阻塞 Socket I/O，**严禁**持队列锁调用耗时 SDK 函数。
  - 后台发送线程：只做 JSON 序列化、重读 INI、连接握手与发送，**严禁**调用未经确认线程安全的 SDK 函数，**严禁**持有 SDK 裸指针。
  - 所有 SDK 分配返回的字符串/数组内存必须调用 `ts3Functions.freeMemory()` 释放。
- **优雅卸载**：`ts3plugin_shutdown()` 必须执行完整停机顺序（置停止标志 → 唤醒队列 → `shutdown`/`closesocket` 解除阻塞 → `thread.join()` → `WSACleanup()`），禁止 `detach` 后台线程。
- **队列溢出恢复**：禁止简单丢弃旧的停止说话事件；同 `clientId` 状态更新原地合并，发生无法安全合并的事件丢失时置位 `needs_resync` 优先重发最新完整快照。

---

## 4. 日志、脱敏与错误处理规范

- **日志框架**：Rust 后端使用 `tracing` + `tracing-appender` 输出结构化分级轮转日志至 `%APPDATA%\TeamSpeakOverlay\logs\`（单文件上限 `5 MB`，最多保留 `5` 个文件）。
- **强制脱敏规则（所有日志级别均生效，含 Debug）**：
  - 严禁打印 `apiKey`、`token`、`clientProof`、`serverProof` 明文（统一替换为 `[REDACTED]`）。
  - 默认 INFO 日志不输出完整用户昵称、服务器 IP/域名或唯一 UID（仅记录长度、脱敏前缀或哈希摘要）。
- **Rust 错误处理**：库与适配器层使用 `thiserror` 定义显式错误枚举；应用边界层统一转换为面向用户的可读中文错误提示，禁止在生产路径使用 `.unwrap()` / `.expect()` 导致崩溃。

---

## 5. 测试与累积式里程碑交付门禁（Definition of Done）

采用**累积式门禁**，每个 Milestone 交付前必须通过本阶段及之前所有已引入模块的检查：

| 阶段 | 必须通过的交付门禁 |
| :--- | :--- |
| **M0 技术验证** | 最小验证工程可编译运行；完成 Windows 透明无白闪/穿透/不抢焦点实测；留存脱敏 TS6 真实报文样本；完成 TS3 API 26 最小 DLL 编译与装卸验证。 |
| **M1 工程骨架** | 启用前端全门禁（`pnpm typecheck`、`pnpm test` 含 `seatAllocator.ts` `S01`/`S02`/`S03` 与满席 `prioritySpeaker` 用例、`pnpm build`）+ Rust 基础门禁（`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 配置/单实例测试）。 |
| **M2 TS6 接入** | 累积 M1 全部门禁 + Rust `cargo test` 覆盖 TS6 双路径解析、9 态认证机、会话重置与 Source Arbiter 仲裁单测。 |
| **M3 TS3 接入** | 累积 M2 全部门禁 + Rust Bridge 拆包/粘包/HMAC-SHA256 鉴权/超时单测 + CMake MSVC x64 Release (`/MT`, `/W4`) 零错误编译 `ts_overlay_bridge_win64.dll` + `pack-plugin.ps1` 自动校验 `.ts3_plugin` 结构。 |
| **M4 发布验收** | 累积 M3 全部门禁 + NSIS 打包验证 + 干净 Windows 无 VS 环境插件加载验证 + `PRD.md` 全量异常用例矩阵（`W01`~`A01`）回归。 |

### 5.1 GitHub Actions

- [持续集成](../.github/workflows/ci.yml)在 `main`、`dev` 的推送与拉取请求上运行。使用 `windows-latest` 和 `windows-2022` 双环境验证前端、Rust、性能脚本、TS6 脱敏夹具与 TS3 插件。插件门禁运行 `.\scripts\release\build-release.ps1 -PluginOnly`，自动选择与当前 Visual Studio 兼容的 CMake 生成器，构建 MSVC x64 Release 后执行 CTest，并在临时目录生成与校验插件包。
- [发布构建](../.github/workflows/release.yml)复用同一门禁，并在 `windows-latest` 运行完整发布脚本。与项目版本一致的 `v*` 标签触发 Release 草稿及三件资产上传。手动触发可从 Actions 下载打包产物。干净机安装和 TeamSpeak 客户端实机验收依照 M4 门禁另外执行。

---

## 6. Git 提交与文档同步规范

- **提交格式**：采用 Conventional Commits：`<type>(<scope>): <subject>`，`type` 与 `scope` 使用英文，`subject` 使用简洁中文描述，括号、冒号及冒号后的空格须使用英文半角符号（如 `feat(overlay): 实现超额人数稳定席位分配算法`、`fix(ts3-plugin): 卸载时安全等待后台线程退出`）。
- **分支与 Worktree**：基于 `dev` 新建语义化子分支（`feat/`、`fix/`、`chore/`、`refactor/`）开发，禁止直改 `main` 或强推保护分支；使用 `git worktree` 时操作破坏性命令前须核对工作树目录与分支名。
- **按阶段推进**：严格遵循 `PRD.md` 的 **M0 → M1 → M2 → M3 → M4** 顺序推进，禁止跳过 M0 技术验证直接写全量业务代码。
- **文档即代码**：严格遵循 [AGENTS.md](../AGENTS.md) §4 文档与代码同步协议，开发过程中如因 M0 实机抓包发现 TS6 字段差异或平台限制需要微调契约，必须先同步更新 `docs/PRD.md` 再提交对应实现代码。

---

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 初始化工程开发规范，并合入 Codex 终审 P0/P1 修订（DPAPI 契约、累积式里程碑门禁、Command 窗口鉴权）。 |
| 2026-12-18 | 同步 §6 Git 提交规范（中文 subject、英文半角格式）与语义化子分支 / Worktree 纪律，与 `AGENTS.md` 保持一致。 |
| 2026-12-18 | §2 补充 M1-T3 可空增量字段的三态语义。 |
| 2026-12-19 | §5.1 记录 GitHub Actions 双环境门禁、仅插件构建及发布草稿流程。 |
