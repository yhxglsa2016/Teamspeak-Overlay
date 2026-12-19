# TeamSpeak Overlay — 产品需求与技术设计书（PRD & Technical Spec）

> **文档版本**：v1.2 Final（已通过 Codex 二轮全方案终审，全部 P0 / P1 / P2 闭环，`Ready for M0`）
> **UI 规范与原型**：[UI_SPEC.md](./UI_SPEC.md) · [prototype.html](./prototype.html)（注：原型仅作视觉参考，业务逻辑以本文档为准）
> **目标平台**：Windows 10 / 11 (x64)
> **技术栈**：Tauri v2（Rust + React 19 + TypeScript，`pnpm`，`NSIS` 安装包）+ TS3 C++17 Native Plugin（CMake / MSVC x64 `/MT` / Winsock2）
> **核心原则**：不注入游戏进程、不读取游戏内存、不使用游戏 Hook，仅通过标准 Windows 桌面窗口及 TeamSpeak 客户端提供的数据接口工作；极低后台占用；多悬浮窗实例与状态彻底解耦。

---

## 1. 项目概览与范围边界

### 1.1 项目背景与目标
构建一款面向 Windows 游戏玩家的轻量化 TeamSpeak 桌面悬浮窗客户端（Overlay），解决在窗口化 / 无边框全屏游戏过程中无法直观看到“谁在说话”与“谁进出频道”的痛点，并为后续接入语音机器人（歌词悬浮窗）预留解耦的多悬浮窗管理架构。

### 1.2 核心架构组成
1. **桌面客户端（Tauri v2）**：
   - 单实例常驻系统托盘，负责渲染独立悬浮窗与主设置界面。
   - 负责多源语音数据汇聚、会话隔离与仲裁、状态分发、安全配置持久化、多屏 DPI 坐标管理与模拟预览。
2. **双数据源接入**：
   - **TS6（含 TS5）**：通过 TeamSpeak 官方 **Remote Apps WebSocket API**（默认 `ws://127.0.0.1:5899`）接入。
   - **TS3（3.6.x Windows x64, API 26）**：通过本仓库统一开发的 **自制 C++17 插件（`.ts3_plugin`）** 实时采集事件，经本地 `127.0.0.1` 可信 TCP + NDJSON 主动推送给桌面客户端。
3. **多悬浮窗体系（独立窗口实例与状态隔离，互不干扰）**：
   - **悬浮窗 1（v1.0 核心交付）**：**语音悬浮窗**（当前频道成员常驻、说话高亮/沉默暗淡、超过 `N` 人动态席位折叠、闭麦/闭耳状态图标、进出频道临时动态条）。
   - **悬浮窗 2（v2.0 扩展，v1.0 预留框架与配置节点）**：**语音机器人歌词悬浮窗**，与语音悬浮窗在窗口实例、坐标、样式、显隐开关与数据通道上完全独立。

### 1.3 版本范围边界（In Scope vs. Out of Scope）

| 维度 | v1.0（本期交付） | 后续规划（v1.1+ / v2.0） |
| :--- | :--- | :--- |
| **系统平台** | Windows 10/11 x64（`NSIS` 安装包 + WebView2 Runtime 引导检查） | macOS / Linux |
| **游戏兼容范围** | 窗口化（正式支持）、无边框全屏（正式支持 + 事件驱动置顶恢复） | 独占全屏不保证可见；安全桌面/UAC 不支持；永不做进程注入或图形 Hook |
| **TS6 接入** | 官方 Remote Apps WebSocket API（9 态认证状态机、DPAPI 密钥保护、双初始化路径） | 多服务器同屏上下展示（复用多 `connectionId` 并发缓存，见 §9 后续演进计划） |
| **TS3 接入** | 自制 C++17 插件（SDK API 26, MSVC x64 `/MT`）+ 可信 TCP Bridge + `.ts3_plugin` 打包 | 多服务器 Handler 并发采集与同屏上下展示（见 §9 后续演进计划）；自动更新检查 |
| **悬浮窗 1（语音）** | 频道全员常驻、说话高亮/沉默暗淡、>N 人席位选择与行位分离折叠、进出动态条 | 拉取/缓存 TS 用户真实头像（v1.0 数据模型预留字段）；多服务器同屏上下分组展示模式 |
| **悬浮窗 2（歌词）** | 多悬浮窗管理框架、配置 Schema 预留（v1.0 不创建窗口、不监听端口） | 歌词悬浮窗 UI 渲染、机器人接入协议定型与实现 |
| **设置与调试** | 连接管理、样式与行为配置、单实例锁、托盘控制、开机自启、**内置 Mock（含固定剧本）** | 主题预设导入导出、多语言 i18n |

---

## 2. 总体系统架构

```mermaid
flowchart LR
    subgraph External["外部数据源"]
        TS6["TS6 / TS5 Client<br/>Remote Apps WS (:5899)"]
        TS3["TS3 Client + 自制插件<br/>(ts_overlay_bridge_win64.dll)"]
        BOT["[v2.0 预留] 语音机器人"]
    end

    subgraph Core["Tauri v2 Rust 后端 (src-tauri)"]
        SI["Single Instance Guard"]
        TS6A["TS6 WS Adapter<br/>(9 态认证机 + 双路径初始化)"]
        TS3S["TS3 Trusted TCP Bridge<br/>(127.0.0.1:23579 双向鉴权 NDJSON)"]
        MOCK["Mock 模拟引擎<br/>(固定剧本 + 随机模拟)"]
        ARB["Source Arbiter<br/>(会话隔离 + 优先级仲裁)"]
        STORE["Unified Voice State Store<br/>(sessionId/revision/seq + 增量分发)"]
        OM["Overlay Window Manager<br/>(多窗口/穿透/事件驱动TopMost/多屏DPI)"]
        CFG["Config & DPAPI Secrets<br/>(schemaVersion + 原子写入 + INI 派生)"]
        TRAY["System Tray & Optional Hotkey"]
    end

    subgraph UI["React 19 + TypeScript 多窗口前端"]
        MAIN["主设置窗口<br/>(window: main)"]
        OV1["悬浮窗 1: 语音状态<br/>(window: overlay-voice)"]
        OV2["[v2.0 预留] 悬浮窗 2: 歌词<br/>(window: overlay-lyrics)"]
    end

    TS6 <-->|WebSocket| TS6A
    TS3 <-->|Trusted TCP NDJSON| TS3S
    BOT -.->|v2.0 扩展| Core

    TS6A --> ARB
    TS3S --> ARB
    MOCK --> ARB
    ARB --> STORE

    STORE -->|定向快照 & 增量 Event/Channel| OV1
    STORE -->|source://status| MAIN

    MAIN <-->|Scoped Tauri Invoke| CFG
    MAIN <-->|Scoped Tauri Invoke| OM
    TRAY --> OM
    TRAY --> MAIN
```

### 核心设计原则
1. **单向状态流与增量推送**：所有来自 TS6、TS3 插件或 Mock 引擎的原始事件均在 Rust 后端归一化并打上会话版本号；初始化/切频道/重同步向 `overlay-voice` 定向推送全量快照，高频说话/属性变更推送小型增量，前端先完成监听再拉取当前快照并用 `revision` 消除竞态（若性能压测不达标则无缝切换为 Tauri Channel）。
2. **多窗口实例与状态隔离**：每个悬浮窗对应独立的 Tauri `WebviewWindow`、`overlay_id`、独立配置节点与独立事件频道（说明：WebView2 共享宿主运行时，隔离边界为独立窗口实例与状态隔离，不承诺独立操作系统进程）。
3. **宿主保护与故障隔离**：TS3 插件的网络故障、异常消息、连接失败及资源耗尽不得阻塞 TS3 宿主，通过严格线程生命周期管理与 C ABI 异常隔离降低宿主崩溃风险；TS6 未启动或拒绝授权时不得弹窗骚扰用户。

---

## 3. 数据源接入与协议规范

### 3.1 统一内部领域模型（Rust & TypeScript 共享契约）

> **精度规范**：所有跨 Rust / JS 边界的 64 位身份 ID（如 `connectionId`、`channelId`、`clientId`、`sessionId`）统一序列化为 **十进制字符串**，避免 JS `Number` 精度丢失。

```ts
export type DataSourceKind = "ts6" | "ts3" | "mock" | "none";
export type DataSourceMode = "auto" | "ts6" | "ts3";
export type TalkStatus = "silent" | "talking" | "whispering";
export type SyncState = "syncing" | "ready" | "invalidated";

export type Ts6AuthState =
  | "disconnected"
  | "connecting"
  | "authenticating"
  | "awaiting_approval"
  | "authenticated"
  | "synchronizing"
  | "ready"
  | "rejected"
  | "incompatible";

export interface SourceStatus {
  mode: DataSourceMode;
  activeSource: DataSourceKind;
  ts6: {
    authState: Ts6AuthState;
    inServer: boolean;
    ready: boolean;
    lastError: string | null;
  };
  ts3: {
    port: number | null;
    serverListening: boolean;
    pluginConnected: boolean;
    pluginAuthenticated: boolean;
    inServer: boolean;
    syncing: boolean;
    ready: boolean;
    pluginVersion: string | null;
    lastError: string | null;
  };
  mockEnabled: boolean;
}

export interface ChannelMember {
  /** 在当前数据源与连接内唯一，如 "ts6:1:42" 或 "ts3:1:42" */
  id: string;
  nickname: string;
  isSelf: boolean;
  talkStatus: TalkStatus;
  inputMuted: boolean;
  outputMuted: boolean;
  inputHardwareDisabled: boolean;
  /** 是否处于离开/AFK 状态（TS3: CLIENT_AWAY, TS6: away） */
  away: boolean;
  /** 是否正在录制频道音频（TS3: CLIENT_IS_RECORDING, TS6: isRecording） */
  isRecording: boolean;
  /** 是否为优先发言者/指挥官（TS3: CLIENT_IS_PRIORITY_SPEAKER, TS6: prioritySpeaker / isPrioritySpeaker，以 M0 样本为准），联动高位席位 */
  prioritySpeaker: boolean;
  /** 本次开始说话时间戳（用于同时发言超限时“先发言优先”） */
  talkStartedAtMs: number | null;
  /** 最近一次结束说话时间戳（用于 15 秒最近发言优先期计算） */
  lastTalkEndedAtMs: number | null;
  /** 预留给后续头像缓存功能，v1.0 为 null */
  avatarHash: string | null;
  avatarUrl: string | null;
}

export interface VoiceSnapshot {
  /** 标识本次有效连接/频道会话，切换或重连时递增 */
  sessionId: string;
  source: DataSourceKind;
  connectionId: string | null;
  selfClientId: string | null;
  syncState: SyncState;
  /** 单调递增快照版本号，用于前端去重与消除初始化竞态 */
  revision: number;
  serverName: string | null;
  channelId: string | null;
  channelName: string | null;
  members: ChannelMember[];
  updatedAtMs: number;
}

export interface VoiceDeltaEvent {
  sessionId: string;
  /** 所属快照版本号；同一 revision 内 sequence 从 1 单调递增 */
  revision: number;
  sequence: number;
  kind: "talk_changed" | "member_updated" | "member_joined" | "member_left";
  memberId: string;
  /** 字段缺失保持原值，显式 false 覆盖，显式 null 清空可空时间戳或头像字段 */
  patch?: VoiceMemberPatch;
  member?: ChannelMember;
  timestampMs: number;
}

export type VoiceMemberPatch = Partial<Omit<ChannelMember, "id">>;

export type ActivityKind = "join" | "leave";

export interface ChannelActivityEvent {
  eventId: string;
  sessionId: string;
  source: DataSourceKind;
  kind: ActivityKind;
  memberId: string;
  nickname: string;
  reason: string;
  timestampMs: number;
}
```

- Store 按提交顺序将 `voice://snapshot`、`voice://delta` 和 `voice://activity` 定向发送给 `overlay-voice`，将 `source://status` 定向发送给 `main`。
- `main` 与 `overlay-voice` 可调用只读的 `get_voice_snapshot`。调用方可传入 `sequenceChannel`，获取与快照在同一次加锁读取中取得的 `sequence`。推送的完整快照对应 `sequence = 0`。`get_source_status` 仅允许 `main` 调用。

### 3.2 会话重置与多源仲裁策略（Source Arbiter）

#### 会话强制重置规则
发生以下任一场景时，必须递增 `sessionId`、清空旧会话的成员表/发言状态/动态条，并通过新快照恢复；**重同步（`syncState === "syncing"`）期间严禁生成任何进出频道动态条**：
1. 数据源切换（含手动切换与自动切换）
2. 自己切换频道
3. 当前服务器 Tab 切换
4. WebSocket 或 TCP 断线重连
5. 客户端断开服务器
6. Mock 模拟模式开启或关闭

前端先完成监听注册并缓冲语音增量，再读取当前快照和序号。初始化及断序恢复按 `sessionId`、`revision` 和 `sequence` 回放尚未纳入快照的连续增量。恢复期间暂停接收动态条，旧会话或非就绪快照清空已有动态条。

#### 仲裁优先级（仅 `ready === true` 即已完成当前频道成员同步的数据源参与仲裁）
1. **Mock 临时接管**：开启 Mock 时强制覆盖真实源（含手动模式），关闭后立即恢复原模式并触发真实源快照重同步。
2. **用户手动锁定源**（`mode === "ts6"` 或 `mode === "ts3"`）：若手动指定的源未就绪，直接展示空快照，**绝不静默回退到另一数据源**。
3. **自动模式（`mode === "auto"`）**：
   - 若仅有一端 `ready == true`，选中该端。
   - 若两端同时 `ready == true`，优先级为：**自己最近 30 秒内实际发言的数据源 > 当前仍然有效的活动数据源（最短保持 10 秒防抖，但可被另一端“自己真实发言”或当前源失效立即打断） > 设置页配置的默认优先源（默认 TS6）**。
4. 若两端均未就绪：`activeSource = "none"`，向语音悬浮窗发送空快照。

> **内部接入模型（M2-T3）**：`src-tauri/src/sources/status.rs` 统一定义 `SourceSnapshotInput` / `SourceDeltaInput` / `SourceActivityInput`、`SourceStatusUpdate` 与就绪状态聚合辅助函数；`src-tauri/src/sources/arbiter.rs` 提供 `SourceArbiter` 与 `SourceResyncRequest`。快照、增量与进出动态必须携带当前仲裁会话的 `session_id` 与匹配 `source`，来自非活动源或过期源会话的输入一律丢弃且不污染 `VoiceStateStore`。自动仲裁中 `30_000ms` 自身发言窗口含边界（`<= 30_000ms`），`10_000ms` 活动源保持期在边界处解除；断线、失效快照或重认证时清空对应源的 `last_self_talk_ms`。TS3 分片或请求重同步期间暂不参与仲裁，保留同一语音会话的发言历史与最后一份成员缓存供恢复时比较；`next_recompute_deadline_ms()` 精确计算双源 Ready 下保持期或发言窗口到期时刻，就绪源可通过 `report_self_talk` 独立上报自身真实发言（`Talking` / `Whispering`）以立即抢占。切换活动源、会话重置（含应用启动、自己切频道、服务器 Tab 切换、断线重连、客户端断开服务器、Mock 开关）或关闭 Mock 时，仲裁器返回对应真实源的完整快照重同步请求。
>
> **运行时接线**：`src-tauri/src/sources/coordinator.rs` 的 `SourceCoordinator` 将 TS6、TS3 运行时、Mock 引擎与配置变更统一收口到同一个 `SourceArbiter`，所有状态更新、快照/增量提交与会话重置串行执行；提供 `apply_data_source_config` 在单次加锁内原子更新 `mode` 与 `defaultPreferred` 并执行一次仲裁，提供 `report_self_talk` / `next_arbitration_deadline_ms` / `arbitrate_if_due` 与零轮询可取消异步计时器 `ArbiterDeadlineTimer`（到达保持期或发言窗口到期时刻自动触发重算，状态变更自动取消重排，应用退出时有界超时干净停止）。仲裁器产生的重同步请求通过非阻塞回调派发回对应真实源适配器，回调不得重入协调器。Mock 开启/重启始终通过仲裁器分配全新 Mock 会话，关闭后立即恢复原仲裁模式并向已就绪 TS6 派发携带全新 `session_id` 的静默完整快照重同步（不生成进出动态）；TS3 在后台继续维护自身频道缓存，对应源激活或从 Mock 恢复时把最新缓存作为新仲裁会话的完整快照发布。后台增量不会写入活动语音存储或生成动态条。同一 TS3 语音会话提交完整快照时，先与旧缓存中的本人比较。若此前静默而现在发言或耳语，或发言开始时间较旧缓存推进，则记录新的发言并参与仲裁。重发同一轮发言快照不会刷新 30 秒窗口。TS3 切换频道或 Tab 时，先清除旧会话发言历史，再纳入新快照中的本人发言，执行一次完整仲裁。根据结果切换活动源或仅重建仍处于活动状态的 TS3 会话，随后发布仲裁计时截止时间。修改配置 `dataSource.mode` / `defaultPreferred` 时原子通知仲裁器重算（手动选择未就绪源展示空状态且不回退），修改 `dataSource.ts6Port` 时通过回执确认自动重启 TS6 适配器连接到新端口。

---

### 3.3 TS6（含 TS5）官方通道适配器规范

- **连接地址**：`ws://127.0.0.1:<port>`，默认端口 `5899`（设置页可配）。
- **前置引导**：需在 TS6 `Settings → Remote Apps` 中启用本地连接；M0 阶段需采集目标 TS6 客户端的脱敏真实协议样本作为 M2 解析与单测基线。
- **应用标识**：`identifier` 使用项目自有唯一标识，且须严格遵守 TS6 官方 Remote Apps API 规范——**仅允许小写字母 `a-z` 与点 `.`**（不含连字符 `-` 或数字，例如 `io.github.yhxglsa.teamspeakoverlay`），禁止使用易被误认为官方应用的 `com.teamspeak.*`。
- **9 态认证与重连状态机**：
  - `Disconnected` → `Connecting` → `Authenticating` → `AwaitingApproval`（禁止在等待期间重复发送授权请求）→ `Authenticated` → `Synchronizing`（等待自身 ID 与当前频道成员完整）→ `Ready`。
  - `Rejected`（用户拒绝授权或密钥被撤销）：**立即停止自动重复弹窗申请**，在设置页展示状态并提供「重新配对」按钮与 TS6 端撤销旧授权指引。（M0 TS6 6.0.0 实测确认：用户点击拒绝时，TS6 会直接以 `close(code: 1006)` 断开 WebSocket 而非下发 JSON 错误帧，因此 `AwaitingApproval` 阶段收到异常断连须判定进入 `Rejected`。）
  - `Incompatible`（协议版本/关键结构不兼容）：保留脱敏诊断信息并在设置页提示。
  - **密钥保留**：认证成功但响应未下发新 `apiKey` 时，保留本地已保存的有效密钥。
  - **重连退避**：指数退避（1s → 2s → 4s → 上限 8s）并加入 ±20% 随机抖动。每轮退避的前 3 次（`attempt < 3`）记录 `INFO`，后续记录 `DEBUG`。认证成功或显式重新配对重置重试计数，认证状态日志保留。
  - **M2-T1 实现约定**：`apiKey` 仅由 Rust 保存于 `%APPDATA%\TeamSpeakOverlay\ts6_apikey.dpapi`（Windows CurrentUser DPAPI 加密 + RAII `LocalFree` 与 `write_volatile` 明文清零 + 临时文件同步 + Windows 原子替换，文件损坏时认证层清理后按首次配对恢复，密钥不落 `config.json`、不下发前端且全级别日志不输出明文；日志目标过滤器强制锁定 `tungstenite` / `tokio_tungstenite` 上限为 `WARN`）；所有转发至下游的 JSON 帧（含初始 `auth` 响应及认证后业务帧）均递归剔除 `apiKey` 等敏感字段，含密钥或原始帧的传输/认证类型实现自定义脱敏 `Debug`；`last_error` 仅输出本地固定中文提示与安全分类码，严禁拼接远端 `status.message` 或 WS 关闭 `reason`。`Authenticated` 仅表示授权成功，频道同步由 M2-T2/M2-T4 显式推进 `Synchronizing` → `Ready`。`Repair`（重新配对）清除旧密钥并以空 `apiKey` 立即重连；`AwaitingApproval` 期间任何异常断连或等待超时、以及显式拒绝/撤销错误均进入 `Rejected` 并停止自动重试。本地 WebSocket 仅允许 `ws://127.0.0.1:<port>`，在 `WebSocketConfig` 层直接限制单消息/单帧上限为 `4 MiB`，默认连接超时 5s、认证响应超时 180s（可注入配置），退避抖动源可注入以便确定性测试；传输层发送均支持关闭取消信号，主动关闭不强推终态事件且 Close 帧与任务回收均有界超时（超时立即 `abort()`）。
  - **M2-T4 运行时实现约定**：应用在单实例初始化完成后自动创建 `Ts6Runtime`（使用 `config.data_source.ts6_port` 与 DPAPI `Ts6ApiKeyStore`；密钥存储不可用或适配器启动失败仅记录脱敏告警，不阻塞离线 Mock 体验）。认证监督器为每次新建连接/认证周期分配单调递增的 `connection_gen`，通过有界有序事件流（容量 `256`，队列饱和时主动触发可恢复断连重同步）向下游推送状态与脱敏帧；`Ts6Runtime` 仅处理匹配当前活跃 `connection_gen` 且处于已认证同步态（`Authenticated | Synchronizing | Ready`）的帧，断线/拒绝/重配对后递增最小可接受代号以彻底隔离并丢弃旧帧，且 `Ts6Status.ready` 必须同时满足已认证同步态与 `Ts6Session::is_ready()`（断线/拒绝/重配对绝不输出 `ready=true`）；`in_server` 仅在已认证同步态且当前连接已入服时为 `true`。消费帧后若 `Ts6Session::is_protocol_incompatible()` 为 `true`，`Ts6Runtime` 主动通知 `Ts6AuthClient` 推进至 `Ts6AuthState::Incompatible`（停止自动重试并输出本地固定中文提示）；解析到当前连接自身真实发言（`Talking` / `Whispering`，覆盖 `talkStatusChanged`、`clientPropertiesUpdated` 与初始 `auth` 快照）时，即使 TS6 当前非活动源也立即调用 `SourceCoordinator::report_self_talk_status` 触发仲裁抢占。认证/传输断连、拒绝、不兼容或重新配对时同步调用 `Ts6Session::disconnect` 重置协议状态并提交 `ready=false`；自己切频道、服务器 Tab 切换与客户端断开服务器分别通过仲裁器对应重置入口建立新 `session_id` 并静默重同步。`repair_ts6_pairing`（异步命令，仅限 `main` 窗口调用）实施单飞防重并在 `AwaitingApproval` 等待授权期直接拒绝重复调用；通过 `oneshot` 等待后端实际完成旧连接关闭与 `Ts6ApiKeyStore::clear()` 后才返回成功，清钥失败时返回明确中文错误且绝不假装清钥继续重连。运行中切换 `ts6Port` 区分目标端口与已生效端口（仅后端回执成功应用后更新已生效端口，运行时不可用/通道关闭必返错不静默 `Ok(())`），且当前处于 `Rejected` 状态切端口时必须保留 `Rejected` 状态不自动连接/不重发授权，仅在用户显式触发 `repair` 后再重新配对。`Ts6Runtime::shutdown` 带总体有界超时（`2s`，超时立即 `abort()`）并在关闭前先释放事件接收端以消除队列饱和死锁；应用退出时依次停止仲裁到期计时器、TS6 运行时并确保执行 `MockEngine::stop()`。
- **双初始化路径兼容**：
  - **路径 A（TS6 已在服务器，后启动 Overlay）**：从 `auth` 响应中的 `connections`（每项含 `id`、`clientId`、`channelInfos`、`clientInfos`、`properties`、`status`；实测已连接状态为 `status === 4`，其中 `clientInfos` 元素字段为 `id`、`channelId`、`properties`）与 `currentConnectionId` 构建初始状态。**M0 TS6 6.0.0 实测注意**：当用户停留在 TS6 设置页时，即使 `connections` 已有 `status === 4` 的活跃服务器连接，`currentConnectionId` 仍可能为 `0`；此时须回退选择 `connections` 中首个 `status === 4` 的活跃连接。
  - **路径 B（先启动 Overlay，TS6 后进入服务器）**：`auth` 返回空 `connections`，后续通过 `connectStatusChanged`（实测 `status`: `1` 连接中 → `2` 已连接并携带 `info.clientId` 作为 `selfClientId` → `3` 建立中 → `4` 已就绪，`0` 断开）、`serverPropertiesUpdated`、`channels`、`clientMoved`、`channelsSubscribed`、`clientPropertiesUpdated` 分阶段完成同步后进入 `Ready`。**M0 TS6 6.0.0 实测注意**：初始成员的 `clientMoved` 事件早于 `channelsSubscribed` 到达（真实顺序为 `channels → clientMoved → channelsSubscribed`，双服务器实测均一致），M2 适配器在 `Synchronizing` 阶段必须缓存并应用先到达的 `clientMoved`，严禁丢弃；多服务器并发连接时各事件均显式携带 `connectionId`，须按 `connectionId` 严格隔离状态。
- **宽容解析与防污染规则**：
  - 兼容字段别名并以 M0 TS6 6.0.0 实测样本冻结主映射：`talkStatusChanged` 为 `{ clientId, connectionId, isWhisper, status: 1|0 }`；`clientSelfPropertyUpdated` 省略 `clientId`，载荷为 `{ connectionId, flag, newValue, oldValue }`；`clientPropertiesUpdated.properties` 布尔字段为 `away`、`flagTalking`、`inputDeactivated`、`inputHardware`（`true`=启用）、`inputMuted`、`isPrioritySpeaker`、`isRecording`、`outputHardware`（`true`=启用）、`outputMuted`；`clientMoved` 中频道 ID 为十进制字符串而 `clientId`/`connectionId` 为数字。
  - 初始快照中 `away` / `isRecording` / `prioritySpeaker` 若缺失，默认视为 `false`；增量事件中**字段缺失表示保持原值**，只有明确的 `false` / `0` 才覆盖已有布尔状态。
  - 缺失 `clientId` 的 `clientSelfPropertyUpdated` 自动绑定到当前连接的 `selfClientId`。
  - 未知 ID / 非法枚举不得凭空创建成员；频道外耳语（非当前频道成员发来）不得把对方写入当前频道成员列表。
  - 归档脱敏与状态容错规则：`auth.connections[].status` 解析须显式区分 5 种真实状态 `Known(0..=4)` 与 `Redacted`（`[REDACTED]`）、`Missing`（字段缺失/null）、`Unknown`（未知数值/非法字符串/非法结构）。真实运行态（`Ts6Session::new()`）仅允许 `Known(Ready)` 即 `status === 4` 进入 `Ready`，`Redacted` / `Missing` / `Unknown` 即使携带完整 `clientId` / `clientInfos` / `channelInfos` 也绝不得判为活跃连接；仅显式离线归档样本回放构造器（`Ts6Session::new_for_redacted_fixture_replay()`）允许 `Redacted` 且携带快照负载的连接作为活跃回退候选，且该模式下 `Missing` / `Unknown` 仍拒绝进入 `Ready`。`auth` 帧 `status.code === 0` 但 `payload.connections` 非数组或关键字段类型破坏时，解析器须返回可识别的 `ProtocolError::IncompatiblePayload`，会话记录协议不兼容标记供下游运行时推进 `Incompatible`，不得静默忽略并卡死在 `Synchronizing`。未列入白名单的事件类型或事件类型被遮蔽为 `[REDACTED]` 时，解析器须无副作用忽略未知/被遮蔽事件。
  - 路径 A 当前连接选择规则：初始以 `auth.currentConnectionId` 为准；当 `currentConnectionId === 0` 时，必须严格保持协议原始 `connections[]` 数组顺序，在候选连接中优先选择首个 `status === 4`（`Known(Ready)`）的活跃连接，离线样本回放模式再回退至首个允许的脱敏活跃快照，禁止因 `BTreeMap` 按连接 ID 排序改变选择结果。
  - 当前连接跟踪与静默重置规则：初始以 `auth.currentConnectionId` 为准（为 `0` 时按上条回退）；多服务器并发时各 `connectionId` 状态独立缓存，非当前连接上其他成员的后台更新不产生活跃会话事件、不抢占当前显示；除显式 `currentConnectionIdChanged` / `currentConnectionChanged` / `activeConnectionChanged` 事件及非当前连接首次完成就绪同步外，由于 TS6 6.0.0 切换服务器 Tab 不下发独立的当前连接切换事件，当**自身**在另一已就绪连接上主动切换频道（`clientMoved` 且频道变化）、激活该服麦克风（`inputHardware: false→true` 或 `inputDeactivated: true→false`）或开口发言（`talkStatusChanged` / `flagTalking: true`）时，自动将该连接切换为当前活动连接并静默重置快照；当前连接收到 `connectStatusChanged status === 0` 断开时回退至其余就绪连接。连接切换、重连重置、自己切换频道与 `Synchronizing` 阶段均通过重置/完整快照静默处理，不生成成员进出动态事件；仅在当前连接 `Ready` 状态下他人的真实进出频道生成动态。自己切换频道时须清除该连接内所有成员的过期发言状态（`talk_status` 归 `Silent`、`talk_started_at_ms` 与 `last_talk_ended_at_ms` 均置空），仅依据新频道后续有效发言状态重建，且静默会话重置不得伪造 `last_talk_ended_at_ms`；`clientMoved` 中他人 `newChannelId === 0` 离服时须从该连接 `clients` 缓存彻底移除该 `client_id`，防止同连接复用该 ID 时继承旧昵称/静音/录音等身份属性。

---

### 3.4 TS3 自制插件与可信 TCP Bridge 规范

#### 3.4.1 SDK 依赖与 C++17 构建约束
- **支持范围**：v1.0 明确支持 **TS3 Client 3.6.x Windows x64（Plugin SDK API 26）**。
- **SDK 获取方式**：
  - 首选 **CMake `FetchContent`** 拉取官方 `teamspeak/ts3client-pluginsdk` 并锁定 API 26 对应完整 Git Commit Hash + 校验值（不直接将受版权声明约束的官方头文件硬拷贝进本仓库）。
  - 同时支持 `-DTS3_SDK_DIR=<local_path>` 本地路径覆盖，供离线或受限网络构建。
- **编译与 ABI 规范**：
  - 工具链：MSVC x64 Release，静态链接 CRT（`/MT`），确保在**未安装 Visual Studio / VC++ Redistributable 的干净 Windows 系统**中可直接被 TS3 加载。
  - 严格遵循官方 C ABI（`extern "C"` 与导出声明），完整实现 `ts3plugin_setFunctionPointers`、`ts3plugin_init`、`ts3plugin_shutdown` 等必需入口。
  - 所有由 SDK 分配的返回内存均使用 `ts3Functions.freeMemory` 释放；**严禁 C++ 异常跨越 C ABI 边界**（所有导出回调外层加 `noexcept` / `try-catch(...)` 兜底）。
  - 头文件顺序：`winsock2.h` / `ws2tcpip.h` 必须位于 `windows.h` 之前（并定义 `WIN32_LEAN_AND_MEAN`）。

#### 3.4.2 回调全集、线程模型与卸载生命周期
- **完整回调监听**：
  - 发言与连接：`ts3plugin_onTalkStatusChangeEvent`、`ts3plugin_onConnectStatusChangeEvent`、`ts3plugin_onServerStopEvent`、`ts3plugin_currentServerConnectionChanged`
  - 频道与成员移动：`ts3plugin_onClientMoveEvent`、`ts3plugin_onClientMoveMovedEvent`、`ts3plugin_onClientMoveTimeoutEvent`、`ts3plugin_onClientMoveSubscriptionEvent`（订阅可见性变化与真实进出区分，不触发虚假动态条）、`ts3plugin_onClientKickFromChannelEvent`、`ts3plugin_onClientKickFromServerEvent`、`ts3plugin_onClientBanFromServerEvent`、`ts3plugin_onChannelSubscribeFinishedEvent`
  - 属性与频道信息：`ts3plugin_onUpdateClientEvent`、`ts3plugin_onClientSelfVariableUpdateEvent`、`ts3plugin_onUpdateChannelEditedEvent`
- **多服务器 Tab 策略**：v1.0 仅跟踪当前选中的 `serverConnectionHandlerID`。插件启动时主动调用 `getCurrentServerConnectionHandlerID` 并在已连入状态（`STATUS_CONNECTION_ESTABLISHED`）下主动生成快照；切换 Tab 后重新抓快照，非当前 Handler 的事件一律忽略。
- **枚举细节**：
  - 初始快照遍历当前频道 SDK 成员列表，对自身和远端成员逐个调用 `getClientVariableAsInt(..., CLIENT_FLAG_TALKING, ...)`。成功返回的发言标志用于建立初始发言状态和开始时间。查询失败且无耳语状态时，初始快照回落为沉默，后续由宿主回调更新。
  - `STATUS_TALKING_WHILE_DISABLED = 2`（闭麦状态下说话）映射为 `"silent"`，不触发高亮也不抢占席位。
  - 本人向外耳语（`isWhispering`）或接收耳语时，快照与正在发言的回调增量均映射为 `whispering`。同一语音会话内，本人仍在发言时，普通发言回调、通用发言属性置位及同频道快照重拍均保留已确认的耳语状态，即使 SDK 耳语查询返回 false 或失败。停止发言、发言被禁用、自身切频道或重建语音会话时清除缓存的耳语状态。
  - 注意 `HARDWAREINPUT_DISABLED = 0`（0 表示禁用，1 表示启用），正确转换为布尔字段 `inputHardwareDisabled`。
- **M3-T4 实现约定**：`ts3-plugin/src/sdk/` 提供 `SdkClient` 与 RAII `SdkOwnedMemory`，所有 SDK 分配返回的字符串/数组内存统一在离开作用域时调用 `freeMemory` 释放并深拷贝为 `std::string`/`std::vector`；任一必需查询（连接状态、自身 ID、自身频道、频道成员列表）失败时快照降级为 `syncState = "invalidated"`，可选属性与名称查询失败时回落默认值或 `null`。当前 Handler 尚未就绪时，订阅完成、自身移动或频道更新回调可在 SDK 确认连接已建立后重新采集并静默发布有效快照。发送线程仍只读取缓存。`ts3-plugin/src/state/` 的 `PluginState` 在 `ts3plugin_init` 时主动调用 `getCurrentServerConnectionHandlerID` 并采集当前频道完整 `SnapshotPayload`（成员按 `clientId` 升序）；`voiceSessionId` 初始为 `1`，在插件重新初始化、当前 Handler 切换、自身切频道、连接离开/重新进入 `STATUS_CONNECTION_ESTABLISHED`、服务器停止时递增；`revision` 在每次快照重建时递增。除上述 15 个回调外，同时导出 `ts3plugin_onChannelSubscribeEvent`、`ts3plugin_onChannelUnsubscribeEvent`、`ts3plugin_onUpdateChannelEvent`：频道订阅、订阅可见性变化与频道信息更新只做静默完整快照重建，不生成虚假进出增量；真实成员进出、发言与属性变化通过 `StateEvent(Snapshot/Delta)` 发布到有界队列；`talk` 增量同时携带 `talkStartedAtMs`/`lastTalkEndedAtMs` 成员的 `properties` 补丁；移动/超时/踢出/封禁的 `member_left` 增量 `reason` 固定为 `moved|timeout|kick_channel|kick_server|ban`。所有回调入口均包裹 `try { ... } catch (...) {}`，严禁异常跨越 C ABI。
- **线程分工与安全卸载（`ts3plugin_shutdown`）**：
  - 回调线程仅查询必要 SDK 数据、深拷贝为纯值对象入队、更新内部状态缓存，**绝不持锁执行网络 I/O**；发送线程不调用未经确认线程安全的 SDK 函数，不保存任何 SDK 裸指针。
  - **M3-T5 队列接线**：`PluginState` 串行化频道缓存更新与事件发布。SDK 采集和快照复制都在队列锁外完成。消费者通过 `tryNextEvent()` 或带超时的 `waitNextEvent()` 取出纯值事件。插件关闭时 `stop()` 清空待发内容并拒绝入队，重新初始化时 `reset()` 清空队列并恢复接收，两者均唤醒当前等待者。
  - **M3-T6 工作线程接线**：`ts3plugin_init` 采集初始状态并启动一个网络工作线程。工作线程通过队列接口消费纯值事件并请求缓存快照，网络故障进入退避，TS3 回调继续更新缓存。Socket 使用非阻塞 Winsock，连接、读写就绪等待可唤醒，短暂的句柄操作与关闭使用同一互斥锁。
  - `shutdown` 严格执行 6 步：① 置位停止标志拒绝继续处理任务 → ② 唤醒退避条件变量并停止 EventQueue（其 `stop()` 同时拒绝入队、丢弃待发数据并唤醒消费者）→ ③ 对当前 Socket 执行 `shutdown(SD_BOTH)` 和 `closesocket()`，唤醒网络等待 → ④ `thread.join()` 等待线程退出、释放在途事件 → ⑤ 关闭 Winsock 事件并调用 `WSACleanup()` → ⑥ 返回允许 DLL 卸载。

#### 3.4.3 可信本地 TCP Bridge 协议（双向鉴权 + NDJSON）
- **绑定与安全**：
  - Rust Server 仅绑定 `127.0.0.1:<port>`（默认 `23579`），绑定前启用 `SO_EXCLUSIVEADDRUSE` 防止端口冲突被静默掩盖。
  - **双向共享密钥与 DPAPI 契约**：
    - `config.json` **不包含任何密钥**；TS6 `apiKey` 始终仅由 Rust 后端通过 Windows DPAPI（CurrentUser）加解密管理。
    - Bridge 256-bit 随机共享密钥由 Rust 生成，并以 **Base64 编码的 DPAPI（CurrentUser）密文 `tokenDpapi`** 写入派生文件 `%APPDATA%\TeamSpeakOverlay\ts3_bridge.ini`（仅含 `port` 与 `tokenDpapi`，文件 ACL 限制当前用户访问）。
    - TS3 C++ 插件读取 `ts3_bridge.ini` 后，通过 Windows 原生 `CryptUnprotectData`（`crypt32.lib`）在内存中解密 `tokenDpapi` 并用于 HMAC 计算，**严禁落盘明文**。（说明：CurrentUser DPAPI 用于防静态明文泄露与跨用户读取，不承诺隔离同 Windows 用户下的恶意进程。）
    - **派生 INI 格式冻结（M3-T3）**：`ts3_bridge.ini` 固定为 UTF-8 无 BOM、CRLF 行尾，首行节名 `[bridge]`，随后仅含 `port=<1024..=65535 十进制>` 与 `tokenDpapi=<标准 Base64（含 padding）的 CurrentUser DPAPI 密文>` 两行，禁止额外字段/注释/BOM；写入采用同目录临时文件写入并 `sync_all()` 后原子替换，并在文件上设置受保护 DACL（仅当前用户 SID、SYSTEM 与 Administrators 可完全访问），TS3 插件只读。每次启动校验格式、端口与密文可解密性：缺失、格式损坏或密文无法解密时重新生成 256-bit 密钥并重写 INI；Rust 与 C++ 解码 Base64 后重新编码并逐字比对，只接受规范文本。启动时若旧文本仅填充位非规范且密文可解密，则保留原密钥，原子重写规范编码并同步端口。仅端口漂移时同样保留原密钥。Rust 的配置、监听任务和握手状态共享同一个密钥所有者，最后一个引用释放时逐字节清零。
  - **线协议握手流程**（超时 5 秒，HMAC 算法固定为 **HMAC-SHA256**，Nonce 为 16 字节小写 hex，证明值为小写 hex；v1.0 仅允许 1 个已认证插件会话，新合法连接替代旧死连接）：
    1. Plugin → Server：`{"v":1,"type":"hello","pluginVersion":"1.0.0","ts3ApiVersion":26,"clientNonce":"<32hex>","tsMs":...}`
    2. Server → Plugin：`{"v":1,"type":"challenge","serverNonce":"<32hex>","serverProof":"<hmac_sha256(token, clientNonce + ':' + serverNonce)>"}`
    3. Plugin 校验 `serverProof`（防止误连占端口的无关程序）后回复：`{"v":1,"type":"auth","clientProof":"<hmac_sha256(token, serverNonce + ':' + clientNonce)>"}`
    4. Server 校验通过回复 `{"v":1,"type":"auth_ok","bridgeSessionId":"..."}`；未认证前任何数据帧立即断开。
- **消息传输与健壮性**：
  - 显式区分 `bridgeSessionId`（TCP 连接会话）与 `voiceSessionId`（语音频道会话）；所有数据帧携带 `bridgeSessionId` 与单调递增 `seq`；单帧默认上限 `64 KiB`（读取阶段流式限长防 OOM；大频道快照超过 `64 KiB` 时拆分为 `snapshot_chunk` 按 `chunkIndex`/`totalChunks` 重组，总上限 `512 KiB`）。
  - 完整处理 TCP 拆包、粘包、部分发送（loop send）、UTF-8 与 JSON 控制字符转义、非法 JSON/未知类型安全丢弃或断连。
  - **队列溢出与状态恢复（替代简单丢旧事件）**：
    - 插件最多暂存 256 条增量，另设一个快照待发槽位。仅合并队尾与新入队的同类 `talk` 或 `member_update`，且两条事件的 `voiceSessionId` 与 `clientId` 相同。合并保留最新发言状态和事件时间，按字段覆盖 `MemberPatch`，保留缺失字段并应用显式 `null`。
    - 队列满且新事件无法与队尾安全合并时，立即清除失效的待发内容并置位 `needs_resync`。期间回调继续更新频道缓存。消费者下次拉取时优先从缓存生成最新完整 `SnapshotPayload`，递增 `revision` 并恢复增量消费。服务端下发 `resync_req` 或重新鉴权成功时，发送线程可调用 `requestResync()` 触发相同流程。
    - 切换 Handler、自身切频道、断线或其他完整快照重建时，清除先前待发的增量。新会话的快照先于本会话后续增量。队列恢复沿用缓存当前的 `voiceSessionId`，并以完整快照替换消费端已有频道状态。
  - 心跳保持 5 秒发送 `ping`、15 秒无帧判超时；插件每次重连前**重新读取 `ts3_bridge.ini`**，用户修改端口后插件自动重连新端口，无需重启 TS3。
  - **M3-T6 插件客户端约定**：每次连接尝试前按冻结格式限长读取派生 INI，校验规范 Base64 与 DPAPI 解密后的 32 字节长度。插件只连接 IPv4 回环地址，失败后按 250 毫秒至 5 秒指数退避，鉴权成功后恢复初始退避间隔。握手使用系统随机数和 HMAC-SHA256，采用固定长度常量时间比较验证服务端证明，鉴权结束即清零 DPAPI 输出和客户端持有的原始密钥。收到 `auth_ok` 后从最新缓存发送全量快照，`seq` 从 1 开始，当前会话的 `resync_req` 触发新的缓存快照并沿用下一 `seq`。v1 的 `seq_gap` 请求没有服务端序列游标，尝试续接后再次收到 `seq_gap` 时断开并重新鉴权。大快照分片按 JSON 二次转义后的线帧大小预算并保留完整 UTF-8 字符，超出 512 KiB 总上限时结束连接。收到完整合法的服务端帧后更新心跳超时；半帧不延长超时。
  - **M3-T1 线协议冻结（v1，双向一致，NDJSON 编码）**：
    - **编码与帧边界**：所有控制帧与数据帧均为单个紧凑 JSON 对象（UTF-8，无多余空白，字段顺序固定为下列定义顺序），以单个 `\n` 结尾构成 NDJSON 行；单帧上限 `65536` 字节（不含终止 `\n`），超限立即在流式读取阶段失败，禁止先无限缓存。每条消息必须携带整数 `"v": 1` 与字符串 `"type"`；版本不匹配返回 `unsupported_version` 错误，未知类型返回 `unknown_type` 错误，未知字段忽略以保留前向兼容。所有 JSON 对象（含未知字段内的对象、成员对象及分片重组后的负载）均拒绝重复键，按转义还原后的键比较。普通帧返回 `malformed_json`，重组负载返回 `invalid_snapshot`。非 ASCII 字符按原始 UTF-8 输出，仅转义 `"`、`\` 与 `U+0000..U+001F` 控制字符。非法 UTF-8、非法 JSON、非对象顶层、缺字段或字段类型非法必须返回明确错误码，由调用方安全断连或丢弃（B01）。
    - **握手消息**：
      1. `hello`：`{"v":1,"type":"hello","pluginVersion":"<1..64 ASCII 无空白>","ts3ApiVersion":26,"clientNonce":"<32 位小写 hex>","tsMs":<u64>}`。
      2. `challenge`：`{"v":1,"type":"challenge","serverNonce":"<32 位小写 hex>","serverProof":"<64 位小写 hex>"}`。
      3. `auth`：`{"v":1,"type":"auth","clientProof":"<64 位小写 hex>"}`。
      4. `auth_ok`：`{"v":1,"type":"auth_ok","bridgeSessionId":"<1..64 位 ASCII 字母/数字/_/-，Server 每次鉴权成功新生成>"}`。
      5. `auth_err`（Server → Plugin）：`{"v":1,"type":"auth_err","code":"<unsupported_version|bad_hello|proof_mismatch|unauthenticated|timeout|busy>","message":"<可选，<=128 字符>"}`；`message` 缺省时省略该字段，仅用于本地可读诊断，不记录敏感值。
      - 证明原文严格为 `clientNonce + ":" + serverNonce`（`serverProof`）与 `serverNonce + ":" + clientNonce`（`clientProof`），`token` 为 DPAPI 解密后的 32 字节共享密钥，HMAC-SHA256 输出 32 字节并编码为 64 位小写 hex。Rust 握手消息和状态的调试格式化遮盖双方证明值。
    - **心跳与重同步**：`ping` / `pong` 均为 `{"v":1,"type":"ping","tsMs":<u64>}` 与 `{"v":1,"type":"pong","tsMs":<u64>}`（`pong` 回显触发它的 `ping.tsMs`），可在任意方向发送且不消耗 `seq`。重同步请求（Server → Plugin）为 `{"v":1,"type":"resync_req","bridgeSessionId":"<当前会话>","reason":"<seq_gap|server_request>"}`。
    - **数据帧公共头**：`bridgeSessionId` 标识单条已鉴权 TCP 连接会话（每次 `auth_ok` 重建，连接断开即失效）；`voiceSessionId` 为十进制无符号 64 位字符串，标识插件侧当前服务器/频道语音会话（切频道、换服务器或断开时递增，重同步时可沿用或递增）；`seq` 为无符号 64 位整数（`>=1`），在单个 `bridgeSessionId` 内对所有数据帧（`snapshot`、`snapshot_chunk`、`delta`）严格从 1 起逐帧加 1，握手/心跳/重同步控制帧不占用 `seq`。Server 发现 `seq` 非期望值时忽略并下发 `resync_req(reason=seq_gap)`，插件重发携带新快照（可递增 `voiceSessionId`）。所有数据帧字段顺序统一为 `v`、`type`、`bridgeSessionId`、`voiceSessionId`、`seq`，后接负载字段。
    - **`snapshot`**：`{"v":1,"type":"snapshot","bridgeSessionId":"...","voiceSessionId":"...","seq":N,"payload":<SnapshotPayload>}`。`SnapshotPayload` 字段顺序：`connectionId`（十进制字符串，TS3 `serverConnectionHandlerID`）、`selfClientId`（十进制字符串）、`syncState`（`syncing|ready|invalidated`）、`revision`（u64）、`serverName`（string|null）、`channelId`（十进制字符串）、`channelName`（string|null）、`updatedAtMs`（u64）、`members`（数组）。每个成员对象字段顺序：`clientId`（十进制字符串）、`nickname`、`isSelf`、`talkStatus`（`silent|talking|whispering`）、`inputMuted`、`outputMuted`、`inputHardwareDisabled`、`away`、`isRecording`、`prioritySpeaker`（以上均为 bool）、`talkStartedAtMs`（u64|null）、`lastTalkEndedAtMs`（u64|null）。
    - **`snapshot_chunk`**：`{"v":1,"type":"snapshot_chunk","bridgeSessionId":"...","voiceSessionId":"...","seq":N,"chunkIndex":I,"totalChunks":T,"data":"<SnapshotPayload JSON 文本片段>"}`。`chunkIndex` 从 0 开始，`totalChunks` 范围 `1..=1024`；`data` 为拼接后构成完整 `SnapshotPayload` JSON 文本的 UTF-8 片段（分片不得截断 UTF-8 字符），各片按 0、1、2… 严格顺序到达；任一片解码后 UTF-8 字节数累计不得超过 `524288` 字节；乱序/重复/跳号/元数据（`bridgeSessionId`、`voiceSessionId`、`totalChunks`）不一致/未收齐即视为拒绝并丢弃本轮分片，等待重同步；重组完成后按 `SnapshotPayload` 同规则解析校验，失败同样拒绝。
    - **`delta`**：`{"v":1,"type":"delta","bridgeSessionId":"...","voiceSessionId":"...","seq":N,"payload":<DeltaPayload>}`。`DeltaPayload` 字段顺序：`kind`（`talk|member_update|member_joined|member_left`）、`clientId`（十进制字符串）、`timestampMs`（u64），可选按序包含 `talkStatus`、`properties`（`MemberPatch` 对象，仅允许出现发生变化的成员字段，字段顺序同 Snapshot 成员：`nickname`、`talkStatus`、`inputMuted`、`outputMuted`、`inputHardwareDisabled`、`away`、`isRecording`、`prioritySpeaker`、`talkStartedAtMs`、`lastTalkEndedAtMs`，可空时间戳显式 `null` 表示清空）、`member`（完整成员对象，`member_joined` 必填）、`reason`。约束：`talk` 必须携带 `talkStatus`；`member_update` 必须携带 `properties`；`member_joined` 必须携带 `member`；`member_left` 不携带额外必填字段。
  - **跨语言确定性测试夹具（M3-T1）**：Rust 与 C++ 共同读取 `docs/fixtures/bridge/` 下的合成测试数据（不含真实密钥）：`messages.json`（消息规范化编解码与拒绝样例）、`b01_stream.json`（拆包/粘包/UTF-8 边界/非法 JSON/非法 UTF-8/64 KiB 精确边界与超长帧）、`b01_snapshot.json`（分片正常重组、乱序、缺片、元数据不一致与累计超过 512 KiB 拒绝）、`b02_auth_vectors.json`（SHA-256/HMAC-SHA256 与双向鉴权原文、证明值向量）。
  - **Rust Bridge Server 实现约定（M3-T2）**：`src-tauri/src/sources/ts3/{auth,session,server}.rs` 提供 `BridgeServer`、`BridgeServerConfig` 与 `BridgeEvent`；固定仅监听 `127.0.0.1` 并在绑定前启用 `SO_EXCLUSIVEADDRUSE`，默认握手超时 `5s`、心跳间隔 `5s`、无帧超时 `15s`（可注入更短超时用于测试）。服务端按冻结协议执行双向 HMAC-SHA256 握手，握手超时下发 `auth_err(code="timeout")` 并断开；未认证前收到数据帧或心跳下发 `auth_err(code="unauthenticated")` 或 `bad_hello` 并立即断开，绝不产出语音事件；同时仅允许一个已认证插件会话，已有活跃会话时新连接在合法 `hello` 或认证竞态阶段返回 `auth_err(code="busy")` 且不影响既有会话。认证后数据帧的 `bridgeSessionId` 不匹配直接断开；`seq` 严格从 `1` 起逐帧连续，发现断层时忽略该帧、重置未完成分片并下发 `resync_req(reason="seq_gap")`，插件重同步快照须使用服务端当前期望的下一 `seq` 续接并可递增 `voiceSessionId`；分片乱序/缺片/元数据不一致/累计超过 `512 KiB` 时丢弃本轮分片并下发 `resync_req(reason="server_request")`；传输序号连续的 `snapshot`、`snapshot_chunk`、`delta` 若早于已建立或正在组装的 `voiceSessionId`，则静默忽略，保留正在组装的分片及原期限。每轮首片开始组装时独立计时，默认 `5s`，心跳及后续分片均不延长期限。序号连续的完整快照可直接替换未完成分片。若增量打断分片或分片期限到达，立即丢弃本轮分片并请求 `resync_req(reason="server_request")`，打断分片的增量也会被丢弃。收到完整快照前暂停应用增量。发出 `server_request` 后，在等待对端响应期间合并重复请求。新的首片开始组装时解除请求合并，该轮再次超时或被增量打断时可再次请求。完整快照发布后恢复增量。非法 UTF-8/JSON/未知结构或超过 `64 KiB` 单帧在流式解码失败后安全断连；向上层通过 `BridgeEvent` 输出监听、TCP 鉴权阶段、同步开始、完整快照、增量与断开事件，事件负载仅含状态和语音数据；停机与连接异常均以有界超时取消全部后台任务并释放监听端口。Bridge 最多并行处理 16 条 TCP 连接（包括正在鉴权的连接）。

- **TS3 数据源运行时（M3-T7）**：`Ts3Runtime` 从已认证连接的快照及增量构建 `ts3:<connectionId>:<clientId>` 成员标识，交由 `SourceCoordinator` 与 `SourceArbiter` 决定可发布到语音存储的会话。完整快照含当前频道、自身成员及唯一成员 ID 时才置为 `ready`。真实进出频道才生成动态条；换频道、Tab、监听或重新同步时静默恢复。监听世代切换和活动连接断开立即清理旧会话缓存。共享运行时只消费当前世代的网络事件。有活跃的已认证连接时，旁路连接的握手起止仅更新待认证连接计数，保留活跃连接状态、用于比较发言轮次的快照缓存及原有 30 秒发言窗口。Store 发布回调只使用事件载荷，禁止回读 Store，包括可能同步内联的主线程调度。

#### 3.4.4 `.ts3_plugin` 打包与安装规范
- 统一产物命名：DLL 固定为 `plugins/ts_overlay_bridge_win64.dll`，打包文件为 `ts_overlay_bridge.ts3_plugin`（ZIP 根目录直接包含 `package.ini` 与 `plugins/`，不得多套一层外层目录）。
- `package.ini` 使用 UTF-8 无 BOM 扁平键值对格式（M0 实机验证安装器兼容性）：
  ```ini
  Name = TeamSpeak Overlay Bridge
  Type = Plugin
  Author = yhxglsa2016
  Version = 1.0.0
  Platforms = win64
  Description = TeamSpeak Overlay 语音悬浮窗桥接插件，通过本地可信 TCP 实时同步语音频道与发言状态。
  ```
- 打包脚本校验 x64 DLL、SDK API 26、所有已实现的 C ABI 导出、清单和 DLL 的作者/版本、简体中文描述、仅允许 `KERNEL32.dll`、`WS2_32.dll`、`CRYPT32.dll`、`bcrypt.dll` 的依赖列表、无动态 CRT，以及 ZIP 仅含清单和指定 DLL。
- `ts3-plugin/scripts/pack-plugin.ps1` 生成并验证独立插件包。Tauri 主配置将经验证的同一份插件包及安装说明打入 `<安装目录>/ts3-plugin/`。设置页「打开插件目录」只打开实际含有 `ts_overlay_bridge.ts3_plugin` 文件的目录，开发态可回退到工作区的 `ts3-plugin/`。

---

## 4. 多悬浮窗框架与二期歌词扩展设计

### 4.1 独立窗口管理与防白闪/防抢焦点机制

| 窗口属性（Tauri JSON / Rust） | 推荐值 | 说明 |
| :--- | :--- | :--- |
| `transparent` | `true` | WebView 与页面 `html/body` 均设为透明，半透明背景由 CSS 控制 |
| `decorations` | `false` | 移除系统边框与标题栏 |
| `shadow` | `false` | 防止透明窗口出现矩形阴影/黑框 |
| `alwaysOnTop` | `true` | 配合事件驱动置顶恢复 |
| `skipTaskbar` | `true` | 结合 `WS_EX_TOOLWINDOW` 兜底验证任务栏与 Alt+Tab 均隐藏 |
| `focus` / `focusable` | `false` | 禁止创建及锁定时激活抢占游戏焦点 |
| `visible` | 初始 `false` | **必须隐藏创建**，避免 WebView2 初始化白闪 |
| `resizable` | `false` | 禁用系统边缘拖拽 |
| `ignoreCursorEvents` | `true`（锁定时） | 启用 `WS_EX_TRANSPARENT \| WS_EX_LAYERED` |

**5 步无白闪初始化顺序**：
1. 以 `visible: false` 隐藏创建 `overlay-voice`。
2. WebView2 与前端加载完成并设置透明背景样式。
3. Rust 窗口管理器统一应用位置、尺寸、穿透、防激活与 `WS_EX_TOOLWINDOW` 兜底校验（每次切换锁定、重新显示或重建后均复核样式，防止 Tao 重算扩展样式时覆盖自定义标志）。
4. 前端注册事件监听并拉取当前快照。
5. 有有效内容（或处于编辑模式）时以无激活方式显示窗口。

**事件驱动置顶恢复（禁止常驻高频定时轮询 TopMost）**：
仅在以下事件触发时调用 Win32 `SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)`（绕过 Tao 属性相同跳过调用的限制）：
- Overlay 重新显示
- 检测到前台窗口切换（无边框全屏游戏切回）
- 显示器拓扑、分辨率或 DPI 变化
- 系统休眠恢复
- 用户从系统托盘触发「恢复置顶」

### 4.2 窗口生命周期、编辑模式与多屏 DPI 适配
- **生命周期与异常恢复**：
  - `locked` 视为**运行时交互状态**而非持久化开锁态：**每次应用启动（包括上次异常崩溃后重启）一律默认恢复锁定穿透模式**，绝不允许透明窗口意外拦截鼠标。
  - 无有效语音源且已锁定时自动隐藏窗口；无有效语音源且处于编辑模式时显示 3~4 条静态占位示例供对准位置。
  - 用户通过托盘隐藏悬浮窗时保留最新数据状态但停止前端渲染动画。
- **编辑模式切换**：
  - 设置页按钮 + 系统托盘菜单均可切换「锁定穿透 / 解锁编辑」。
  - 编辑模式优先保持不抢焦点（`WS_EX_NOACTIVATE`），仅恢复鼠标交互与拖拽条（M0 实机验证拖拽兼容性）；编辑态顶部快捷锁定按钮与前端共享确定性逻辑矩形（相对编辑框左上角 `x=140, y=10, w=68, h=20`，动态条向上时编辑框距窗口顶部 `46px`，两态最小逻辑宽 `216px`），Win32 顶层命中区按 `userScale * dpi / 96` 与半开区间 `[left, right) × [top, bottom)` 计算，且仅当按下与松开均在按钮内时触发锁定；拖拽结束通过单次 300ms Win32 防抖计时器触发（触发即销毁，无常驻轮询）按当前显示器工作区保存逻辑坐标与 `monitorId`，后续无位移点击不丢弃待提交坐标，应用退出前冲刷未提交坐标。
  - 两态始终保留相同的顶部控制栏槽位与外框内边距。切换时原生窗口位置、尺寸及成员屏幕像素坐标保持恒定，控制栏和编辑外框仅变更可见样式。锁定时整个窗口（含透明槽位）鼠标穿透。
  - 锁定状态切换严格遵循原子顺序：先修改并复核 Win32 扩展样式生效，再提交运行态 `locked`；若锁定穿透失败，绝不误报已锁定并立即保护性隐藏窗口，防止透明窗口拦截鼠标。
  - **可选全局快捷键**：**默认禁用**。支持切换语音悬浮窗的锁定／编辑与显示／隐藏，两项动作与托盘共用 `OverlayManager` 的运行状态和事件。仅用 Windows `RegisterHotKey` 注册到应用自身的主窗口，屏蔽长按连发。快捷键须含 Ctrl、Alt 或 Shift 的至少一项，加主键盘区字母、数字、F1–F11／F13–F24 或支持的导航、编辑与标点键（`[`、`]`、`-`、`=`、反引号、反斜杠、`;`、单引号、`,`、`.`、`/`）。录制优先按 `KeyboardEvent.code` 识别物理键位，Ctrl 或 Alt 组合在中文输入法标记为合成态时继续识别。小键盘按键暂不支持，两项动作不能绑定相同组合。录制期间已注册按键由设置页接收，暂停悬浮窗动作。Esc、切换设置页或主窗口失焦可取消录制。开始与取消按会话顺序处理，已取消或淘汰的会话无法重新进入录制。设置页先建立原生录制监听，再允许启动录制。原生录制事件投递失败时结束本次录制，后续快捷键恢复悬浮窗动作。原生确认启动后，设置页在录制期间每 500 毫秒及窗口获焦时读取当前会话，发现会话已结束或不匹配时退出录制并提示重新录制。系统注册冲突时显示中文错误，保留原注册与配置。
- **多显示器与混合 DPI 规则**：
  - 合法支持多显示器负坐标（如副屏在主屏左侧/上方）。
  - 保存所属显示器标识（Windows `MONITORINFOEXW.szDevice`）+ 相对工作区的逻辑坐标；窗口尺寸、系统 DPI（100%/125%/150%/200%）与用户缩放比例分别管理。
  - 启动、显示器拓扑变更、内容尺寸变化、缩放调整或拖拽提交时均**校验完整窗口矩形**是否可见（非仅检查左上角）：局部越过当前所属显示器边缘时优先钳位贴回该显示器工作区内并持久化，目标显示器拔出/不可用或无法容纳时自动回退至主屏安全位置 `(24, 24)` 并持久化；跨不同 DPI 显示器拖动时依据 `(baseLogicalSize, userScale, newDpi)` 重新计算物理尺寸，消除累乘漂移。
  - 运行态事件 `overlay://state` 定向推送至 `main` 与 `overlay-voice`。`VoiceOverlayRuntimeState.workAreaLogicalHeight` 表示所属显示器工作区逻辑高度，供动态条方向判定。前端按 §4.1 完成透明样式、事件注册和语音快照恢复后调用 `overlay_ready`。`set_voice_overlay_locked`、`set_voice_overlay_visible`、`reset_voice_overlay_position`、`recover_voice_overlay_topmost` 仅限 `main` 调用。`overlay_ready` 与 `set_voice_overlay_content_size` 仅限 `overlay-voice` 调用。`get_overlay_state` 与只允许锁定的 `lock_voice_overlay` 允许两窗口调用。
  - `set_voice_overlay_content_size` 的 `topOffsetLogical` 默认 `30px`，对应两态固定控制栏槽位。动态条向上时，两态共用 `76px`，其中末尾 `30px` 为控制栏及间距。成员锚点仍以保存的 `logicalY` 为准，物理窗口顶部扣除按用户缩放与 DPI 换算的偏移并受工作区边界保护。拖拽提交先约束完整窗口，再扣除运行态偏移保存成员锚点。配置同步与重置位置也按锚点计算，临时偏移不写入配置。

### 4.3 二期「语音机器人歌词悬浮窗」预留规范（v2.0）
- v1.0 在 `OverlayRegistry` 与 `AppConfig.overlays` 中预留 `lyrics` 节点（位置、显隐、外观等基础结构），但 **v1.0 不创建 `overlay-lyrics` 窗口、不监听任何歌词端口**。
- `overlays.lyrics` 独立保存 `enabled: false`、`visible: false`、逻辑坐标 `(24, 320)`、`monitorId: null`、`bgOpacity: 0.58`、`scale: 1.0` 与 `align: "left"` 作为默认值。透明度与缩放采用语音窗的同一合法范围。
- 二期具体接入方式（本地 HTTP / WebSocket / 远程机器人中继）延后至 v2.0 需求评审时再最终锁定，避免过早绑定回环限制。

---

## 5. 悬浮窗 1：语音悬浮窗详细产品与交互规格

### 5.1 视觉风格与成员行设计（详见 [UI_SPEC.md](./UI_SPEC.md)）
- **整体风格**：FPS 低遮挡**独立轻量胶囊条 + `18px` 圆形头像亮环**（行高 `26px`，贴合昵称自适应宽度 `104~168px`）；支持背景透明度（0% ~ 90%，默认 58%）、整体缩放（75% ~ 150%，默认 100%）、高亮色（默认 `#22C55E`）、左/右对齐方向。
- **布局稳定性**：成员行采用**固定行高与稳定宽度**，说话时通过头像外圈亮环、文字纯白与淡主题色底纹强调，**严禁通过字重加粗导致文字宽度跳变或行抖动**。
- **昵称安全渲染**：严格按纯文本渲染，正确处理 Emoji、组合字符与截断（`ellipsis`），过滤不可见异常控制字符。
- **单行元素与右侧防拥挤规则**：
  - 左侧：统一 `18px` 圆形头像槽位（v1.0 首字母微标，v1.1 真实头像零布局改动无缝替换；说话亮主题色外环、耳语亮琥珀色 `#F59E0B` 外环、沉默降亮降饱和）。
  - 中间：昵称（`12px`，`max-width: 110px`）。
  - 右侧状态图标区：**最多显示 2 个 `12px` 图标（最大锁死 `27px` 宽）**，按优先级 `正在录音 > 离开(Away) > 闭耳 > 闭麦/硬件无麦` 展示，且 `Away` 互斥替代闭麦/闭耳。

### 5.2 超过 `N` 人动态席位折叠算法（席位选择与视觉行位分离）
设配置项 `maxVisibleUsers = N`（默认 `8`，范围 `3 ~ 20`，大小频道统一以 `N` 为阈值，不硬编码 `8`）：

1. **核心约束**：
   - 成员列表显示行数**严格 `<= N`**。
   - 正在说话人数 `<= N` 时，保证所有当前频道发言者可见。
   - 正在说话人数 `> N` 时，**优先保留正在说话的 `prioritySpeaker`（指挥官）与已可见发言者**（其余按 `talkStartedAtMs` 先发言优先，相同时间按稳定 `memberId` 决胜），底部折叠角标额外提示隐藏发言者数量，例如：**`+4 人 · 2 说话中`**。
2. **当 `members.length <= N`**：
   - 全员展示，按 **`isSelf desc, prioritySpeaker desc, nickname asc, id asc`** 稳定排序（自己与优先发言者自然位居高位），仅做高亮过渡，列表不上下跳动。
3. **当 `members.length > N`（席位选择与视觉排列分离）**：
   - **目标席位优先级**：
     1. 当前正在说话 / 耳语（`talkStatus !== "silent"`，同级内 `prioritySpeaker` 优先）
     2. 刚结束发言的短期保护成员（`lastTalkEndedAtMs` 在 `1,500ms` 内，允许被新的真实发言者抢占）
     3. 优先发言者（`prioritySpeaker === true`，常驻前排保护，不被普通沉默成员挤进折叠区）
     4. 最近 `15 秒` 内发过言的成员（从 `lastTalkEndedAtMs` 起算）
     5. 自己（`isSelf == true`）
     6. 其他沉默成员（按 `nickname asc, id asc` 补位）
   - **行位稳定替换规则**：
     - 已经在可见 `N` 槽位中的成员**尽量保持原行位置不变**。
     - 当屏幕外成员 K 开口说话需要顶入时，优先替换当前 `N` 槽位中优先级最低的一名沉默成员所在的那一行，其余 `N-1` 行原地不动；K 停止说话后无需立刻把原成员换回。
     - **满席全员发言例外规则**：当 `N` 个可见槽位全部都在发言、且新开口者具备更高入选资格时，按 **`prioritySpeaker 优先 → 已可见优先 → talkStartedAtMs 升序 → memberId 升序`** 计算最终入选 `N` 人，新入选者直接替换落选者所在行，其余 `N-1` 行保持原位。
   - **时间与防抖参数**：
     - 新发言者进入延迟：`0 ms`
     - 发言结束视觉高亮缓冲：`250 ms`
     - 席位短期保护：`1,500 ms`
     - 最近发言优先期：`15 s`（配合轻量到期定时器，即使无新语音事件到达，到期后也能按需更新席位状态）
     - 颜色/透明度动画：`120 ~ 180 ms`

### 5.3 进出频道临时动态条（Activity Feed）
- **展开方向**：默认位于成员列表上方。靠近工作区顶部且上方空间不足时向下展开。方向按最大 3 条高度（`76px`）、成员区缩放高度与工作区可用空间判定。向上动态条使用编辑框外的独立透明层，仅在锁定态显示，条目贴底并与首个成员胶囊相距 `4px`。向下展开时，动态条与列表底部（有折叠角标时为角标底部）相距 `4px`。同侧 0～3 条的增删与退场保持成员位置不变。
- **内容与限流**：`+ {nickname} 进入频道` / `- {nickname} 离开频道`；默认停留 `4 秒`（可配 `2 ~ 10s` 或关闭），最多同时显示 `3 条`，超额淘汰最早一条（被淘汰旧条立即移除，任意时刻含 160ms 退场条目在内总渲染数严格 `<= 3`）；最后一条自然到期时完整播放退场动画后卸载；重同步/自己切频道或会话切换/暂停时立即清空退场状态且静默不触发。动态条关闭期间仍需消费当前就绪会话的事件 ID，重新启用后不得重播缓存中的历史事件。

---

## 6. 设置界面、单实例、系统托盘与模拟预览

### 6.1 单实例、端口冲突与配置一致性
- **单实例锁**：v1.0 必选 `tauri-plugin-single-instance`，作为 Rust 端**第一个注册的插件**；二次启动时仅唤起已有主窗口，不重复创建托盘/悬浮窗/TCP Server/热键。
- **配置唯一真相源**：
  - 统一路径：`%APPDATA%\TeamSpeakOverlay\`（Rust 与 TS3 插件解析完全一致）。
  - 主配置文件 `config.json`（含 `schemaVersion`、迁移逻辑与损坏时自动备份并恢复默认配置）为唯一真相源；`ts3_bridge.ini` 为派生文件，插件只读。
  - `schemaVersion: 1` 的顶层包含 `dataSource`、`overlays` 与 `system`。两端字段定义见 [Rust 配置模型](../src-tauri/src/config/model.rs) 与 [TypeScript 配置类型](../src/types/config.ts)，默认值以 [共同测试夹具](../src/types/config.defaults.test.json) 校验。
  - `system` 包含 `autoStart`（默认 `false`）、`minimizeToTrayOnClose`（默认 `true`）、`closeBehaviorRemembered`（默认 `false`）、`hotkeyEnabled`（默认 `false`）、`toggleLockHotkey` 与 `toggleVisibilityHotkey`（都默认 `null`）。旧版 `schemaVersion: 1` 缺少 `toggleVisibilityHotkey` 或 `closeBehaviorRemembered` 时分别按 `null` 和 `false` 读取，保留已有设置。两个组合以 `Ctrl+Alt+Shift+主键` 顺序保存所选修饰键，可逐项清空。保留绑定时可关闭快捷键总开关，应用会注销快捷键。
  - 首次启动写入默认值。缺少版本号或版本为 `0` 时补齐缺失字段，校验成功后迁移至 `1`。损坏或结构、字段校验失败时，先将原文件内容备份到同目录的 `config.corrupt.<timestamp>.json` 再恢复默认值，时间戳附进程号和序号以避免覆盖。检测到较新版本时保留原文件，并向配置命令返回升级提示。若读取、备份或恢复失败，配置命令返回对应错误，可在修复后重启应用。
  - 写入时同步同目录临时文件，Windows 用 `MoveFileExW` 原子替换（`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`）。替换成功后才更新内存配置；失败时保留上次成功保存的配置。
  - **字段级补丁与竞态防护**：`ConfigStore::apply_patch` 在配置互斥锁内基于最新已提交状态合并 `AppConfigPatch`（仅允许 `dataSource` 的 `mode` / `defaultPreferred` / `ts6Port` 与 `overlays.voice` 的 `maxVisibleUsers` / `bgOpacity` / `scale` / `accentColor` / `align` / `activityFeedEnabled` / `activityFeedDurationSec`），校验后原子写盘并返回合并后的最新完整 `AppConfig`。补丁严格拒绝未知字段、越界字段、`locked` 与任何密钥字段；外观/行为补丁不携带 `visible` / `x` / `y` / `monitorId`，因此不会覆盖由拖拽或托盘刚刚落盘的最新位置/显隐状态。设置页对连续滑块输入按 `120ms` 合并补丁并串行提交 `patch_config`，避免高频整份写盘；悬浮窗位置/显隐持久化或配置应用失败时，命令显式向前端返回错误并刷新最新配置，不再静默吞掉写盘错误。
  - **端口修改原子流程与失败恢复**：校验端口合法性且不与 TS6 端口相同 → 尝试绑定新端口（`SO_EXCLUSIVEADDRUSE`）→ 绑定成功后先原子写入 `config.json` 再原子重写 `ts3_bridge.ini`；若 INI 写入失败则回滚 `config.json` 与监听端口并报错；每次启动时主动校验并重新派生 `ts3_bridge.ini` 以自愈历史不一致。
  - **M3-T3 运行时端口切换实现**：主窗口专用命令 `set_ts3_bridge_port({ port })` 执行上述事务并返回生效端口数值（不返回密钥或 `tokenDpapi`）；每次切换生成新的 256-bit Bridge 共享密钥与 `tokenDpapi`，先绑定新监听再提交主配置与派生 INI，提交时清除旧会话并将运行时事件切换至新监听世代，随后停止旧监听并释放旧端口；主配置或 INI 任一步失败时停止新监听、回滚主配置与派生 INI 并保持原监听与旧密钥有效。应用启动时初始化 Bridge 派生文件与监听，启动绑定失败时仍可通过专用命令保存端口重试，退出时停止监听并释放端口。`patch_config` 将 `ts3BridgePort` 作为未知字段拒绝（包括原值）。`update_config` 兼容带有原端口的完整配置，由 `ConfigStore::commit` 拒绝端口变更。仅专用命令可以修改该端口。
- **密钥安全与窗口权限**：
  - TS6 `apiKey`（仅 Rust）与 Bridge 共享 `tokenDpapi`（Rust 加密、C++ 插件内存解密）均由 **Windows DPAPI（CurrentUser）** 保护，不进入前端 React 状态、不落明文到 `config.json` 或 `ts3_bridge.ini`、Debug 原始日志同样强制脱敏。
  - Tauri v2 Capabilities 与自定义 Command 均显式按窗口鉴权（校验 `window.label()`）：`overlay-voice` 仅允许只读拉取状态、保存自身拖拽坐标与触发自身锁定；配置修改/配对/托盘控制仅限 `main` 窗口调用。
  - 配置 IPC 中，`main` 可调用 `get_config`、`update_config({ config })` 读取及完整替换配置，或调用 `patch_config({ patch })` 仅提交字段级补丁并获取合并后的最新完整配置（`patch_config` 同样仅限 `main`）。两窗口均可调用 `save_voice_overlay_position({ position: { x, y, monitorId } })`，此命令只保存语音窗逻辑坐标与显示器标识。完整配置、补丁与位置对象均拒绝未知字段，补丁额外拒绝 `locked`、密钥与运行态坐标/显隐字段。
  - 仅 `main` 可调用 `get_system_status`、`set_system_setting({ change: { setting, value } })` 、`set_hotkey_recording({ session, active })` 与 `confirm_main_close({ minimizeToTray, remember })`。`get_system_status` 返回 `recordingSession`（当前录制会话编号或 `null`）。系统设置通过专用命令逐字段提交，提交成功后通过 `system://status` 定向刷新设置页，失败后重新读取系统状态。通用全量更新须保留当前 `system`，通用补丁拒绝 `system`。开机自启以配置为准，在应用启动时同步当前用户的 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `TeamSpeakOverlay` 值。启动项使用双引号包住当前可执行文件绝对路径，附固定的 `--autostart` 参数。自启变更先更新启动项，再原子写盘，写盘失败时回滚启动项。快捷键变更先保留旧组合并注册候选组合，再原子写盘和注销旧组合。失败时回滚配置与注册。若恢复配置失败，以已保存的候选配置选择动作。若恢复注册失败，只派发仍在系统中注册且对应有效动作的组合。设置页显示实际生效的绑定和中文错误，直到下一次快捷键变更成功。启动同步失败也在设置页显示中文错误。
  - 仅 `main` 可调用 `open_logs_directory` 与 `get_diagnostics_info`。日志固定输出至 `%APPDATA%\TeamSpeakOverlay\logs\teamspeak-overlay.log`，基于 `tracing` + `tracing-appender` 有界非阻塞写入并实现精确字节轮转：单文件上限 `5 MiB`（`5,242,880` 字节），最多保留 `5` 个文件（当前文件与 `.1`～`.4` 历史文件，超出自动删除最旧文件），普通日志行若写入后将超过上限则先整体轮转再写入新文件，仅单行本身超限时按合法 UTF-8 字符边界（`is_char_boundary`）安全拆分；轮转失败进入有界退避恢复态，保留已推进步骤不重复淘汰历史文件、重新打开当前文件并按实际长度校准字节数，恢复期间丢弃任何会导致超限的追加并累计丢弃字节，普通写入错误与轮转错误分别计数，故障解除后恢复写入与轮转；非阻塞队列采用有损饱和策略（`lossy(true)`），极端积压时丢弃新日志并计数而不阻塞业务线程；应用退出前冲刷剩余日志，主线程调度失败时仍执行保存配置与日志冲刷等非 UI 收尾后退出。所有日志级别（含 `DEBUG` / `TRACE`）在 `tracing` 字段访问阶段即按字段名整体遮蔽 `apiKey`、`token`、`tokenDpapi`、`clientProof`、`serverProof`、`authorization`、`secret`、`cookie` 等凭据、个人标识与无法确认安全性的原始载荷字段，其余字段与消息文本经文本过滤并在写入磁盘前逐行二次脱敏（覆盖敏感对象和数组、多段 Cookie、Bearer／Basic 跨行续段、未加引号多词值及多次转义嵌套 JSON），且 `INFO` 及以上不写入完整昵称、远程服务器地址或唯一 UID（默认仅使用长度摘要 helper）。模块名与消息使用 ` | ` 分隔，避免模块路径末尾的 `server` 被识别成隐私字段。TS3 Bridge 监听启停日志记录实际本机回环端口；命令边界错误统一经 `src-tauri/src/errors.rs` 转换为脱敏后的可读简体中文提示；打开日志目录失败提示“无法在资源管理器中打开日志目录”，插件目录失败提示“无法在资源管理器中打开插件目录”。

> M1-T4 起由 `OverlayManager` 与 `OverlayRegistry` 统一管理窗口生命周期：仅创建 `main` 与 `overlay-voice`（`overlay-lyrics` 仅作预留登记，不创建窗口）。语音悬浮窗隐藏创建并默认锁定，前端确认文档透明后调用 `overlay_ready`；锁定且无有效数据时自动隐藏，解锁编辑态显示 4 条静态占位成员并支持无激活拖拽与快捷锁定。其余模块按里程碑接入。
>
> M2-T4 起新增异步 `repair_ts6_pairing` 命令并仅限 `main` 窗口调用（在 `capabilities/main.json`、`build.rs`、`lib.rs` 权限测试与命令内 `window_auth` 鉴权保持一致），单飞防重、等待授权期拒绝重复触发并等待真实清钥回执；`ConfigStore` 持锁维护单调递增 `revision: u64`（`update` / `apply_patch` 写盘成功返回 `(AppConfig, revision)`），`ConfigSyncCoordinator` 按 `last_applied_revision` 串行应用并拒绝并发交错的过期旧版本覆盖新运行态；`update_config` / `patch_config` 依次尝试同步悬浮窗、`SourceCoordinator::apply_data_source_config` 与 `Ts6Runtime::set_port`（不因单项失败跳过后续子系统，聚合全部错误返回）。

### 6.2 设置界面与系统托盘
- **错误与提醒**：操作失败、提交校验错误和需要处理的系统或数据源警告使用居中的 Fluent Dark 模态框，支持「知道了」、Esc 和遮罩关闭。成功结果使用轻量状态提示。
- **设置页模块**：连接与数据源（TS6 状态与配对、TS3 状态/端口/插件安装指引、Mock 预览面板）、语音悬浮窗（显隐/锁定/重置位置、最大人数 `N`、动态条设置、外观与对齐）、扩展悬浮窗（v2.0 歌词占位卡片）、通用与系统（开机自启、关闭最小化到托盘、默认禁用的快捷键录制、结构化分级轮转日志与一键打开目录）。
- **Mock 模拟预览**：通过统一 `VoiceStateStore` 分发快照、增量与动态事件，支持**可重复的固定测试剧本** `s01`（12 人频道快速轮流插话）、`s02`（12 人频道 10 人同时发言与满席优先发言者插话）、`s03`（人数在 `N` 与 `N+1` 之间反复进出，`N` 取当前配置 `overlays.voice.maxVisibleUsers` 并钳位至 `3..=20`，`N = 8` 保持经典行为，同一 `(script, N)` 重复执行完全确定，成员命名池扩至 22 人）与 `showcase`（综合状态演示），支持显式 `seed` 的确定性随机模拟（自动生成种子限制在 JavaScript 安全整数 `1..=9007199254740991` 内，界面展示的种子可原样复现），以及手动快捷控制（加载 5 人/12 人预设、第 11 人插话开关、10 人同时发言含优先发言者、耳语切换、成员进出频道、闭麦、闭耳、硬件禁用、Away、录音、优先发言者开关与重置）。固定 12 人手动动作会校验标准成员 ID 集合（`mock:1:1001`～`mock:1:1012`）是否完整，任一缺失时先原子切回标准 12 人预设再执行，避免半途 `UnknownMember` 与部分状态污染。开启、切换、关闭或重置 Mock 时均先递增单调 `task_generation` 并终止旧模拟任务再触发会话重置，旧任务不得向新会话泄漏增量或动态事件；剧本/随机后台线程自然退出回调前严格校验 `task_generation` 仍匹配当前任务才清除运行中标记并向 `main` 定向推送 `mock://state` 事件刷新 Mock 面板，避免切换预设或退出时的过期回调竞态。Mock 控制命令 `get_mock_state`、`start_mock_preset`、`run_mock_script`（可选 `maxVisibleUsers`，缺省读取后端当前配置 `N`）、`start_mock_random`、`trigger_mock_action`、`stop_mock` 仅允许 `main` 窗口调用。
- **系统托盘**：左键/双击唤起设置页；右键菜单提供「显示/隐藏 语音悬浮窗」「解锁位置/锁定穿透」「恢复悬浮窗置顶」「打开设置」「退出程序」。`src-tauri/src/tray/` 在单实例插件之后创建唯一系统托盘，图标按「编辑态琥珀 > 已连入绿 > 未连接灰」切换，并通过 `OverlayManager` / `VoiceStateStore` 与设置页共享运行状态。
- **启动与退出**：Windows 登录自启时在托盘启动，手动启动时打开设置页。主窗口收到关闭请求时，如未记住关闭习惯，先阻止关闭并向 `main` 发送 `system://close-prompt`，由设置窗口询问「最小化到托盘」或「退出软件」。勾选记住时，先原子保存行为及 `closeBehaviorRemembered = true`，再执行所选动作。未勾选只执行当次动作。主动切换通用与系统中的关闭到托盘开关也记住选择。最小化到托盘保留悬浮窗和数据源，退出软件与托盘「退出程序」共用同一清理流程。只执行一次清理，先释放热键，再向 `main` 发送 `system://prepare-exit`，最多等待 1.2 秒接收 `submit_exit_config({ patch })` 交接的未发防抖补丁。主窗口先排空已提交的补丁队列。随后停止 TS3 Bridge 监听、仲裁到期计时器、TS6 与 Mock，冲刷待保存拖拽坐标，将交接的配置补丁原子写盘后退出进程。
- **M2-T4 设置页接线**：「连接与数据源」页实时展示当前活动数据源、TS6 九态认证徽章、在服/同步就绪状态、脱敏 `lastError`（如有）与逐态中文引导。授权拒绝和协议不兼容以模态框提示。例行重连的脱敏原因通过「查看连接诊断」打开同样的模态框：未连接/连接中提示在 TS6 `Settings → Remote Apps` 启用本地连接；`AwaitingApproval` 提示前往 TS6 客户端弹窗点击允许并禁用「重新配对」按钮（附等待授权确认提示，防止重复弹窗）；`Rejected` 醒目提示授权被拒绝或密钥已撤销且已停止自动重试，提供「重新配对」按钮并附 TS6 端 `Settings → Remote Apps` 撤销旧授权指引；`Incompatible` 展示协议不兼容与脱敏诊断信息；`Ready` 且 `ts6.ready === true` 时结合 `activeSource` 区分文案（`ts6` 提示已实时驱动语音悬浮窗、`mock` 提示已就绪当前由 Mock 模拟预览接管、其余提示后台已就绪当前未作为活动数据源）；重新配对成功提示“已清除本地密钥并重新发起连接，请在 TS6 客户端确认授权”，失败展示后端真实中文错误。
- **M3-T7 设置页接线**：TS3 状态卡区分监听等待、已连接鉴权中、已认证等待入服、频道同步中、就绪和监听异常，显示当前监听端口、鉴权成功的插件版本及中文提示。TS6 与 TS3 分别保存端口。TS3 保存失败后恢复当前端口，并展示后端中文错误。「打开插件目录」调用仅限 `main` 的 `open_ts3_plugin_directory`，命令仅打开包含安装包的固定资源或开发目录，设置卡提供 `package_inst.exe` 手动安装指引。
- **M4-T2 设置页接线**：「通用与系统」页新增诊断日志卡片，展示实际日志目录、当前日志级别、单文件 `5 MB` 最多保留 `5` 个文件的轮转策略与全级别自动脱敏说明，并说明默认 `INFO` 仅记录昵称、服务器地址与 UID 的长度摘要。「打开日志目录」按钮调用仅限 `main` 的 `open_logs_directory`（目录不存在时自动创建），失败时弹窗展示后端真实中文错误；诊断信息通过仅限 `main` 的 `get_diagnostics_info` 读取，不可用时回退展示默认规范值。

---

## 7. Monorepo 目录结构与固定工具链

- **前端包管理器**：固定 **`pnpm`**（统一 `pnpm-lock.yaml` 与构建脚本）。
- **安装包格式**：Tauri v2 生成适用于 Windows 10/11 x64 的简体中文 NSIS 安装程序，默认仅为当前用户安装。安装器检测 WebView2 Runtime，缺失时联网下载微软引导程序并显示安装界面（`downloadBootstrapper`，`silent: false`）。主程序与 NSIS 的安装、卸载图标使用同一个应用 ICO。托盘沿用专用图标及其连接、编辑状态变体。普通卸载仅清理指向当前安装实例的自启项，并在明确选择删除应用数据后移除 `%APPDATA%\TeamSpeakOverlay`。覆盖升级保留自启项和用户数据。
- **发布构建**：在根目录运行 `.\scripts\release\build-release.ps1`。脚本查找 Visual Studio 2022 或 2026 x64 工具和适配的 CMake/CTest，构建并测试插件，在构建桌面端前打包和同步插件资源。完成 NSIS 打包后用 7-Zip 解包，核对独立包、Tauri 暂存包、Release 资源副本和内置插件包的 SHA-256，再生成并回读校验 `SHA256SUMS.txt`。也可在生成独立插件包后直接运行 `pnpm exec tauri build --bundles nsis`，打包前自动同步插件资源。桌面程序、安装程序与插件的发布版本统一为 `1.0.0`，作者和发布者均为 `yhxglsa2016`。
- **目录结构**：保持 `src/`（React 19 + TS + Tailwind v4 + Vitest）、`src-tauri/`（Tauri v2 Rust 后端）、`ts3-plugin/`（CMake + C++17 + `scripts/pack-plugin.ps1`）、`docs/PRD.md`。

---

## 8. 性能与质量验收口径

| 指标 | 可复现验收口径 |
| :--- | :--- |
| **空闲 CPU** | Release 构建，稳定运行 5 分钟，平均 `< 1%` |
| **活跃 CPU** | 20 人频道持续交替发言，平均 `< 2%` |
| **内存占用** | 主进程与关联 WebView2 进程分别记录，总计 `150 MB` 为优化目标，M4 实测确定硬上限 |
| **发言延迟** | 从后端收到协议事件至悬浮窗**首次视觉变化**，P95 `< 50 ms`（不以 120~180ms 动画结束计） |
| **稳定性** | 连续运行 8 小时无持续内存/句柄泄漏；100+ 人大频道快照不崩溃 |

Release 验收通过 `scripts/perf/measure-release.ps1` 采样。CPU 以各进程累计 CPU 时间增量除以有效墙钟采样时长和逻辑处理器数，空闲与 20 人交替场景使用主进程及其关联 WebView2 树合计值。内存分别记录工作集和私有字节，句柄按进程组合计。进程更替或读取缺口须带入结论；汇总按计划采样间隔检查覆盖率与最大相邻时间戳缺口，缺口超限、覆盖不足或 WebView2 缺失时明确标记 `incomplete`，WebView2 缺失时其工作集、私有字节和句柄趋势也标记 `incomplete`。合成压测在 `ts3_bridge.ini` 出现后于有界 `5` 秒内轮询确认目标 `PID` 真正持有 Bridge 监听端口后再启动负载。长稳报告提供每小时斜率与各时段中位数，验收时结合全程原始序列复核。运行方式及实测记录见 [M4 性能验收](verification/M4-performance.md)。

显式设置 `TS_OVERLAY_PERF_FILE` 为尚不存在的绝对路径时，TS3 才记录性能样本。计时从包含完整帧末尾的 TCP 读取开始，覆盖解码、增量更新、仲裁与 Store 发布。分片快照另以完整发送至 Bridge 心跳回包的往返测量覆盖所有分片。发言首帧仅采集由静音开始、进入可见席位并完成 React 提交的事件，于首次 `requestAnimationFrame` 后的任务回报。突发中合并、未提交或不可见事件单独计数。P50、P95、P99 使用最近秩，自动结果仍需用实机画面复核。CSV 仅包含时间、当前测试连接的帧序号、固定事件类别和成员计数。采样回报命令仅授予 `overlay-voice`，禁止写入凭据与成员标识。默认运行时不创建采样文件、采样数据或帧回调。120 人合成压测保留正式统计窗口内全部突发轮次（不再截断前 `1,000` 轮），汇总输出标注总轮次、预热轮次、正式轮次与是否截断。旧报告可用声明的轮次或初版 Large120 报告每轮 64 条增量推算总轮次。已记录或保留的轮次低于总数时，标记统计已截断且不完整。

---

## 9. 分阶段实施里程碑（M0 ~ M4）与关键验收用例

### 里程碑规划

| 阶段 | 核心交付与验证目标 |
| :--- | :--- |
| **M0 技术验证（防返工前置）** | ① 验证 Tauri v2 在 Windows 无边框游戏下透明/无白闪/穿透/不抢焦点/置顶恢复；② 采集目标 TS6 客户端脱敏 Remote Apps 真实报文样本；③ 编译最小 TS3 API 26 插件并验证 `.ts3_plugin` 在 TS3 3.6.x 中加载与卸载无崩溃。 |
| **M1 工程骨架 + 语音悬浮窗 + Mock** | 单实例锁、配置与 `schemaVersion`、多窗口管理器、多屏 DPI 防越界、托盘、语音悬浮窗 UI、席位与行位分离算法（含 `vitest` 单测）、固定剧本 Mock 引擎。 |
| **M2 TS6 适配器 + Source Arbiter** | 9 态认证状态机、DPAPI 存储 `apiKey`、双路径初始化、增量解析、会话隔离与自动/手动仲裁。 |
| **M3 TS3 插件 + 可信 TCP Bridge** | 完整 C++17 插件（15 回调 + 安全卸载 + 合并/重同步队列）、Rust 双向鉴权 Bridge Server + 单测、CMake + `pack-plugin.ps1` 一键打包。 |
| **M4 系统集成与发布验收** | 开机自启、可选全局快捷键、结构化轮转脱敏日志、NSIS 打包、干净 Windows 无 VS 环境插件加载与全量异常用例回归。 |

### 关键异常与边界验收用例矩阵

| 编号 | 测试场景 | 预期结果 |
| :--- | :--- | :--- |
| **W01** | 游戏与桌面连续 Alt+Tab 50 次 | 悬浮窗不抢焦点，切回游戏后置顶可恢复 |
| **W02** | 连续锁定/解锁切换 100 次 | 无黑框/白闪，无残留鼠标拦截 |
| **W03** | 双屏混合 DPI（如 100% + 150%），拔掉副屏 | 完整矩形校验触发，自动回到主屏可见区 |
| **W04** | 编辑模式下强杀进程并重启 | 重启后默认强制恢复锁定穿透，不拦鼠标 |
| **T601** | Overlay 先启动，TS6 后加入服务器 | 经分阶段事件完成同步并正确显示成员 |
| **T602** | TS6 已在服务器内，后启动 Overlay | 正确解析 `auth` 初始快照 |
| **T603** | TS6 拒绝授权或撤销密钥 | 进入 `Rejected`，不反复弹窗骚扰 |
| **T604** | TS6 双服务器切换及 Client ID 复用 | `sessionId` 隔离，无跨服成员污染 |
| **T301** | TS3 已在频道内时启用插件 | 主动查询当前 Handler 并推送完整快照 |
| **T302** | TS3 正在网络发送时禁用/卸载插件 | 优雅停止线程与 Socket，无卡死、无宿主崩溃 |
| **T303** | TS3 事件队列突发溢出 | 触发 `needs_resync` 重发快照，无永久亮灯 |
| **B01** | TCP 拆包、粘包、超长帧、非法 JSON | 正确重组或安全断开，服务端不崩溃 |
| **B02** | 非授权本地进程连接 Bridge 端口 | 握手认证失败立即断开，拒绝接收任何数据 |
| **C01** | 重复启动桌面客户端 | 单实例锁生效，仅唤起已有设置窗口 |
| **C02** | 运行中修改 Bridge 端口 | 先验证绑定再原子写配置，插件自动重连无需重启 TS3 |
| **S01** | 12 人频道快速轮流插话 | 已可见成员行位稳定不乱跳，仅替换最低优先级沉默行 |
| **S02** | 12 人频道中 10 人同时说话，最大席位 `N = 8`（含 `prioritySpeaker` 插话） | 严格限制 8 行，`prioritySpeaker` 优先可见，底部显示 `+4 人 · 2 说话中` |
| **S03** | 人数在 `N` 与 `N+1` 间反复进出 | 过渡平稳，无列表整体剧烈跳动 |
| **A01** | Mock 与真实语音源反复切换 | 清空旧会话与动态条，无残留与虚假进出提示 |

### 后续演进计划（v1.1+ / v2.0，不阻塞 v1.0 M0~M4 交付）

以下能力在 v1.0 稳定交付后分阶段迭代，详细规划、4 项 P0 冻结门禁与 18 项任务拆分见 [ROADMAP_V1.1_V1.2.md](./ROADMAP_V1.1_V1.2.md)：

1. **多服务器同屏上下展示悬浮窗（TS6 & TS3，规划版本：v1.1，独立任务链 `MS-T01～T18`）**
   - **产品目标**：当用户在 TS6 或 TS3 客户端同时连接多个服务器（或 TS6 与 TS3 同时在线）时，无需依赖客户端 Tab 切换，在单一 `overlay-voice` HWND 内**上下纵向同时展示**各服务器的当前频道成员列表与发言状态（尤其解决 TS6 6.0.0 点击左侧服务器 Tab 不推送切换事件的体验痛点）。
   - **展示、预算与零抖动约束**：
     - 设置页「语音悬浮窗」新增「多服务器同屏展示」开关（默认关闭；配置升级至 `schemaVersion: 2` 并提供显式 `v1 → v2` 迁移）。开启后采用**双重人数预算**（默认最多 3 组、每组 5 人、**全局默认 12 人**，与 `900px` 窗口上限协同执行渲染前两层高度预算与确定性降级）。
     - 每组顶部提供极简单行服务器标头（来源标识 `TS6`/`TS3` + 服务器名 + 证据分级麦克风活跃标记，标头计入内容高度、**严禁加入 `topOffsetLogical`**），组内复用既有 `26px` 胶囊、状态图标与稳定配额席位算法。
     - 共用顶部固定透明动态条槽位（全局单队列最多 3 条含退场，带来源前缀与 `500ms` 聚合）；区分「严格零位移」与「结构性一次性重排」，断线分组保留约 2 秒宽限期。
   - **数据源、协议与状态架构扩展**：
     - **TS6 侧**：复用 `Ts6Session.connections` 多连接缓存，全部 `Ready` 连接独立输出连接级事件；麦克风标记按可靠证据分级（未知不亮标，TS6/TS3 同时发言允许双亮）。
     - **TS3 侧**：插件枚举全部 `STATUS_CONNECTION_ESTABLISHED` Handler 并使用单一受控网络线程与公平有界队列采集；本地 TCP Bridge 升级至 **Bridge v2**（全帧头 `connectionId`、完整连接清单、单连接/全连接 `resync_req`），同时兼容 v1.0 旧插件做单服降级。
     - **状态机与版本隔离**：`VoiceStateStore` 升级为连接级权威存储，`SourceArbiter` 提供单服/多服统一展示投影（Mock 预览保持最高优先级接管，关闭后静默恢复）；冻结五层版本作用域（`viewEpoch` / `collectionRevision` / `sessionId` / `revision` / `sequence`）与前端局部断序恢复。
2. **其他 v1.1+ / v2.0 规划项**（与模块 A 保持独立任务链与门禁，互不阻塞）
   - 真实 TeamSpeak 用户头像本地缓存（零外网请求、2 MiB/魔数校验、GIF 静态首帧、复用 `ChannelMember.avatarHash` / `avatarUrl` 预留字段，18px 零抖动替换首字母头像）。
   - 悬浮窗 2：独立歌词悬浮窗 `overlay-lyrics`（基于 §4.3 预留的 `OverlayRegistry` 与 `overlays.lyrics` 节点对接 `ZHANGTIANYAO1/teamspeak-music-bot`）。
   - v1.2：GitHub Releases 更新检查、纯 JSON 主题预设导入/导出、简中/英双语 i18n 与跨平台评估。

---

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | M0 实机验收同步：修订 §3.3（TS6 6.0.0 `identifier` 纯字母与点约束、拒绝授权 `close(1006)` 行为、`currentConnectionId === 0` 回退规则及实测事件字段映射）与 §3.4.4（`package.ini` 统一作者 `yhxglsa2016` 与中文描述）。 |
| 2026-12-18 | G0 终审修正：更正 §3.3 路径 B 实测事件顺序为 `channels → clientMoved → channelsSubscribed`，明确成员事件早于订阅完成且不可丢弃。 |
| 2026-12-18 | G0 补采同步：补充 §3.3 `connectStatusChanged` 完整状态枚举（`0/1/2/3/4`）与 `info.clientId` 自身 ID 来源、`connections[].status === 4` 及双服务器并发 `connectionId` 隔离规则。 |
| 2026-12-18 | §6.1 记录 M1-T1 的初始窗口、透明握手与最小工程概览。 |
| 2026-12-18 | §4.3 与 §6.1 同步 M1-T2 的歌词预留默认值、配置版本迁移与恢复、Windows 原子写入及配置命令权限。 |
| 2026-12-18 | §3.1、§3.2 记录 M1-T3 的增量三态、定向事件、只读查询及断序恢复。 |
| 2026-12-18 | §4.2、§6.1 同步 M1-T4 的 `OverlayManager`/`OverlayRegistry`、`overlay://state` 事件、多屏混合 DPI 逻辑坐标规则与窗口命令权限边界。 |
| 2026-12-18 | §6.2 同步 M1-T7 Mock 数据源的固定剧本、随机模拟、手动控制动作、会话隔离与仅限 `main` 窗口的命令权限边界。 |
| 2026-12-18 | §6.2 补充 M1-T9 的 Fluent Dark 四页设置界面、唯一系统托盘状态同步、托盘退出前清理 Mock 及 TS6/TS3/M4 功能接入位说明。 |
| 2026-12-18 | G1 批次 2 同步：§4.2 补充 `VoiceOverlayRuntimeState.workAreaLogicalHeight`、编辑态快捷锁定确定性逻辑矩形与半开命中约定、动态尺寸/拖拽优先当前屏钳位保护、串行就绪握手退避重试、锁定失败保护性隐藏及退出冲刷待保存拖拽坐标。 |
| 2026-12-18 | G1 批次 3 同步：§4.2 补充 `set_voice_overlay_content_size` 可选 `topOffsetLogical` 临时锚点偏移（不持久化）语义；§5.3 补充缩放后上下空间方向判定、动态条严格 `<= 3` 渲染与退场规则及关闭期间消费事件防历史重播；§5.2 第 6 级沉默补位严格按 `nickname asc, id asc` 与连续状态到期重算一致。 |
| 2026-12-18 | G1 批次 4 同步：§6.1 补充 `AppConfigPatch` / `ConfigStore::apply_patch` / `patch_config` 字段级原子合并、严格字段白名单与显式错误回传；§6.2 补充 `S03` 按当前 `N`（3..=20）动态跨阈值与 22 人命名池、固定 12 人动作校验完整标准成员集并原子复位、53 位安全随机种子、`mock://state` 自然结束通知及设置页补丁防抖合并。 |
| 2026-12-18 | G1 实机 UI 修复同步：§4.2 与 §5.3 统一编辑态顶部拖拽条（`30px`）与向上展开动态条的运行态 `topOffsetLogical` 锚点偏移语义，消除锁/解锁跳变与拖拽底边误钳位，并支持未锁定编辑态实时渲染动态条；修正 §6.1 笔误（“最新媒体/显隐状态”→“最新位置/显隐状态”）。 |
| 2026-12-18 | G1 实机零跳动升级：§4.2 与 §5.3 将向上展开动态条升级为固定 `76px` 透明槽位（底对齐堆叠、按最大 3 条高度稳定判向、编辑态位于虚线框外且 Win32 命中区同步偏移），增减成员与动态条进出时 HWND 顶部坐标零变化，彻底消除跨进程异步重绘导致的成员列表上下抖动。 |
| 2026-12-18 | M2-T1 同步：§3.3 补充 TS6 DPAPI 密钥文件路径与原子替换、认证响应 `apiKey` 转发前移除、`Authenticated` 与 `Synchronizing → Ready` 分离、`Repair` 清钥重新配对、异常断连/超时进入 `Rejected`、连接/认证超时默认值及可注入抖动约定。 |
| 2026-12-18 | M2-T2 同步：§3.3 补充归档脱敏样本 `connections[].status` 被遮蔽时的活跃快照回退容错、未知/遮蔽事件忽略规则，以及多连接并发当前连接跟踪、就绪切换、断线回退与静默重置/仅 Ready 生成进出动态的会话状态机约定。 |
| 2026-12-18 | §3.2 补充 M2-T3 数据源输入模型（`sources::status`）、`SourceArbiter` 会话隔离与重同步请求、`30_000ms`/`10_000ms` 时间边界及 `report_self_talk` 抢占语义。 |
| 2026-12-18 | M2-T4 同步：§3.2 补充 `SourceCoordinator` 统一协调、Mock 经仲裁器接管与关闭静默重同步、配置模式/端口动态生效；§3.3 补充 `Ts6Runtime` 自动启动、认证帧送会话解析与 `Synchronizing → Ready` 推进、断连重置、重新配对与优雅停止约定；§6.1 补充 `repair_ts6_pairing` 仅主窗口权限及退出清理；§6.2 补充连接与数据源页九态徽章/引导/重新配对/活动源展示与 TS3 占位说明。 |
| 2026-12-18 | G2 批次 1 同步：§3.3 补充传输层可取消发送/有界关闭超时/4 MiB `WebSocketConfig` 上限、有界 256 事件通道背压重同步、单调递增 `connection_gen` 统一事件流与 `ready` 双条件不变量、本地固定安全 `last_error` 与全量下游敏感键剔除、自定义脱敏 `Debug`、`tungstenite`/`tokio_tungstenite` 日志目标锁定 `WARN` 及 DPAPI RAII `write_volatile` 清零约定。 |
| 2026-12-18 | G2 修复批次 2 同步：修订 §3.3 路径 A 状态容错范围为显式区分 `Known/Redacted/Missing/Unknown`（真实运行态仅 `Known(Ready)` 活跃，离线回放仅 `Redacted` 回退且拒绝 `Missing/Unknown`）、保持 `connections[]` 原始顺序选择首个活跃连接、`status.code === 0` 且 `connections` 结构非法时产出 `IncompatiblePayload` 标记，并补充自身切频道清理全连接过期发言状态且不伪造 `last_talk_ended_at_ms`、他人 `newChannelId === 0` 离服彻底移除客户端缓存约定。 |
| 2026-12-18 | G2 修复批次 3 同步：§3.2 补充 `ready=false` 清除 `last_self_talk_ms`、`next_recompute_deadline_ms`、原子 `apply_data_source_config` 与零轮询 `ArbiterDeadlineTimer` 到期重算约定；§3.3 补充 `repair` 单飞防重/`AwaitingApproval` 拒重/真实清钥 `oneshot` 回执、`Rejected` 切端口状态保持、`Incompatible` 运行时推进与非活动源自身发言抢占上报；§6.1 补充 `ConfigStore` 单调 `revision` 与 `ConfigSyncCoordinator` 乱序防护及全子系统聚合同步；§6.2 补充 `AwaitingApproval` 禁重、`ts6.ready` 按 `activeSource` 区分文案与 Mock `task_generation` 过期回调防护。 |
| 2026-12-18 | G2 实机双服修复同步：§3.3 补充双服务器并发在线时，自身在非当前已就绪连接上切换频道、激活麦克风或开口发言即自动切回该连接并静默重置快照，同时保持其他成员后台事件不抢占当前服务器。 |
| 2026-12-18 | 后续演进规划同步：在 §1.3 与 §9 末尾新增 v1.1「多服务器同屏上下展示悬浮窗（TS6 & TS3）」规划，明确上下分组堆叠形态、TS6 多 `connectionId` 与 TS3 多 Handler 并发采集、多源聚合与 Mock 接管边界。 |
| 2026-12-18 | M3-T1 同步：§3.4.3 冻结 v1 Bridge 线协议——补齐 `auth_err`、`ping`/`pong`、`resync_req` 完整结构，明确 `snapshot`/`snapshot_chunk`/`delta` 数据帧字段顺序、`bridgeSessionId`/`voiceSessionId`/`seq` 职责边界、64 KiB/512 KiB 与分片顺序校验规则，以及 `docs/fixtures/bridge/` 跨语言合成夹具清单。 |
| 2026-12-18 | M3-T2 同步：§3.4.3 补充 Rust Bridge Server 监听安全、默认/可注入超时、双向鉴权与单会话 busy 互斥、未认证拦截、`seq` 断层与分片异常重同步、旧语音会话隔离、`BridgeEvent` 输出及有界停机释放端口约定。 |
| 2026-12-18 | M3-T3 同步：§3.4.3 冻结 `ts3_bridge.ini` 派生格式（UTF-8 无 BOM、CRLF、`[bridge]` 节仅含 `port` 与 `tokenDpapi`、受限 DACL）及启动自愈规则；§6.1 补充主窗口命令 `set_ts3_bridge_port` 的原子切换、密钥轮换与失败回滚语义。 |
| 2026-12-18 | M3-T4 同步：§3.4.2 补充 SDK 与 M3-T4 实现约定（SDK RAII `freeMemory`、当前 Handler 主动采集与 T301 快照、`voiceSessionId`/`revision` 递增规则、订阅/频道更新静默重建、额外订阅回调、增量补丁与 `reason` 取值、C ABI 异常保护）。 |
| 2026-12-18 | M3-T5 同步：§3.4.2～§3.4.3 补充队列容量、字段合并、频道缓存重同步、快照优先出队及停止与重置唤醒。 |
| 2026-12-18 | M3-T6 同步：§3.4.2～§3.4.3 记录插件可取消的网络线程与卸载顺序，以及 INI 重读、双向鉴权、心跳、分片和重同步行为。 |
| 2026-12-18 | M3-T7 同步：§3.1～§3.2、§3.4.3～§3.4.4、§6.1～§6.2 记录 TS3 状态与语音接入、双源仲裁、端口事务、设置卡及正式插件资源与打包校验。 |
| 2026-12-19 | G3 一轮终审同步。§3.2 记录同会话发言恢复与 TS3 换频道、Tab 时的仲裁顺序。§3.4.2～§3.4.3 记录 SDK 自愈、耳语映射、分片独立期限、重复键拒绝、规范 Base64 和密钥及认证证明保护。§6.1 明确端口的专用写入入口。 |
| 2026-12-19 | G3 二轮复审同步。§3.4.2 补充本人耳语在普通发言回调与同频道重拍中的保留条件。§3.4.3 明确旁路握手隔离、分片重试的独立期限及旧语音会话帧的忽略顺序。 |
| 2026-12-19 | M4-T1 同步。§4.2、§6.1～§6.2 补充当前用户自启、关闭到托盘、热键录制与失败回滚、兼容配置及有序退出。 |
| 2026-12-19 | M4-T2 同步。§6.1～§6.2 补充结构化分级轮转日志（5 MiB×5）、全级别写入前脱敏、退出冲刷、公共错误中文转换及仅 `main` 可用的 `open_logs_directory` / `get_diagnostics_info` 与设置页诊断卡片。 |
| 2026-12-19 | M4-T3 同步。§3.4.4 与 §7 明确正式插件的 NSIS 资源位置、简体中文当前用户安装、WebView2 联网引导、版本及自动化发布流程。 |
| 2026-12-19 | M4-T4 同步。§8 补充 Release 资源采样口径、TS3 可选首帧测量契约与数据边界。 |
| 2026-12-19 | G4 批次 2 同步。§4.2、§6.1 和 §7 补充录制取消、小键盘限制、回滚异常、卸载范围与发布产物核验。 |
| 2026-12-19 | G4 终审修复批次 1 同步。§6.1 补充字段级日志脱敏与文本二道防线、UTF-8 整行轮转与失败退避恢复、有损队列丢弃计数、退出调度失败兜底及目录打开精确错误文案；§8 补充采样覆盖率/最大缺口 `incomplete` 判定、`ts3_bridge.ini` 监听就绪有界等待与 120 人突发全量轮次/预热/截断统计口径。 |
| 2026-12-19 | G4 二轮复审尾项同步。§4.2、§6.1 明确录制会话同步、轮转恢复硬上限、错误计数和文本脱敏。§8 明确 WebView2 缺样与旧版突发记录截断判定。 |
| 2026-12-19 | 同步 T05 实机反馈。更新关闭习惯与模态反馈、物理键位录制、日志级别与回环监听、固定悬浮窗几何及动态条间距，并记录 TS3 初始快照发言标志采集。 |
| 2026-12-19 | §4.2 与 §5.3 规定两态共用 76px 顶部槽位，向上动态条仅锁定态显示，Win32 命中矩形随编辑框偏移。 |
| 2026-12-19 | 同步 `codex/gpt-6.3-astra` 对 v1.1 的架构终审意见：修订 §9 后续演进计划，引入 [ROADMAP_V1.1_V1.2.md](./ROADMAP_V1.1_V1.2.md) 路由，明确 Bridge v2 + v1 兼容、连接级 Store + 展示投影、双重人数预算（全局默认 12 人）与两层高度降级、五层版本作用域、麦克风证据分级及 Schema v2 迁移约束。 |
