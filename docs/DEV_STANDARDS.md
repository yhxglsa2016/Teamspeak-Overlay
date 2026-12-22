# TeamSpeak Overlay — 工程开发规范与编码红线（Development Standards）

> **文档范围**：v1.0 现网基线及明确标注的 v1.1 模块 A 目标工程契约（待 GA 二轮只读复审）。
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
   - v1.0 使用 `schemaVersion: 1`，v1.1 模块 A 按 [PRD.md §6.1](./PRD.md#61-单实例端口冲突与配置一致性) 使用 `schemaVersion: 2`。先按版本解析再显式迁移。未来版本返回 `FutureVersion` 并拒绝一切写入。有效配置写盘采用**写临时文件 → `sync_all()` → 原子替换**。
   - 读取到损坏 JSON 时，自动备份为 `config.corrupt.<timestamp>.json` 并安全回退默认配置，不得导致程序闪退。
   - `ts3_bridge.ini` 为纯派生文件，仅由 Rust 在主配置提交成功后同步重写，TS3 插件只读。

4. **v1.1 版本与 Bridge 编解码**：
   - [PRD.md §3.1～§3.2](./PRD.md#31-统一内部领域模型rust--typescript-共享契约) 定义连接键、五层版本及 IPC。v1.1 的 `viewEpoch`、`collectionRevision`、`sessionId`、`revision`、`sequence` 均用规范十进制字符串传过 JS 边界，禁止按浮点数或字符串字典序比较。
   - [PRD.md §3.4.3](./PRD.md#343-可信本地-tcp-bridge-协议双向鉴权--ndjson) 定义 Bridge v2 的版本与能力、数据头、清单/批次、局部及全量重同步。Rust 与 C++ 对双方版本使用共同合成夹具，逐字段验证鉴权及能力选择、连接身份、序列和有界资源，涵盖 v1 合法降级、v2 对旧桌面端拒绝、认证失败禁止降级、空集合、批次中连接变化、未完成批次、移除/旧分片、全局断层与局部恢复。v1 夹具保留。
   - Bridge 线 `seq` 检查所有连接帧和批次帧的传输次序，禁止用它替代连接级 `voiceSessionId` / `revision` 或前端五层计数。字段上限由实际 UTF-8 编码字节计算，测试覆盖 `65,536` JSON 字节 / `65,537` 含 LF 线字节、二次转义与 `512 KiB` 原始快照。

## 3. 分栈编码红线

### 3.1 Rust / Tauri v2 后端红线
- **安全与反作弊边界**：严禁引入或调用任何游戏进程注入、内存读取（`OpenProcess` / `ReadProcessMemory`）、图形 API Hook 或全局键盘/鼠标 Hook。
- **单实例优先**：`tauri-plugin-single-instance` 必须是 Tauri Builder 中**第一个注册的插件**。
- **最小权限 Capabilities 与 Command 鉴权**：按窗口显式划分权限（`src-tauri/capabilities/`），且所有敏感自定义 Tauri Commands 在 Rust 侧显式校验 `window.label()`：
  - `overlay-voice`：仅允许只读拉取快照、保存自身拖拽坐标与触发自身锁定；**严禁**赋予修改全局配置、密钥配对、打开本地文件目录等高权限命令。
  - `main`：允许完整配置管理、Mock 控制与诊断操作。v1.1 的连接清单读取与显式隐藏命令也仅限 `main`，按 [PRD §3.1](./PRD.md#31-统一内部领域模型rust--typescript-共享契约) 校验运行期连接键。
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

> 现网 v1.0 执行下列单 Handler 规则，v1.1 在本节末尾收紧 SDK、锁、队列与卸载约束。
- **C ABI 绝对安全**：所有导出给 TS3 的回调必须使用 `extern "C"` 且外层包裹 `try { ... } catch (...) {}`，**严禁任何 C++ 异常跨越 DLL/C ABI 边界**。
- **头文件顺序**：包含 Windows 网络头时必须先定义 `WIN32_LEAN_AND_MEAN` 并先 `#include <winsock2.h>` / `<ws2tcpip.h>`，再 `#include <windows.h>`。
- **线程职责隔离**：
  - TS3 回调线程：只读必要 SDK 数据并深拷贝为纯值对象入队，**严禁**执行阻塞 Socket I/O，**严禁**持队列锁调用耗时 SDK 函数。
  - 后台发送线程：只做 JSON 序列化、重读 INI、连接握手与发送，**严禁**调用未经确认线程安全的 SDK 函数，**严禁**持有 SDK 裸指针。
  - 所有 SDK 分配返回的字符串/数组内存必须调用 `ts3Functions.freeMemory()` 释放。
- **优雅卸载**：`ts3plugin_shutdown()` 必须执行完整停机顺序（置停止标志 → 唤醒队列 → `shutdown`/`closesocket` 解除阻塞 → `thread.join()` → `WSACleanup()`），禁止 `detach` 后台线程。
- **队列溢出恢复**：禁止简单丢弃旧的停止说话事件；同 `clientId` 状态更新原地合并，发生无法安全合并的事件丢失时置位 `needs_resync` 优先重发最新完整快照。

**v1.1 多 Handler 实现契约**（探针依据见 [MS-T02 §4～§5](verification/v1.1/V1.1-ms-t02-ts3.md)）。

- **宿主调用与锁外采集**：跨线程 SDK 白名单为空（含 `freeMemory`、`logMessage`、枚举和全部 getter）。只在宿主生命周期入口或合适的宿主回调中调用。采集前短锁取得生命周期世代、Handler 世代、频道与采集版本；所有 SDK 查询、拷贝、RAII 释放和快照组装在状态锁与队列锁之外。提交时短锁复核世代、频道及期间变更。用有界变更日志回放同服更新，或丢弃过期采集并标记有界重拍。禁止回写旧发言状态。提交只交换自有值或不可变引用及队列标记。编码、大对象释放、I/O、等待与 join 均在锁外。若需同时拿锁，固定 state → queue。
- **网络职责与容量**：单一受控网络线程只处理不可变缓存和纯值事件、序列化、重连、鉴权与 I/O。resync 缓存缺失时标记宿主安全采集，并在合适入口消费；缺乏可证安全的宿主调度入口时显式失效，等待可用宿主回调。禁止从网络线程补调 SDK。按 [PRD §3.4.3](./PRD.md#343-可信本地-tcp-bridge-协议双向鉴权--ndjson) 执行每帧 `64 KiB` JSON / 额外 1 字节 LF、每连接 `512 KiB` 快照和最多 `1,024` 分片，以及全插件 `256` 条与 `1 MiB` 增量双上限。单份分片串行，每片边界可处理心跳与停机；连接公平、溢出和清单错误按该节恢复。门禁记录控制/缓存/编码/接收的各自预算和峰值，并测 1/3/5 服、最大快照独占时间、其他连接服务延迟及停机时间。
- **六步安全卸载**：
  1. 标记停止并推进生命周期世代，拒绝新的回调提交、采集和发送。
  2. 唤醒重连退避，停止全部子队列，撤销待采集与待发快照，唤醒消费者。
  3. 对唯一 Socket 执行 `shutdown(SD_BOTH)` / `closesocket`，解除网络等待。
  4. 在锁外 `join`，释放在途值并排空可跨停机的宿主任务，等待不得依赖同一宿主线程执行待取消任务。
  5. 关闭 Winsock 事件，调用 `WSACleanup`。
  6. 返回宿主允许 DLL 卸载。下次初始化使用新生命周期世代。禁止 `detach`、卸载后调用 SDK 或运行插件代码、跨 C ABI 抛异常。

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
- [发布构建](../.github/workflows/release.yml)复用同一门禁，并在 `windows-latest` 运行完整发布脚本。与项目版本一致的标签（如 `v1.1.0`）触发 Release 草稿及三件资产上传。候选标签使用 `v<版本>-rc.<正整数>`，生成预发布草稿，包内版本与资产文件名继续使用项目版本。手动触发可从 Actions 下载打包产物。干净机安装和 TeamSpeak 客户端实机验收依照 M4 门禁另外执行。

### 5.2 v1.1 模块 A 阶段门禁（GA～GD）

以 v1.0 G0～G4 放行记录为基线。GA 为纯契约交付，GB～GD 对本阶段及此前实际引入的代码累积回归，沿用 §5 / §5.1 的前端、Rust 和插件命令。GB～GD 各阶段验证证据统一归档于 [`docs/verification/`](./verification/)，按门禁记录实际命令、结果、实机环境与覆盖范围及未验证项（含延期归属）。阶段 E 宿主实机、长稳、干净机和安装升级仍按路线图 MS-T16～T18 完成。

| 门禁 | 放行条件与证据 |
| :--- | :--- |
| **GA · 阶段 A / MS-T03** | 审阅 MS-T01/T02 探针及实机延期记录；逐项核对 P0-01～P0-04、Schema v2 和宿主安全，验证 PRD、UI、开发规范及路线图同一事实来源。检查 `git diff --check`、文档差异、链接、变更记录与文件范围。GA 一轮 13 项修订须经独立二轮只读复审确认后才进入阶段 B/C 核心实现。 |
| **GB · 阶段 B / MS-T04～T07** | 前端 `pnpm typecheck`、`pnpm test`、`pnpm build`，Rust `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；单服 v1.0 回归、同 ID 跨连接隔离、单/多服和 Mock 原子投影、多来源状态与同源聚合、连接管理窗口权限与失效键、局部/全局恢复、旧配置无损迁移及 `FutureVersion` 原字节保护。 |
| **GC · 阶段 C / MS-T08～T11** | 累积 GB，加 `node scripts/m0/verify-ts6-fixtures.mjs` 和 `node scripts/v1.1/verify-ts6-multiserver.mjs`，验证后台 Ready 分发与证据三态；Bridge v1/v2 与 Rust/C++ 共用夹具，完整/空清单、批次中增删、局部/全体恢复、同版本重帧与移除屏障、容量与公平性压力测试，以及下方局部恢复、失败基线提示与超长增量用例。MSVC x64 Release 编译、CTest、插件包校验（`./scripts/release/build-release.ps1 -PluginOnly`，PowerShell 从仓库根运行），并验证发送中安全卸载。 |
| **GD · 阶段 D / MS-T12～T15** | 累积 GC，加初始化/移除竞态、迟到回包防倒退、每组断序局部恢复、全局到期计时与动态条上限，单/多服配置和 8 组确定性 Mock 剧本。验证 5 组 × 10 人及全局上限为 4 时的降级、负坐标副屏和 100/125/150/200% DPI、拔屏回退、`84px/104px` 与锁定按钮命中区、状态及动态条切换零位移、旧插件一次性非阻塞提示。补测下方断线占位、基线动态水位及保存坐标数值回归。记录自动化及 Windows 验证结果，进入 MS-T16 宿主双服实机复核。 |

**GC 专项用例（PRD §3.4.3）**

- 同一已认证 TCP 上 A、B 已 Ready，A 进入局部恢复后沉默，B 持续发送合法数据帧与心跳。以可控时钟断言 A 三轮请求各在发出后 `5s` 到期、释放待处理占用，前两次失败后各等至少 `1s`，第三次失败后仅发一次全量请求（无其他等待的最早时间线为 `t=0/6/12s` 局部请求、`t=17s` 升级）。期间 B 状态和全局线序继续推进，不被 A 的局部失败重置。另测 A 在截止前送首片后仅再获一次 `5s` 整份期限，以及批次覆盖、更新基线、显式失效、移除分别解除请求和计时。
- 全量核对分别覆盖合法权威批次恢复 A、A 仅本地校验失败而关闭 TCP、B 继续发帧但始终不开始批次、开始后未合法结束。验证自发全量请求起最多 `30s` 主动断开并重连/重认证，重认证以新批次恢复 TS3，TS6 状态保持。
- 批次内 A 快照局部校验失败后，给出同修订 `connection_mic` 与 `connection_focus`；断言只消费线序，其他连接已提交或暂存的提示保持，一次失败只安排一次恢复。最终 JSON 为 `65,536` 字节的增量允许发送，多一字节则拒发且无序号孔，目标连接清队列并重拍；重拍超过 `512 KiB` 发显式 `resource_limit`。

**GD 专项用例（PRD §3.2、§4.2、§5.2～§5.3）**

- `MS06` 组数及人数均满时断开一组，验证占位占用两项预算、候选不抢占、其他组有效容量与行位保持；在 2s 内对比身份可确认复连与 TS3 新键独立入选，验证到期移除/补位只提交一个集合版本，覆盖视图切换、手动无合格接替、隐藏及工作区缩小例外。调整实时排名但保持集合版本，验证高度第②～④步只读该版本的 `heightPriorityKeys`。
- 初始化、全量/局部重拉、增组、占位和完整推送快照分别以基线游标建立静默水位。断言相同会话和修订下小于或等于水位的动态不会显示；高于水位仍须匹配已应用增量且只显示一次。切会话或修订后用新基线重建。
- `MS14/MS18` 使用相同 v1 保存坐标升级至 Schema v2，比较单服首行及多服首标头的视觉锚点。工作区顶部为 0、保存 `logicalY=180`、100% DPI、缩放 1 时，向上/向下的窗口顶部为 `104/150` 物理像素，两者首行或首标头均为 `188`。在工作区顶部 `-900` 的 150% 副屏、用户缩放 `1.25` 且窗口无需钳位时，同一保存值定位到物理窗口顶部 `-773/-686`，锚点 `-615`。从向上布局垂直拖动 `45` 物理像素并提交，保存值应为 `210`，恢复后向上/向下分别为 `-728/-641`（沿用原生两项分别取整）。对比升级前后、方向切换及拖拽保存重启均无额外 `8px` 偏移，并覆盖主副屏之间的 DPI 切换和工作区钳位。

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
| 2026-12-19 | MS-T03。§2 增补跨语言版本和线协议验证，§3.3 冻结锁外采集、空跨线程 SDK 白名单及六步卸载，§5.2 新增 GA～GD 累积门禁。 |
| 2026-12-19 | MS-T03 GA 一轮修订。§3.1 同步连接管理权限；§5.2 增补 GC 有界恢复与线帧用例、GD 占位/动态水位及坐标回归，并统一 GB～GD 证据归档。 |
| 2026-12-20 | §5.1 记录 RC 标签、预发布草稿和候选产物版本口径。 |
| 2026-12-22 | 同步验证记录的版本目录链接。 |
