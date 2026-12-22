# TeamSpeak Overlay — 产品需求与技术设计书（PRD & Technical Spec）

> **适用范围**：v1.0.0 现网基线与 v1.1 模块 A 目标契约（MS-T03，GA 一轮修订完成后待二轮只读复审）。原文版本号是 PRD 修订号。显式标出的 v1.1 条款在后续阶段实施。

> **基线修订**：原 PRD v1.2 Final 对应 v1.0 产品实施基线。
> **UI 规范与原型**：[UI_SPEC.md](./UI_SPEC.md) · [prototype.html](./prototype.html)（注：原型仅作视觉参考，业务逻辑以本文档为准）
> **目标平台**：Windows 10 / 11 (x64)
> **技术栈**：Tauri v2（Rust + React 19 + TypeScript，`pnpm`，`NSIS` 安装包）+ TS3 C++17 Native Plugin（CMake / MSVC x64 `/MT` / Winsock2）
> **核心原则**：不注入游戏进程、不读取游戏内存、不使用游戏 Hook，仅通过标准 Windows 桌面窗口及 TeamSpeak 客户端提供的数据接口工作；极低后台占用；多悬浮窗实例与状态彻底解耦。

---

## 1. 项目概览与范围边界

### 1.1 项目背景与目标
构建一款面向 Windows 游戏玩家的轻量化 TeamSpeak 桌面悬浮窗客户端（Overlay），解决在窗口化 / 无边框全屏游戏过程中无法直观看到“谁在说话”与“谁进出频道”的痛点，并通过解耦的多悬浮窗架构独立显示语音机器人歌词。

### 1.2 核心架构组成
1. **桌面客户端（Tauri v2）**：
   - 单实例常驻系统托盘，负责渲染独立悬浮窗与主设置界面。
   - 负责多源语音数据汇聚、会话隔离与仲裁、状态分发、安全配置持久化、多屏 DPI 坐标管理与模拟预览。
2. **双数据源接入**：
   - **TS6（含 TS5）**：通过 TeamSpeak 官方 **Remote Apps WebSocket API**（默认 `ws://127.0.0.1:5899`）接入。
   - **TS3（3.6.x Windows x64, API 26）**：通过本仓库统一开发的 **自制 C++17 插件（`.ts3_plugin`）** 实时采集事件，经本地 `127.0.0.1` 可信 TCP + NDJSON 主动推送给桌面客户端。
3. **多悬浮窗体系（独立窗口实例与状态隔离，互不干扰）**：
   - **悬浮窗 1（v1.0 核心交付）**：**语音悬浮窗**（当前频道成员常驻、说话高亮/沉默暗淡、超过 `N` 人动态席位折叠、闭麦/闭耳状态图标、进出频道临时动态条）。
   - **悬浮窗 2（v1.1 模块 B，v1.0 预留框架与配置节点）**：**语音机器人歌词悬浮窗**，与语音悬浮窗在窗口实例、坐标、样式、显隐开关与数据通道上完全独立。

### 1.3 版本范围边界（In Scope vs. Out of Scope）

| 维度 | v1.0（历史基线） | v1.1 交付及后续规划 |
| :--- | :--- | :--- |
| **系统平台** | Windows 10/11 x64（`NSIS` 安装包 + WebView2 Runtime 引导检查） | macOS / Linux |
| **游戏兼容范围** | 窗口化（正式支持）、无边框全屏（正式支持 + 事件驱动置顶恢复） | 独占全屏不保证可见；安全桌面/UAC 不支持；永不做进程注入或图形 Hook |
| **TS6 接入** | 官方 Remote Apps WebSocket API（9 态认证状态机、DPAPI 密钥保护、双初始化路径） | 多服务器同屏上下展示（复用多 `connectionId` 并发缓存，见 §9 后续演进计划） |
| **TS3 接入** | 自制 C++17 插件（SDK API 26, MSVC x64 `/MT`）+ 可信 TCP Bridge + `.ts3_plugin` 打包 | 多服务器 Handler 并发采集与同屏上下展示（见 §9 后续演进计划）；自动更新检查 |
| **悬浮窗 1（语音）** | 频道全员常驻、说话高亮/沉默暗淡、>N 人席位选择与行位分离折叠、进出动态条 | 拉取/缓存 TS 用户真实头像（v1.0 数据模型预留字段）；多服务器同屏上下分组展示模式 |
| **悬浮窗 2（歌词）** | 多悬浮窗管理框架、配置 Schema 预留（v1.0 不创建窗口、不监听端口） | v1.1 实现独立歌词窗口、机器人接入、DPAPI 凭据与设置页 |
| **设置与调试** | 连接管理、样式与行为配置、单实例锁、托盘控制、开机自启、**内置 Mock（含固定剧本）** | 主题预设导入导出、多语言 i18n |

---

## 2. 总体系统架构

> 下图记录 v1.0 单活跃源流向。v1.1 由 `SourceCoordinator` 将 TS6、TS3 和 Mock 的连接级输出先写入 `VoiceStateStore`，再由 `SourceArbiter` 原子生成展示投影。`overlay-voice` 只读展示投影，`main` 读取来源状态与连接管理投影，托盘读取同一次提交的来源状态；两者均以 `activeSources` 表达混合来源（§3.1、§6.2）。隐藏、未入选和 Mock 接管期间继续维护真实连接。

```mermaid
flowchart LR
    subgraph External["外部数据源"]
        TS6["TS6 / TS5 Client<br/>Remote Apps WS (:5899)"]
        TS3["TS3 Client + 自制插件<br/>(ts_overlay_bridge_win64.dll)"]
        BOT["[v1.1 模块 B] 语音机器人"]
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
        LYR["Lyrics Runtime<br/>机器人连接、播放时钟、歌词投影"]
    end

    subgraph UI["React 19 + TypeScript 多窗口前端"]
        MAIN["主设置窗口<br/>(window: main)"]
        OV1["悬浮窗 1: 语音状态<br/>(window: overlay-voice)"]
        OV2["[v1.1 模块 B] 悬浮窗 2: 歌词<br/>(window: overlay-lyrics)"]
    end

    TS6 <-->|WebSocket| TS6A
    TS3 <-->|Trusted TCP NDJSON| TS3S
    LYR <-->|HTTP REST / WebSocket| BOT
    CFG -->|DPAPI 凭据| LYR
    LYR -->|定向歌词投影| OV2
    MAIN <-->|歌词设置与脱敏状态| LYR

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

> 以下 TypeScript 接口与 IPC 记录 v1.0 单快照基线。v1.1 沿用成员、补丁和值域，集合契约见本节末尾与 §3.2。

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

#### v1.1 连接级领域与 IPC

- 连接键 `ConnectionKey = { source: "ts6" | "ts3" | "mock", connectionId: string }`。Rust 为每个连接生命周期在进程内从 1 单调分配十进制 ID。适配器按 TS6 认证世代或 TS3 `bridgeSessionId` 隔离上游 ID，原始 ID 复用时建立新键。Bridge v1 只映射当前 Handler。成员键由来源、领域连接 ID、客户端 ID 组成。宽限期内仅在满足 §3.2 和 §5.2 的同源身份条件时才可用新键原子替换原显示槽位，成员、版本与动态从新连接重建。
- `VoiceStateStore` 按键独立维护频道、成员、同步状态、会话、发言时间及麦克风证据。适配器报告建立、更新、同步、失效、移除及当前连接提示。切频道、单连接断线或局部恢复只提交目标键。传输断开只失效所属传输的连接。换来源、Tab、隐藏和 Mock 接管只改变投影。
- 集合快照 `{ viewEpoch, collectionRevision, groups, layout }` 在同一提交点读取。组结构 `{ key, snapshot, sequence, micEvidence, reconnecting }`，`snapshot` 沿用 `VoiceSnapshot` （其中 `revision` 按 §3.2 用字符串）且 `source`/非空 `connectionId` 与键匹配，`sequence` 为已纳入快照的序号，`micEvidence` 为 `high|medium|none`，`reconnecting` 为布尔。空视图为 `groups: []`。`layout` 包含 §6.1 中 `multiServer` 的四项配置、现有 `maxVisibleUsers`、`scale` 与 `activityFeedEnabled`，另有多服专用 `overflowServerCount: number`（通过来源与隐藏过滤、因组数上限未入选的合格连接数）和 `heightPriorityKeys: ConnectionKey[]`（高至低排列，与展示顺序分离）。单服前者为 0、后者为空。均与集合版本同时生效。组进入断线占位时按新会话的 `invalidated` 快照发布，`members: []`、`micEvidence: "none"`、`reconnecting: true`，并在同一次集合提交中更新 `heightPriorityKeys`，将占位键置于存活键之后（§5.2）。
- `get_voice_collection()` 读取全集，`get_voice_group({ key })` 原子返回 `{ viewEpoch, collectionRevision, group }`，键未入选返回 `group: null`。两命令只允许 `main` 和 `overlay-voice`。按提交顺序仅向后者推送 `voice://collection`（新集合版本、有序 `keys`、新增组基线 `addedGroups`、本次转为占位的既有组基线 `updatedGroups` 与 `layout`（两个基线数组无对应项时为空））、`voice://snapshot`（集合版本及完整组，`sequence = 0`）、`voice://delta`（集合版本、`key` 和成员增量，沿用成员增量结构但 `revision` / `sequence` 为字符串。另允许组级增量 `{ sessionId, revision, sequence, kind: "group_updated", micEvidence, timestampMs }`，无成员字段）、`voice://activity`（集合版本、`key`、`sessionId`、`revision`、产生该动态的 `sequence` 与唯一 `eventId`）。此处集合版本包含 `viewEpoch` 和 `collectionRevision`。来源状态继续定向发给 `main`。

**v1.1 来源状态（`SourceStatus`）**。沿用 §3.1 的 `source://status` 与 `get_source_status` 权限。来源状态、展示集合和连接管理投影由同一次后端状态提交派生。

- 顶层沿用 `mode: "auto" | "ts6" | "ts3"`、`mockEnabled: boolean`、`ts6`、`ts3`。新增 `activeSources: ("ts6" | "ts3" | "mock")[]`，从本次 Arbiter 展示集合的有效 Ready 组取来源并去重，固定顺序为 TS6、TS3、Mock。断线占位、后台 Ready 和未入选连接均不贡献来源。窗口显隐及前端本地高度裁减不改变该投影。旧 `activeSource: "ts6" | "ts3" | "mock" | "none"` 取数组首项，空数组取 `"none"`。设置页和托盘以整组数组决定活动摘要与各源是否正在展示。
- `ts6`、`ts3` 各自从该源的当前在线连接全集聚合，包含后台、未入选与已隐藏连接，排除旧传输世代、已移除键和断线占位。两者均提供 `readyConnectionCount: number`（Ready 频道基线数量）、`ready: boolean`（该数量大于 0）、`inServer: boolean`（任一连接已入服）、`syncing: boolean`（任一连接正在同步频道基线，独立于 `ready`）。空集数量为 0，三项布尔为 false。一组 Ready 与另一组同步时两项同时为 true。握手或等待进入服务器本身不计入频道同步。
- `ts6` 继续提供 `authState`（§3.3）和脱敏 `lastError: string | null`。`ts3` 继续提供 `port: number | null`、`serverListening`、`pluginConnected`、`pluginAuthenticated`（均为布尔）、脱敏 `lastError: string | null` 及 `pluginVersion: string | null`（当前已认证插件报告的软件版本）。另提供 `bridgeProtocolVersion: 1 | 2 | null`（当前 TCP 鉴权成功后固定的实际线协议版本）。两项版本在无已认证插件时为 null，升级提示按协议版本判断。
- Mock 接管时，已有 Ready Mock 组则为 `["mock"]`，等待 Mock 就绪时为 `[]`，两种情况下 `mockEnabled` 均为 true，真实来源仍独立聚合。手动来源未就绪时为 `[]`，禁止回退；仅剩断线占位时同样为 `[]`，悬浮窗仍可按 §3.2 显示“重连中”。

**v1.1 连接管理 IPC**。仅 `main` 可调用只读 `get_voice_connections()`，返回 `{ connections: VoiceConnectionStatus[] }`。每项为 `{ key, serverName, inServer, syncState, selected, hidden, reconnecting }`。其中 `key` 采用本节的 `ConnectionKey`，`serverName: string | null`（无名称时返回 null，不以地址兜底），`syncState` 沿用领域枚举，其余为布尔。清单覆盖各适配器已知的所有在线连接（包括未入服、未入选、已隐藏及 Mock 接管期间的真实连接），并包含仍在宽限期的断线占位键。按连接 ID 的整数升序返回。`selected` 以 Arbiter 集合为准，`hidden` 是用户隐藏标记，两者与在线同步状态独立。仅向 `main` 发送 `source://connections-changed`（无数据负载）以触发刷新，主窗口先监听再读清单，通知与命令回执刷新按请求代次拒绝旧响应。

- 仅 `main` 可调用 `set_voice_connection_hidden({ key, hidden })`，显式设置隐藏或取消隐藏。同一状态重复设置为幂等成功。Rust 校验窗口、布尔值、来源枚举、规范正十进制 u64 连接 ID、来源与当前运行期键及其传输世代的匹配。仅允许操作当前在线键或仍有效的占位键。已移除、过期、来源错配的键返回错误且不修改其他键。隐藏立即按 §5.2 提交新投影；取消隐藏只恢复普通入选资格。
- 隐藏标记随当前键在内存中维护；仅在 §3.2 允许的运行内同服身份关联发生时可原子转移到新键。隐藏会立即撤去原占位，原占位键随即失效；若该键已断线则同时销毁归属于它的隐藏标记。连接移除、传输世代失效或应用退出时清除无有效归属的标记。两条 IPC 均禁止暴露原始 Server UID、地址或传输标识，隐藏不写持久化配置。

### 3.2 会话重置与多源仲裁策略（Source Arbiter）

启动和保存来源模式时统一控制连接。「自动」启用 TS6 Remote Apps 和 TS3 Bridge。「仅 TS3」停止 TS6 连接及自动重试。「仅 TS6」断开插件会话并释放 TS3 监听端口，已安装插件仍按原策略重试。暂停保留配对、端口及优先来源设置，恢复后使用原配置重新同步。若 TS3 端口被占用导致监听失败，在「自动」与「仅 TS3」之间切换时重试监听。来源模式不影响 TeamSpeak 客户端本身的入服状态。

> 下面的会话重置、仲裁优先级与运行时接线记录 v1.0。v1.1 使用本节末尾的连接会话与展示投影。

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

#### v1.1 展示投影与入选（P0-02）

| 模式 | 多服关闭（默认） | 多服开启 |
| :--- | :--- | :--- |
| 自动 | 沿用 v1.0 的 30s/10s 来源仲裁，取胜出来源的当前就绪连接 | TS6 与 TS3 的全部合格连接参与入选 |
| 仅 TS6 | TS6 当前就绪连接 | 全部合格 TS6 连接参与入选 |
| 仅 TS3 | TS3 当前就绪 Handler | 全部合格 TS3 Handler 参与入选（Bridge v1 最多一组） |
| Mock 预览 | Mock 单组接管 | Mock 多组接管，沿用人数与高度预算 |
| 手动指定来源未就绪 | 空视图 | 空视图 |

合格连接已就绪且未被手动隐藏。已展示的断线分组可在同一视图内按 §5.2 保留占位。手动指定来源无合格就绪连接时展示空视图，最后一个合格就绪展示组断线且无同源合格连接可接替时立即清空全部占位，禁止跨源回退。TS6 当前提示沿用 §3.3 的选择规则，TS3 当前提示由插件上报。TS6 当前连接提示为 0 或 null 时清除旧提示。当前连接不可用时，在同源取最早建立的合格连接。切换投影时从仍在运行的来源缓存静默发布，恢复暂停的来源须等待重新连接和同步。Mock 退出在一次提交中提升 `viewEpoch` 并发布真实源投影，期间真实事件已被消费，禁止补播动态或要求真实源重连。模式值固定为 `auto|ts6|ts3`，Mock 为独立的临时接管状态，不写入来源模式。

多服按「当前麦克风活跃服（高可信优先于中可信） > 最近自身发言服 > 连接建立顺序」选组。最近发言取 30s 内最后一次确认的自身发言开始时间，同轮快照重发不续期。最后按连接建立先后破同分。自动替换只能淘汰排名落后且已入选满 `10s` 的组，其中最低排名先出。空位可立即填充，未到期占位计入组数上限和全局人数预算，既非空位也不可被普通候选淘汰。永久失效、显式操作及 §5.2 高度降级可打断保持期。排名只决定入选，不直接改变当前布局，存活组按首次入选顺序排列，新组追加。替换是一次集合提交，满足保持期后可以由排名变化触发。高度裁减优先级只在结构提交重采样，存活组排在占位组之前，同类组按本次提交固定的仲裁优先级排定（纯成员/麦克风变化不更新布局优先级）。摘要计数随合格连接增删或过滤变化更新，计数变化归结构提交。

**手动隐藏与同服身份（P1-07）**。v1.1 隐藏仅本次应用运行有效，按 §3.1 管理。仅对已证实的同源运行内身份允许隐藏标记转移或在宽限期复用展示槽位。TS6 仅用实机确证非空、同服重连稳定且异服互异的 `uniqueIdentifier` 作后端运行内证据。现行 TS3 Bridge v1/v2 未传递足以确认同服重连的身份关联，且 UID 稳定性尚待实机确认，因此所有 TS3 断线重连都从新领域连接键独立竞争入选，禁止继承隐藏或旧槽位。未来须先实机确认 `VIRTUALSERVER_UNIQUE_IDENTIFIER` 的稳定性（含跨客户端重启）与唯一性，并修订线契约，才可考虑运行期匿名关联字段，如来源域分离的键控哈希。同源同 UID 的并行连接仍独立。禁止按服务器名或地址继承，禁止跨来源去重，原始 Server UID 禁止发给前端或进入日志、配置及样本。

#### v1.1 五层版本与集合局部恢复（P0-04）

| 层 | 作用域与递增条件 |
| :--- | :--- |
| `viewEpoch` | Rust 进程内整个投影，自 1 起递增。单/多服开关、数据源模式、Mock 接管进出改变时加 1，旧 epoch 的响应与事件失效。新 epoch 必须立即推送集合事件（允许空集合）以触发全量拉取。 |
| `collectionRevision` | 当前 epoch 的有序展示集合，自 0 起。每次提交增删、替换、重排或展示配置变更加 1。仅成员/快照/证据变化和本地高度截组均不递增。入选组进入占位时，随高度优先级更新在同次结构提交推进版本（通过 `updatedGroups` 携带同键的新基线）。新 epoch 归 0。 |
| `sessionId` | Rust 进程内全局单调分配，自 1 起。连接建立、重建、自身切频道或旧语音会话失效时仅给目标连接分配新值。同频道重拍、投影切换与 Tab 提示不改会话。 |
| `revision` | 当前连接语音会话的快照版本，从 1 起。每次提交完整替换快照（含失效与静默重同步）递增，新会话重新从 1 起。读取不推进版本。 |
| `sequence` | 当前连接当前快照的增量游标，自 0 起，每个已提交组增量恰加 1。动态事件引用关联增量序号。 |

计数为 Rust `u64`，v1.1 IPC 均使用无前导零的十进制字符串（0 除外），按整数比较，禁止回绕。Bridge `seq` 与本表独立。A 断线、切频道或局部重同步均不重置 B 的会话、序号、席位缓存和动态条。若高度计算暂裁掉已投影的组，前端仍消费该组状态与序号，立即清除其动态，恢复画面时静默呈现最新数据。

1. **初始化**：先注册监听并缓冲，再拉集合快照并原子安装所有分组游标。按连续集合版本回放结构，再回放同入选代、同组会话和修订的连续增量。完整推送快照可推进该组会话/修订，也须通过集合屏障，同版本推送不得把已推进的序号退回 0。结构事件原子移除旧键、安装 `addedGroups` 与 `updatedGroups` 的锚定基线并更新 `layout`，原有键不换入选代。占位基线与高度优先级同时生效，立即清本组旧动态。安装任意基线（初始化、重拉全集、局部重拉、`addedGroups`、`updatedGroups` 或完整推送快照）时，以该基线的 `sequence` 同步建立对应键、入选代、`sessionId` 与 `revision` 的动态条静默水位。`sessionId` 或 `revision` 切换时清本组旧动态并重建水位；同代同版本水位不得回退。初始化与恢复期间只推进动态去重游标，不回放动态。
2. **在线**：旧 epoch、旧入选代、旧会话/修订和重复事件丢弃。未来集合版本等待对应结构提交。单组收到缺基线的新会话/修订或序号不连续时，仅冻结该组、清其动态并单飞局部重拉，其他组继续。局部回包须匹配请求令牌和当前 epoch，等集合已追平回包版本且键仍属同次入选才可装入。若期间本组已被更高 (sessionId, revision, sequence) 的基线覆盖，则丢弃迟到回包，禁止回滚。group: null 时先等集合提交确认移除；若集合追平后仍存在矛盾，按集合断层恢复。回包无权改变集合。按回包游标丢掉已覆盖增量，回放其后连续增量。恢复时不产出历史动态。在线动态仅在对应入选代、会话、修订一致，`sequence` 严格大于其基线静默水位且关联增量已应用时显示，按组以增量 sequence 去重，每个增量最多关联一条动态。
3. **全量重拉与移除屏障**：更高 epoch、集合断层或缓冲溢出时取消旧拉取令牌并重拉全集。全量回包至少覆盖当前已知的 epoch 及该 epoch 内触发重拉的缺口版本，且不得倒退已装版本。一次未通过则保持失效/加载状态并在有界退避后重拉。移除立即清理对应组及缓冲，记录 `(viewEpoch, key, removalCollectionRevision)`，新增组记录此次入选起始版本。拒收较旧事件及迟到局部回包。全集基线覆盖移除版本且旧请求已取消后方可回收记录。全集基线以下的迟到事件直接丢弃。总缓冲最多 1,024 条、移除记录最多 256 个，单次拉取或等待缺口最多 5s。到期或溢出后废弃旧轮次、重新取权威基线，不淘汰仍有效的屏障来继续回放。
4. **显隐与到期**：`has_valid_data` 在 Rust 对 Arbiter 发布的展示集合取“任一有效 Ready 频道快照，或任一允许保留且未过 2s 的断线占位”。空集合为 false，锁定态按此自动显隐，编辑态仍提供静态预览。各组席位和发言缓存独立，语音前端全局一个到期计时器，取各组与聚合动态条的最早截止统一重算。Rust 用单一仲裁截止调度发布结构变化。

### 3.3 TS6（含 TS5）官方通道适配器规范

> 下列 M0/M2 接线与当前连接门控记录 v1.0，v1.1 的适配规则见本节末尾。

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
  - **路径 B（已授权后新入服或重连某服）**。分连接处理 `connectStatusChanged`（`1` 连接中、`2` 已连接、`3` 建立中、`4` 已就绪、`0` 断开）、`channels`、`clientMoved` 和 `channelsSubscribed`。M0 双服脱敏捕获中，频道列表和本人移动早于状态 `4` 和 `channelsSubscribed`，同步期间须缓存成员。收到显式订阅完成后，仍按原规则结合状态 `4`、频道列表已到达及本人有当前频道进入 `Ready`。
  - **缺少订阅完成事件时**。DEF-004 实机观察到新入服和单服重连均收到状态 `1 → 2 → 3 → 4`、频道列表及本人进频道，`channelsSubscribed` 计数为零。同一认证世代、同一 `connectionId` 的当前连接中，状态 `4` 明确给出有效自身 ID，该成员已有非零频道，且最近的 `channels` 列表包含该频道时，可以静默发布本人及已缓存成员的就绪基线。单独的频道属性更新不足以建立该频道基线。断开及开始新连接时清除旧连接证据，其他连接独立推进。
  - **成员补齐与动态**。上述基线只证明本人和当前频道已就绪。显式订阅完成前，后到成员仍按所属连接增量更新名单，进出动态静默；发言和属性照常更新。迟到的 `channelsSubscribed` 恢复后续进出动态，已有成员不重放。若始终缺少该事件，该连接持续静默进出提示；已入服的 `auth` 快照仍按路径 A 初始化。无超时推断名单完整。
- **宽容解析与防污染规则**：
  - 兼容字段别名并以 M0 TS6 6.0.0 实测样本冻结主映射：`talkStatusChanged` 为 `{ clientId, connectionId, isWhisper, status: 1|0 }`；`clientSelfPropertyUpdated` 省略 `clientId`，载荷为 `{ connectionId, flag, newValue, oldValue }`；`clientPropertiesUpdated.properties` 布尔字段为 `away`、`flagTalking`、`inputDeactivated`、`inputHardware`（`true`=启用）、`inputMuted`、`isPrioritySpeaker`、`isRecording`、`outputHardware`（`true`=启用）、`outputMuted`；`clientMoved` 中频道 ID 为十进制字符串而 `clientId`/`connectionId` 为数字。
  - 初始快照中 `away` / `isRecording` / `prioritySpeaker` 若缺失，默认视为 `false`；增量事件中**字段缺失表示保持原值**，只有明确的 `false` / `0` 才覆盖已有布尔状态。
  - 缺失 `clientId` 的 `clientSelfPropertyUpdated` 自动绑定到当前连接的 `selfClientId`。
  - 未知 ID / 非法枚举不得凭空创建成员；频道外耳语（非当前频道成员发来）不得把对方写入当前频道成员列表。
  - TS6 发言/耳语投影（DEF-003）：每条连接的每个成员独立维护「已确认耳语」锁存，仅当显式 `talkStatusChanged.status === 1` 且 `isWhisper === true` 时建立/保持 `whispering`；同一成员后续普通发言事件（`status === 1` 且 `isWhisper` 为 `false`/缺失，或 `flagTalking: true` 的普通属性增量）在停止前不得把已确认耳语覆盖为 `talking`，但 `false`/缺失绝不得反推为 `whispering`。`status === 0` 停止、自身或他人切频道、连接离开 `Ready`/断线/重连/重新认证快照重建时清除该锁存（静默重置不得伪造 `last_talk_ended_at_ms`）；若停止帧确实缺失，已确认耳语锁存保持到下一次有效停止或上述边界，不得凭超时、缺失帧或普通事件推测停止/耳语。已确认耳语停止后前端 `250ms` 视觉缓冲继续沿用耳语视觉态，不回落普通发言绿色。后台或频道外未收到 `isWhisper === true` 的入站事件只按普通发言处理或忽略，不推测耳语。
  - 归档脱敏与状态容错规则：`auth.connections[].status` 解析须显式区分 5 种真实状态 `Known(0..=4)` 与 `Redacted`（`[REDACTED]`）、`Missing`（字段缺失/null）、`Unknown`（未知数值/非法字符串/非法结构）。真实运行态（`Ts6Session::new()`）仅允许 `Known(Ready)` 即 `status === 4` 进入 `Ready`，`Redacted` / `Missing` / `Unknown` 即使携带完整 `clientId` / `clientInfos` / `channelInfos` 也绝不得判为活跃连接；仅显式离线归档样本回放构造器（`Ts6Session::new_for_redacted_fixture_replay()`）允许 `Redacted` 且携带快照负载的连接作为活跃回退候选，且该模式下 `Missing` / `Unknown` 仍拒绝进入 `Ready`。`auth` 帧 `status.code === 0` 但 `payload.connections` 非数组或关键字段类型破坏时，解析器须返回可识别的 `ProtocolError::IncompatiblePayload`，会话记录协议不兼容标记供下游运行时推进 `Incompatible`，不得静默忽略并卡死在 `Synchronizing`。未列入白名单的事件类型或事件类型被遮蔽为 `[REDACTED]` 时，解析器须无副作用忽略未知/被遮蔽事件。
  - 路径 A 当前连接选择规则：初始以 `auth.currentConnectionId` 为准；当 `currentConnectionId === 0` 时，必须严格保持协议原始 `connections[]` 数组顺序，在候选连接中优先选择首个 `status === 4`（`Known(Ready)`）的活跃连接，离线样本回放模式再回退至首个允许的脱敏活跃快照，禁止因 `BTreeMap` 按连接 ID 排序改变选择结果。
  - 当前连接跟踪与静默重置规则：初始以 `auth.currentConnectionId` 为准（为 `0` 时按上条回退）；多服务器并发时各 `connectionId` 状态独立缓存，非当前连接上其他成员的后台更新不产生活跃会话事件、不抢占当前显示；除显式 `currentConnectionIdChanged` / `currentConnectionChanged` / `activeConnectionChanged` 事件及非当前连接首次完成就绪同步外，由于 TS6 6.0.0 切换服务器 Tab 不下发独立的当前连接切换事件，当**自身**在另一已就绪连接上主动切换频道（`clientMoved` 且频道变化）、激活该服麦克风（`inputHardware: false→true` 或 `inputDeactivated: true→false`）或开口发言（`talkStatusChanged` / `flagTalking: true`）时，自动将该连接切换为当前活动连接并静默重置快照；当前连接收到 `connectStatusChanged status === 0` 断开时回退至其余就绪连接。连接切换、重连重置、自己切换频道与 `Synchronizing` 阶段均通过重置/完整快照静默处理，不生成成员进出动态事件；仅在当前连接 `Ready` 状态下他人的真实进出频道生成动态。自己切换频道时须清除该连接内所有成员的过期发言状态（`talk_status` 归 `Silent`、`talk_started_at_ms` 与 `last_talk_ended_at_ms` 均置空），仅依据新频道后续有效发言状态重建，且静默会话重置不得伪造 `last_talk_ended_at_ms`；`clientMoved` 中他人 `newChannelId === 0` 离服时须从该连接 `clients` 缓存彻底移除该 `client_id`，防止同连接复用该 ID 时继承旧昵称/静音/录音等身份属性。

#### v1.1 多连接输出与麦克风证据（P1-01 / P1-02）

- 保留双初始化和认证世代校验。按事件的 `connectionId` 独立维护每条连接的同步、成员、频道、发言证据与移除；`status === 0` 移除目标连接。全部 Ready 连接都向 Store 输出快照、增量和生命周期，`clientSelfPropertyUpdated` 用事件所属连接的 `selfClientId`。当前连接提示供单服投影使用，不门控采集。TS6 6.0.0 的无事件 Tab 切换不推动多服投影，禁止通过周期重连、窗口/内存读取或全局输入 Hook 补探。
- **高可信**：已知本人 ID，且该 Ready 连接的最新有效事件确认本人实际发言（`talkStatusChanged.status === 1` 或其最新 `talkStatus` 与本人的有效 `flagTalking === true` 相互印证），或明确确认本人向外耳语。缺失 `isWhisper` 只保留已确认的发言证据，禁止补出耳语方向。收到耳语、他人发言或合成样本均不能证明自己的麦克风活跃。TS6 后台耳语真实投递待 MS-T16。
- **中可信**：无高可信证据，本人明确 `inputHardware === true`、`inputDeactivated === false` 且 `inputMuted === false`。只有已证实等价的组合可代替硬件与停用位，单独 `inputHardwareDisabled: false` 不补齐缺失字段。同源其余已建立连接（含隐藏、未入选或同步中）均须有显式未激活、禁用或静音证据，否则不亮中可信标记。
- **不亮标**：连接非 Ready、自身未知、必需值缺失/非法、证据冲突或过期。字段在连接内保留 true/false/未知，增量缺字段保持，显式无效值撤回证据。快照缺失从未知开始，显式实测静音、停用或硬件禁用与正在发言相矛盾时标记为 none，禁止继续引用旧的高可信证据。禁止从 `unwrap_or` 或成员行显示布尔值推断输入可用。停止仅撤回高可信证据，断线、重认证与切频道清除旧会话证据。跨来源各自判定，两端确认自身发言可同时亮标。

#### v1.1 TS6 服务器头像

从成员快照、移动和属性增量的 `properties.flagAvatar` 读取 32 位十六进制 MD5；本人 `clientSelfPropertyUpdated` 的 `flagAvatar` 优先取同名属性，兼容 `newValue`。增量缺字段保留，显式空值或无效值清除。只向前端发布不透明的 `avatarHash` 版本，保留 `avatarUrl = null`。仅当前就绪成员可经既有 IPC 获取缩略图。

Rust 在 Windows LocalAppData 下的 `TeamSpeak/Cache/Default/<服务器>/clients/` 查找 `avatar_` 后接 40 或 64 个 a～p 的文件。MD5 仅用于匹配内容，沿用 2 MiB、文件句柄校验和静态缩略图限制。单次最多检查 128 个根目录项、4096 个客户端目录项、32 MiB 候选内容。未命中时依次等待 250、1000、3000 ms 重试，失败显示首字母。忽略远程账户头像 URL。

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

> 本节旧 Tab 门控与 M3 实现记录 v1.0。下列 v1.1 条款与 [DEV_STANDARDS.md](./DEV_STANDARDS.md#33-c17-ts3-插件红线) 共同约束多 Handler 实现。
- **完整回调监听**：
  - 发言与连接：`ts3plugin_onTalkStatusChangeEvent`、`ts3plugin_onConnectStatusChangeEvent`、`ts3plugin_onServerStopEvent`、`ts3plugin_currentServerConnectionChanged`
  - 频道与成员移动：`ts3plugin_onClientMoveEvent`、`ts3plugin_onClientMoveMovedEvent`、`ts3plugin_onClientMoveTimeoutEvent`、`ts3plugin_onClientMoveSubscriptionEvent`（订阅可见性变化与真实进出区分，不触发虚假动态条）、`ts3plugin_onClientKickFromChannelEvent`、`ts3plugin_onClientKickFromServerEvent`、`ts3plugin_onClientBanFromServerEvent`、`ts3plugin_onChannelSubscribeFinishedEvent`
  - 属性与频道信息：`ts3plugin_onUpdateClientEvent`、`ts3plugin_onClientSelfVariableUpdateEvent`、`ts3plugin_onUpdateChannelEditedEvent`、`ts3plugin_onAvatarUpdated`
- **v1.1 回调隔离**。处理移动事件前先记录连接和语音会话，枚举期间若 Handler 已被复用，旧事件不得删除新连接、切换其频道或增删其成员。头像回调在锁外复制缓存和校验路径，提交前复核连接、语音会话及采集版本。
- **多服务器 Tab 策略**：v1.0 仅跟踪当前选中的 `serverConnectionHandlerID`。插件启动时主动调用 `getCurrentServerConnectionHandlerID` 并在已连入状态（`STATUS_CONNECTION_ESTABLISHED`）下主动生成快照；切换 Tab 后重新抓快照，非当前 Handler 的事件一律忽略。
- **枚举细节**：
  - 初始快照遍历当前频道 SDK 成员列表，对自身和远端成员逐个调用 `getClientVariableAsInt(..., CLIENT_FLAG_TALKING, ...)`。成功返回的发言标志用于建立初始发言状态和开始时间。查询失败且无耳语状态时，初始快照回落为沉默，后续由宿主回调更新。
  - 远端成员已通过回调确认正在向本机耳语后，收到普通发言停止事件时，若 SDK 对同一 Handler、同一成员的接收耳语查询为真，或该成员的宿主发言标志仍为真，则保留已确认的耳语状态和原起始时间。发言标志单独不建立耳语状态。显式耳语停止照常清除；无上述正向证据时按原停止规则处理。
  - `STATUS_TALKING_WHILE_DISABLED = 2`（闭麦状态下说话）映射为 `"silent"`，不触发高亮也不抢占席位。
  - 本人向外耳语（`isWhispering`）或接收耳语时，快照与正在发言的回调增量均映射为 `whispering`。同一语音会话内，本人仍在发言时，普通发言回调、通用发言属性置位及同频道快照重拍均保留已确认的耳语状态，即使 SDK 耳语查询返回 false 或失败。停止发言、发言被禁用、自身切频道或重建语音会话时清除缓存的耳语状态。
  - 注意 `HARDWAREINPUT_DISABLED = 0`（0 表示禁用，1 表示启用），正确转换为布尔字段 `inputHardwareDisabled`。
- **M3-T4 实现约定**：`ts3-plugin/src/sdk/` 提供 `SdkClient` 与 RAII `SdkOwnedMemory`，所有 SDK 分配返回的字符串/数组内存统一在离开作用域时调用 `freeMemory` 释放并深拷贝为 `std::string`/`std::vector`；任一必需查询（连接状态、自身 ID、自身频道、频道成员列表）失败时快照降级为 `syncState = "invalidated"`，可选属性与名称查询失败时回落默认值或 `null`。当前 Handler 尚未就绪时，订阅完成、自身移动或频道更新回调可在 SDK 确认连接已建立后重新采集并静默发布有效快照。发送线程仍只读取缓存。`ts3-plugin/src/state/` 的 `PluginState` 在 `ts3plugin_init` 时主动调用 `getCurrentServerConnectionHandlerID` 并采集当前频道完整 `SnapshotPayload`（成员按 `clientId` 升序）；`voiceSessionId` 初始为 `1`，在插件重新初始化、当前 Handler 切换、自身切频道、连接离开/重新进入 `STATUS_CONNECTION_ESTABLISHED`、服务器停止时递增；`revision` 在每次快照重建时递增。除上述 15 个回调外，同时导出 `ts3plugin_onChannelSubscribeEvent`、`ts3plugin_onChannelUnsubscribeEvent`、`ts3plugin_onUpdateChannelEvent`：频道订阅、订阅可见性变化与频道信息更新只做静默完整快照重建，不生成虚假进出增量；真实成员进出、发言与属性变化通过 `StateEvent(Snapshot/Delta)` 发布到有界队列；`talk` 增量同时携带 `talkStartedAtMs`/`lastTalkEndedAtMs` 成员的 `properties` 补丁；移动/超时/踢出/封禁的 `member_left` 增量 `reason` 固定为 `moved|timeout|kick_channel|kick_server|ban`。所有回调入口均包裹 `try { ... } catch (...) {}`，严禁异常跨越 C ABI。
- **线程分工与安全卸载（`ts3plugin_shutdown`）**：
  - 回调线程仅查询必要 SDK 数据、深拷贝为纯值对象入队、更新内部状态缓存，**绝不持锁执行网络 I/O**；发送线程不调用未经确认线程安全的 SDK 函数，不保存任何 SDK 裸指针。
  - **M3-T5 队列接线**：`PluginState` 串行化频道缓存更新与事件发布。SDK 采集和快照复制都在队列锁外完成。消费者通过 `tryNextEvent()` 或带超时的 `waitNextEvent()` 取出纯值事件。插件关闭时 `stop()` 清空待发内容并拒绝入队，重新初始化时 `reset()` 清空队列并恢复接收，两者均唤醒当前等待者。
  - **M3-T6 工作线程接线**：`ts3plugin_init` 采集初始状态并启动一个网络工作线程。工作线程通过队列接口消费纯值事件并请求缓存快照，网络故障进入退避，TS3 回调继续更新缓存。Socket 使用非阻塞 Winsock，连接、读写就绪等待可唤醒，短暂的句柄操作与关闭使用同一互斥锁。
  - `shutdown` 严格执行 6 步：① 置位停止标志拒绝继续处理任务 → ② 唤醒退避条件变量并停止 EventQueue（其 `stop()` 同时拒绝入队、丢弃待发数据并唤醒消费者）→ ③ 对当前 Socket 执行 `shutdown(SD_BOTH)` 和 `closesocket()`，唤醒网络等待 → ④ `thread.join()` 等待线程退出、释放在途事件 → ⑤ 关闭 Winsock 事件并调用 `WSACleanup()` → ⑥ 返回允许 DLL 卸载。

**v1.1 多 Handler**：宿主初始化时调用 API 26 的 `getServerConnectionHandlerList`，仅成功且首项为 0 表示空集合。逐 Handler 检查 `STATUS_CONNECTION_ESTABLISHED`，枚举/必要查询失败走失效与有界恢复。SDK 内存在同一宿主调用作用域内用 `freeMemory` 释放。所有回调按所属 Handler/世代处理，当前 Tab 只上报提示。锁、卸载及跨线程调用按工程规范 §3.3。

**TS3 麦克风证据**：本 Handler 的 `getClientID` 确认本人后，`STATUS_TALKING` 或明确自身发送耳语为高可信。`STATUS_TALKING_WHILE_DISABLED`、接收耳语、选中 Tab 均不构成证据。中可信须本 Handler 显式 `CLIENT_INPUT_DEACTIVATED == INPUT_ACTIVE`（0）、`CLIENT_INPUT_HARDWARE == HARDWAREINPUT_ENABLED`（1）和 `CLIENT_INPUT_MUTED == MUTEINPUT_NONE`（0），且其余已建立 Handler（含隐藏或未入选）明确未激活、禁用或静音。后台 `CLIENT_INPUT_DEACTIVATED` 独立性和回调覆盖实机确证前，TS3 一律禁止中可信亮标。缺失、查询失败、冲突与非就绪均不亮。停止撤去发言证据，失效或换语音会话清除旧证据。v1 兼容适配只采用能由 v1 帧正向确认的本人普通发言，不能用汇总耳语态确认方向。

#### 3.4.3 可信本地 TCP Bridge 协议（双向鉴权 + NDJSON）

> 绑定、DPAPI、单认证槽及心跳/退避为共同边界。以下 M3 消息与行为记录 Bridge v1，v2 的格式和处理见本节末尾。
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

##### Bridge v2（v1.1 目标，P0-01）

**版本和能力握手**。沿用 v1 的 loopback TCP、单已认证槽、DPAPI 派生 INI、双向 HMAC-SHA256 证明计算、常量时间验证与 5s 握手上限。v2 握手使用相同四步、对应字段顺序及值域，所有帧的 `v` 为整数 2。按下表在原字段之后追加字段，所有列出的能力必需。只有通过双向认证且四步版本与选择一致，才可接受业务帧；鉴权前的其他消息立即断开。

| 握手帧 | v2 追加字段及约束 |
| :--- | :--- |
| `hello` | `capabilities: ["connection_batch","multi_connection","scoped_resync"]`，作为有序能力提议。 |
| `challenge` | `capabilities` 必须为上述完整列表，作为服务端选定能力。 |
| `auth` | `capabilities` 回显选定列表。 |
| `auth_ok` | `capabilities` 确认同一列表，并提供新的 `bridgeSessionId`。 |

版本按第一帧 `hello.v` 选择，该 TCP 期间固定。双方严格校验所见版本及完整能力列表，按所选版本的规则认证和处理后续帧。任何后续顶层 `v` 不匹配均结束该传输。v2 只接受表中精确列表，重复、缺失、次序错误或不一致按协议不兼容结束握手。`auth_err` 沿用 v1 结构并增加 `unsupported_capabilities`，有效 v2 提议的错误帧使用 `v: 2`。v1.1 桌面端收到合法 v1 `hello` 时走原样的 v1 鉴权与编解码，认证成功后以单 Handler 接入，TS6 多服保持可用。v1 就绪基线与增量按本人发言状态派生麦克风证据，普通发言为 `high`，静默、方向不明的耳语、未知或非就绪均为 `none`。设置页每次应用运行最多一次非阻塞升级提示。认证失败、缺损帧、超时或能力不兼容均禁止自动降级。v2 插件只发 v2 `hello`，连 v1.0 桌面端预期被拒绝或断开，按有界退避处理，TS3 数据不可用，宿主与 TS6 继续工作。用户可以安装匹配桌面端的 v1 插件。

**编码及公共头**。沿用 v1 UTF-8、紧凑 NDJSON、转义及递归拒绝重复键规则。连接标识与线计数须校验值域及正数要求；数字字段使用无前导零的十进制整数字面量，禁止指数、小数或负值。除本节的专属规则外，快照与增量负载按 v1 校验。所有 v2 对象允许忽略未知字段但仍检查重复键。每帧先对最终 JSON 编码（含头部及 JSON 字符串二次转义）检查 `<= 65,536` 字节，终止 LF 另计，线长最多 `65,537` 字节。读取按 LF 流式限长。未知消息类型或不能安全确认归属的帧按会话错误处理。控制与批次帧不携带连接头。所有连接数据帧字段顺序为 `v,type,bridgeSessionId,connectionId,voiceSessionId,revision,seq,batchId`，后接下表专属字段。`connectionId` 为插件在生命周期内从 1 单调分配的规范十进制 u64 字符串，建立或 Handler 重用生成新值，TCP 重连可沿用仍在线的插件连接 ID。 `voiceSessionId` 为同连接的 u64 十进制字符串，首次为 1（含尚未形成首份快照的连接），自身换频道或语音会话失效重建时递增。`revision` 为同一语音会话完整快照版本（JSON u64 数字，从 1 起，每次准备发送新权威快照或显式失效递增，新语音会话从 1 起）。增量和提示绑定其基线修订，移除引用当前会话和最近已分配修订（若从未分配可为 0，其余帧的修订必须为正数）。`batchId` 在批次内为批次 ID，批次外为 `null`。`seq` 为 Plugin → Server 的 JSON u64 数字，在每个 `bridgeSessionId` 内从 1 开始，所有下表连接帧及 `sync_begin`/`sync_end` 按实际发送顺序逐帧加 1，包含每个分片。握手、心跳、请求不占用 `seq`。计数器都禁止回绕。

| 帧类型（Plugin → Server） | 专属字段（按序）与处理 |
| :--- | :--- |
| `snapshot` | `payload` 沿用 v1 `SnapshotPayload`，`connectionId` 和 `revision` 必须等于帧头，v2 仅接受 `syncState: "ready"`。完整快照原子替换该语音会话的基线。 |
| `snapshot_chunk` | `chunkIndex,totalChunks,data` 沿用 v1 分片字段，首片索引 0。所有片的连接头除 `seq` 外相同，且总片数相同。重组版本规则同 `snapshot`。 |
| `delta` | `payload` 沿用 v1 `DeltaPayload`。只在已安装的就绪基线内接受增量。属性更新补丁语义沿用 v1。 |
| `connection_invalidated` | `reason` 取 `syncing`、`capture_failed` 或 `resource_limit`。显式结束当前连接的同步尝试并清有效数据，连接仍在权威清单内。恢复必须用更高版本的完整快照。 |
| `connection_removed` | 无附加字段。永久终结当前 Bridge 会话内该 ID，清空待发、重组和状态。 |
| `connection_focus` | `current: boolean`。仅单服兼容选择提示，`true` 唯一地替换旧提示，`false` 仅清除该连接自身的提示。 |
| `connection_mic` | `evidence` 取 `high`、`medium` 或 `none`。插件按 §3.4.2 判定，初始快照零证据，在就绪快照后发布当前值。失效、移除与快照替换清旧值。每次就绪基线后补发当前值（含 none），焦点与麦克风提示均携带该基线版本。 |
| `sync_begin` | 全局批次帧，字段顺序 `v,type,bridgeSessionId,seq,batchId,connectionIds`。清单是起始截点的全部连接 ID（含暂未同步的已建立 Handler），升序且唯一，可为空。 |
| `sync_end` | 全局批次帧，字段顺序 `v,type,bridgeSessionId,seq,batchId`。只有对应起始清单中每个连接得到完整就绪快照、显式失效或显式移除后才合法。 |

**TS3 本地头像**。v2 可在完整快照的 `members[]`、加入事件的 `member` 和属性增量的 `properties` 尾部附加 `avatarCacheHint`。快照或新成员省略时使用首字母，增量省略保留当前头像，增量 `null` 撤销当前头像。本人和他人的标准路径均为相对 TS3 默认缓存根的 `<server_cache_id>\clients\avatar_<a-p × 40>`，服务器目录名为 40 个 ASCII 字母、数字、`+` 或 `=`。标准相对路径长 96 字节。仅当客户端 ID 等于此连接的本人 ID 时，另允许 56 字节的 `<server_cache_id>\clients\avatar_`。插件按连接校验，Rust 读取前独立复核当前就绪会话和本人身份，其他成员不得使用短路径。TS3 插件在宿主回调的锁外采集阶段使用 API 26 getAvatar 获取当前频道成员的缓存路径。缓存未命中时，允许 TS3 客户端从其头像来源下载并写入自己的缓存，Overlay 只读取通过校验的本地文件。当前频道快照、成员加入、本人 onClientSelfVariableUpdateEvent 的 CLIENT_FLAG_AVATAR 及成员 onUpdateClientEvent 可触发查询。插件仅在本地按连接及成员比较头像标识，标识改变时即使文件路径相同也重新发布提示。没有头像或尚未取得有效路径时显示首字母；下载完成和删除可由 ts3plugin_onAvatarUpdated 通知，同名通知也会刷新。v1 保持原有线帧，v2 无需新增必选能力。

提示经过当前认证传输、连接、语音会话和成员校验后，Rust 在白名单根内通过受控句柄读取并有界解码。换图提示可能早于缓存写入，若文件暂不可读、解码失败或内容与上次相同，后台依次等待 150、350、800、1500 ms 重读；新通知和会话失效取消旧任务。同一成员连续收到换图通知时，后继任务沿用上次已发布图片的摘要，避免把尚未替换的文件立即当成新图。无效、缺失、移除和会话切换撤销旧绑定与待处理结果，成员 ID 复用不能恢复旧头像。绝对路径、缓存线索、UID 和内容摘要均不进入前端或日志。前端成员只携带不透明 `avatarHash`，`avatarUrl` 为空，图像通过受限的本地命令按需读取。

**权威同步批次**。认证后自动发送，整源重同步也发送。同一 TCP 同时至多一个批次，`batchId` 为从 1 起单调分配的 u64 十进制字符串。批次期间只发送带当前 `batchId` 且属于清单的快照、失效、移除与附属提示。正常增量由连接队列在批次后发送，必须匹配安装基线。快照提交截点之后的变化按连接顺序缓存，积压则以新完整快照恢复。清单内连接在批次结束截点前移除时，先完成已开传的分片或结束传输，再在 `sync_end` 前发移除；移除优先于已收到的快照，先撤销该键的暂存数据并立刻建立移除屏障，新连接推迟到结束后首次快照/失效。结束截点在同一生命周期序列中排在之前已知的移除之后，后续增删在批次帧后有序发送。批次内任意失效或移除可立即隔离该连接，接收端暂存其他批次结果，到合法 `sync_end` 原子提交清单、版本和状态。只有此时才能据缺席推断旧连接已移除，空批次等价显式清空 TS3。提交后的清单为起始集合减去批次内已移除项，保留显式失效项。旧清单中缺席项同样建立移除屏障，整个提交只改变 TS3 范围。重复起始、结束缺项或批次超 30s 结束 TCP 并重新认证，未完成批次丢弃；TCP 断开的状态失效与清单缺席推断是两件事。在已有权威清单时，全量核对期间未隔离的旧组可保持显示；认证首批提交前没有可用基线。清单外、错误批次 ID、同批次同键重复终态（后到移除除外）均拒绝提交并结束 TCP。单连接快照可定位的失败将该条目标记为本地失效，只有收到该快照的完整线帧（含全部分片且边界可确认）时，才允许在 `sync_end` 将本地校验失败计作该连接的已交付失效，并在批次提交后单独重拉。缺少某项的完整传输、显式失效或移除仍视为批次未完成。

批次内连接快照发生可定位的局部校验失败时，按 `(batchId, connectionId, voiceSessionId, revision)` 标记失败基线。其后同基线 `connection_mic`、`connection_focus` 在通过可信帧头和顺序校验后只消费全局线序 `seq` 并丢弃，不应用、不暂存、不推进连接版本、不修改任一连接的焦点或麦克风状态，也不重复排队恢复。完整交付但校验失败只按该连接本轮失败处理一次；显式移除仍按批次规则优先。

**恢复与屏障**。v2 `ping`/`pong` 沿用 v1 结构（`v: 2`），5s 心跳，15s 无完整合法帧超时。Server → Plugin 的 `resync_req` 字段顺序为 `v,type,bridgeSessionId,scope,connectionId,reason`。`scope: "connection"` 必带当前连接 ID，`scope: "all"` 省略 ID；`reason: "server_request" | "invalid_snapshot" | "chunk_timeout" | "base_mismatch"`，全量使用 `server_request`。局部响应在同一 TCP 返回 `batchId: null` 的更新版本快照或显式失效，或以连接移除终结；全局线序持续递增。已移除键忽略请求。切频道与队列饱和主动推该连接的新快照，其他连接照常消费。可信帧头下的连接基线版本、快照或分片错误只隔离目标连接，消费线序后进入下述恢复。TCP 断开、认证世代失效、全局 `seq` 断层、不可定位或失去帧边界时关闭 TCP，重认证后全量恢复 TS3，TS6 不参与。

1. **发出局部请求**。每键至多一个待处理请求，记录发出时的连接版本下界。首次可立即发出，自请求发出起 `5s` 内须收到该键严格更新版本的完整快照、索引 0 的合法首片或显式失效，或者收到合法移除。心跳、其他连接帧及旧版本或重复帧均不延长截止时间。首片及时到达时改为独立的整份分片截止，自首片起 `5s`，后续分片不续期；完整快照替换同轮分片须遵守分片线序规则。
2. **终结局部请求**。安装该键严格更新的 Ready 基线（含主动推送）或收到严格更新的显式失效，立即释放请求、取消该键计时及重试并清零连续失败。显式失效保持该键非 Ready，后续靠适配器主动推送更新基线恢复。移除立即释放请求、清空该键的全部恢复状态并建立移除屏障。批次开始时由批次接管已有待处理局部请求，取消其计时及占用，暂停发出新局部请求且不额外计失败。合法批次提交后，更新基线、显式失效或清单移除分别产生上述终态；仍未取得终态的已隔离键保留失败计数，普通批次后按各键原重试下界恢复局部请求，发送时间最早为批次完成与原下界两者中较晚者，全量请求发起的批次对升级目标按第 4 步处理。迟到响应只按该连接当前版本及批次屏障校验。
3. **失败与限速**。局部响应截止、分片总截止或该轮响应校验失败均立即释放待处理请求，保持该键隔离并累计一次连续失败。失败轮的迟到分片只按分片规则排空，附属提示不得重复计失败。前两次失败，重试最早在最近一次失败发生 `1s` 后，且同键两次请求发送至少间隔 `1s`。第三次连续失败立即退出局部重试并进入全量核对，其他键的正常流量不推迟此出口。各截止和限速基于单调时钟独立调度，收到帧时仍校验截止，无需等待网络空闲。
4. **全量核对与断开**。应用也可在健康 TCP 上显式请求全量核对。每个 TCP 至多一个待处理 `scope: "all"`；合并同时升级的目标，挂起局部请求。若已有批次，先按其独立 `30s` 截止完成或断开，仍需核对时立即发全量请求。从全量请求发出至合法 `sync_end` 的总截止为 `30s`（含等待 `sync_begin`）。认证首批同样须在 `auth_ok` 发出后 `30s` 内完成；任何批次均不因心跳或后续帧续期。全量批次必须合法提交，且所有升级目标必须取得更新 Ready 基线、更新的显式失效或权威移除；目标仅以本地校验失败交付仍视作全量核对失败。若全量核对或批次校验失败、任一截止超时，主动关闭 TCP，取消全部恢复状态，按退避重连并重新认证，以首批恢复 TS3。健康键在排队等待及核对期间按权威批次规则继续消费或保持原已提交状态。

接收端先验证认证世代及线序列，后验证连接和版本。连接移除淘汰其全部批次暂存和分片，按 (voiceSessionId, revision) 的整数元组比较版本。旧版本帧在消费合法线序后丢弃。同版本的重复快照或失效不得覆盖基线及已应用增量。只有更新的快照或显式失效可推进版本，指向尚未安装的未来基线的增量或提示触发局部恢复。批次暂存独立校验并以接收时的已知版本下界为准，批次终态采用更新修订。批次外的新 ID 必须先交付完整快照或显式失效，增量与提示不能创建连接。移除 ID 在当前 Bridge 会话内不得复用，接收端保留该会话的移除屏障（最多 1,024 条，触顶后在接受更多连接数据前结束 TCP 并重建认证世代）。源适配器同步撤去领域键，前端另按 §3.2 的集合屏障处理。跨 `bridgeSessionId` 一律重新分配领域连接键，即便插件沿用 `connectionId`；Bridge v2 当前无可用于同服槽位关联的身份字段，TS3 重连按新连接独立入选。未来匿名关联及原始 Server UID 边界见 §3.2。发送端在序列分配前抛弃过期缓存，禁止在删除帧之后向同 ID 发任何连接数据。

**快照、队列与公平**。每份快照按原始 `SnapshotPayload` UTF-8 JSON 累计最多 `512 KiB`（524,288 字节），最多 `1,024` 片，不截断 UTF-8 字符。单 TCP 只允许一份在途分片快照，发送与接收各对整份快照使用从首片开始的 5s 总截止，不逐片续期。首片至末片之间只允许完整心跳帧穿插（请求可接收并排队），任何数据帧、批次帧或移除不得插入。每片边界检查停机并可停止整条传输，半帧写入后出错或取消必须关闭 TCP。接收分片超时需继续检查线序，以已知头和分片序号继续排空该快照的剩余线帧，禁止积累分片数据，按局部失效重拉；批次未收齐仍按批次截止处理；发送已无法在截止内结束则关闭 TCP。

全插件所有子队列合计最多保留 `256` 条增量且最多 `1 MiB`（1,048,576 字节），两者任一触顶即受限。按最终 JSON 帧字节计费，待分配 `seq` 按 u64 最大十进制位数计费，LF 不计。包括发送中仍被保留的增量，各保留副本分别计费。每连接逻辑子队列有界轮询，每次至多发送一个增量或一份完整快照。若单条增量以拟发送的头部及下一 `seq` 完成最终 JSON 编码后超过 `65,536` 字节（不含 LF），在分配或推进全局 `seq` 前拒发，清空目标连接待发增量并从最新缓存重拍权威快照；重拍仍超过 `512 KiB` 时发送 `connection_invalidated(resource_limit)`。其他连接的队列和全局线序照常推进。仅在队尾并按 `connectionId + voiceSessionId + clientId + kind` 合并可覆盖的 talk/属性增量，禁止跨完整快照、成员进出或移除边界。先隔离积压源、清理其落后增量并置局部重同步。竞争时从持有最多增量计费字节的队列释放待发积压（同额按连接建立顺序），公平游标只前进，不因热服重拍重置。移除与失效使用独立控制额度，不得被增量淹没。每连接最多一个待发不可变快照引用，全插件只编码一份在途快照，Rust 只保留一份在途重组。控制、当前缓存、批次暂存及编码峰值独立有界，禁止借用增量预算；最多跟踪 64 条连接，含失效连接。若枚举失败或容量无法表示全集，禁止提交截断清单。恢复前结束传输并按认证退避，桌面端标记 TS3 未就绪；可通过本地脱敏诊断记录固定原因 `capture_failed` 或 `resource_limit`。单连接快照超限发送 `connection_invalidated(resource_limit)`，其他连接仍可用。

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

## 4. 多悬浮窗框架与独立歌词窗口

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

> 本节 M1 与固定槽位记录 v1.0。v1.1 多服使用同一个 `overlay-voice` HWND，以首个分组标头为内容锚点，原生约束见本节末尾。
- **生命周期与异常恢复**：
  - `locked` 视为**运行时交互状态**而非持久化开锁态：**每次应用启动（包括上次异常崩溃后重启）一律默认恢复锁定穿透模式**，绝不允许透明窗口意外拦截鼠标。
  - 无有效语音源且已锁定时自动隐藏窗口；无有效语音源且处于编辑模式时显示 3~4 条静态占位示例供对准位置。
  - 用户通过托盘隐藏悬浮窗时保留最新数据状态但停止前端渲染动画。
- **编辑模式切换**：
  - 设置页按钮 + 系统托盘菜单均可切换「锁定位置／解锁位置」。
  - 编辑模式优先保持不抢焦点（`WS_EX_NOACTIVATE`），仅恢复鼠标交互与拖拽条（M0 实机验证拖拽兼容性）；编辑态顶部快捷锁定按钮与前端共享确定性逻辑矩形（相对编辑框左上角 `x=140, y=10, w=68, h=20`，动态条向上时编辑框距窗口顶部 `46px`，两态最小逻辑宽 `216px`），Win32 顶层命中区按 `userScale * dpi / 96` 与半开区间 `[left, right) × [top, bottom)` 计算，且仅当按下与松开均在按钮内时触发锁定；拖拽结束通过单次 300ms Win32 防抖计时器触发（触发即销毁，无常驻轮询）按当前显示器工作区保存逻辑坐标与 `monitorId`，后续无位移点击不丢弃待提交坐标，应用退出前冲刷未提交坐标。
  - 两态始终保留相同的顶部控制栏槽位与外框内边距。切换时原生窗口位置、尺寸及成员屏幕像素坐标保持恒定，控制栏和编辑外框仅变更可见样式。锁定时整个窗口（含透明槽位）鼠标穿透。
  - 锁定状态切换严格遵循原子顺序：先修改并复核 Win32 扩展样式生效，再提交运行态 `locked`；若锁定穿透失败，绝不误报已锁定并立即保护性隐藏窗口，防止透明窗口拦截鼠标。
  - **可选全局快捷键**：**默认禁用**。默认提供语音位置锁定和语音显示两项。启用歌词后追加歌词显示，独立锁定时再增加歌词位置锁定。联动时沿用语音的锁定绑定控制两个窗口，显隐始终独立。所有动作复用托盘和设置页的运行状态。仅用 Windows `RegisterHotKey` 注册到应用自身的主窗口，屏蔽长按连发。快捷键须含 Ctrl、Alt 或 Shift 的至少一项，加主键盘区字母、数字、F1–F11／F13–F24 或支持的导航、编辑与标点键（`[`、`]`、`-`、`=`、反引号、反斜杠、`;`、单引号、`,`、`.`、`/`）。录制优先按 `KeyboardEvent.code` 识别物理键位，Ctrl 或 Alt 组合在中文输入法标记为合成态时继续识别。小键盘按键暂不支持，所有已保存的组合（含暂未启用的歌词绑定）须互不重复。录制期间已注册按键由设置页接收，暂停悬浮窗动作。Esc、切换设置页或主窗口失焦可取消录制。开始与取消按会话顺序处理，已取消或淘汰的会话无法重新进入录制。设置页先建立原生录制监听，再允许启动录制。原生录制事件投递失败时结束本次录制，后续快捷键恢复悬浮窗动作。原生确认启动后，设置页在录制期间每 500 毫秒及窗口获焦时读取当前会话，发现会话已结束或不匹配时退出录制并提示重新录制。编辑组合时遇到系统注册冲突，显示中文错误并保留原注册与配置。启动及切换模式时逐项恢复可用绑定，单项冲突只影响该动作，保留设置并提示重新设置。已冲突的组合允许逐项清空或修改，不阻止编辑其他组合。退出时丢弃迟到的歌词窗口创建与快捷键同步请求。关闭歌词功能或切回联动时注销不适用的绑定，重新启用时自动尝试恢复。
- **多显示器与混合 DPI 规则**：
  - 合法支持多显示器负坐标（如副屏在主屏左侧/上方）。
  - 保存所属显示器标识（Windows `MONITORINFOEXW.szDevice`）+ 相对工作区的逻辑坐标；窗口尺寸、系统 DPI（100%/125%/150%/200%）与用户缩放比例分别管理。
  - 语音悬浮窗首次启动时紧贴主屏工作区左边缘（左间距 0），按初始窗口高度垂直居中。定位后保存内容锚点，后续沿用已保存的位置。
  - 启动、显示器拓扑变更、内容尺寸变化、缩放调整或拖拽提交时均**校验完整窗口矩形**是否可见（非仅检查左上角）：局部越过当前所属显示器边缘时优先钳位贴回该显示器工作区内并持久化，目标显示器拔出/不可用或无法容纳时自动回退至主屏安全位置 `(24, 24)` 并持久化；跨不同 DPI 显示器拖动时依据 `(baseLogicalSize, userScale, newDpi)` 重新计算物理尺寸，消除累乘漂移。
  - 运行态事件 `overlay://state` 定向推送至 `main` 与 `overlay-voice`。`VoiceOverlayRuntimeState.workAreaLogicalHeight` 表示所属显示器工作区逻辑高度，供动态条方向判定。前端按 §4.1 完成透明样式、事件注册和语音快照恢复后调用 `overlay_ready`。`set_voice_overlay_locked`、`set_voice_overlay_visible`、`reset_voice_overlay_position`、`recover_voice_overlay_topmost` 仅限 `main` 调用。`overlay_ready` 与 `set_voice_overlay_content_size` 仅限 `overlay-voice` 调用。`get_overlay_state` 与只允许锁定的 `lock_voice_overlay` 允许两窗口调用。
  - `set_voice_overlay_content_size` 的 `topOffsetLogical` 默认 `30px`，对应两态固定控制栏槽位。动态条向上时，两态共用 `76px`，其中末尾 `30px` 为控制栏及间距。定位时以保存的 `logicalY` 换算至物理坐标，再扣除按用户缩放与 DPI 换算的 `topOffsetLogical`，并受工作区约束。拖拽提交先约束完整窗口，再把同一物理偏移加回窗口顶部，按工作区原点和 DPI 逆换算后保存 `logicalY`。配置同步与重置位置也按锚点计算，临时偏移不写入配置。

#### v1.1 多服几何与第二层原生兜底

- CSS 逻辑坐标从窗口左上开始，宿主使用 `8px` 外层内边距。向上动态条时 `topOffsetLogical = 76px`，首个标头 `y = 84px`、首个成员 `y = 104px`；关闭动态条或向下展开时分别为 `30px`、`38px`、`58px`。标头 `18px`、标头到成员 `2px` 与 `6px` 组距均只计入内容高度。Win32 编辑框及锁定按钮仍使用共同控制栏坐标。
- 窗口未钳位时，在目标工作区相对顶部的未缩放 CSS 坐标系中，以 `P` 表示配置保存的 `logicalY` 换算值（DPI 逻辑坐标除以用户缩放）、`A = P + 8px` 表示单服首行或多服首标头的视觉锚点，`T = 8px + topOffsetLogical` 表示窗口顶部到该锚点的距离。`windowTop = A - T = P - topOffsetLogical`。沿用 v1.0 保存及拖拽语义，升级不迁移位置。原生按现有两项分别换算并取整，工作区原点加上 `logicalY * dpi / 96` 的物理值，再减 `topOffsetLogical * userScale * dpi / 96` 的物理值，最后钳位。拖拽逆运算加回同一已取整偏移，再按 DPI 换算保存；`8px` 只存在于前端内容几何。
- 前端根据 §5.2 预算提交窗口逻辑尺寸与目标显示器、工作区/DPI、缩放、方向所对应的布局世代。Rust 用最新工作区校验完整物理矩形、`900px` 逻辑高硬上限与最小有效布局。拒绝过期世代。旧布局仍可在原屏完整放下时做同屏钳位；工作区变化使旧布局也无法容纳时，临时隐藏并在原屏按新预算重算。禁止直接裁剪 WebView 或因当前请求尺寸过大回退主屏。
- 仅原屏消失或确认原屏甚至放不下最小有效布局时才回退主屏。最小有效布局是同一用户缩放下的编辑槽、边距、最高优先级组标头及一个 `26px` 行，极端态省略摘要、角标及动态条。主屏重新执行两层预算，仍无法容纳时暂不显示，等待工作区或设置变化。自动回退与钳位是运行态放置，用户拖拽提交才写入位置。

### 4.3 语音机器人歌词悬浮窗（v1.1 模块 B）
- v1.0 在 `OverlayRegistry` 与 `AppConfig.overlays` 中预留 `lyrics` 节点（位置、显隐、外观等基础结构），但 **v1.0 不创建 `overlay-lyrics` 窗口、不监听任何歌词端口**。
- v1.0 预留的 `overlays.lyrics` 独立保存 `enabled: false`、`visible: false`、逻辑坐标 `(24, 320)`、`monitorId: null`、`bgOpacity: 0.58`、`scale: 1.0` 与 `align: "left"` 作为默认值。透明度与缩放采用语音窗的同一合法范围。
- v1.1 已实现独立 `overlay-lyrics` 窗口，支持启用、显隐、锁定、编辑态拖拽及单行或双行歌词。Rust 主动连接配置的 `teamspeak-music-bot` 服务，使用 API Key 的 REST 模式或 Cookie Session 的 REST/WebSocket 模式，按选定机器人筛选播放与歌词数据。
- API Key 或 Session 凭据由 Windows CurrentUser DPAPI 加密，独立保存在 `%APPDATA%\TeamSpeakOverlay\lyrics_token.dpapi`。设置窗口可管理凭据并读取脱敏状态。歌词窗口只接收歌词展示投影，仅可调用自身的投影读取、就绪、编辑态位置保存和锁定命令。锁定请求始终只能进入锁定态，由后端按联动设置决定作用范围。配置与日志遵循 [歌词接入与权限约束](verification/v1.1/V1.1-ly-t0-lyrics-probe.md)。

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

> 下列 `N` 算法是 v1.0 单服基线，v1.1 单服继续使用该配置。多服先按本节末尾计算有效容量，再调用组内席位选择与稳定行位。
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

#### v1.1 双重人数预算与第一层高度降级（P0-03）

| 用户配置（Schema v2） | 默认 | 范围 |
| :--- | :--- | :--- |
| 单服 `overlays.voice.maxVisibleUsers` | 8 | 3～20 |
| 多服 `maxVisibleUsersPerGroup` | 5 | 2～10 |
| 多服 `maxVisibleServers` | 3 | 2～5 |
| 多服 `maxVisibleUsersTotal` | 12 | 4～20 |

- 配置上限与渲染有效容量分别校验。渲染组数可少于 2、单组容量可到 1、总容量可少于 4。有效容量按组、全局与高度上限取共同可行值，传给席位引擎后禁止把 1 或 2 再钳回 3。固定排布按 §3.2 的入选顺序，正常重算时先每个存活组分配 2 个基础槽，占位组先预扣其保留容量且不分配额外席位；若起始容量已超过人数上限，跳过追加，直接按下述规则降级。否则按展示顺序每轮为存活组追加 1 个至全局预算或组上限。单纯断线或符合条件的宽限期内复连按下文保留已有分配，跳过上述初始分配。分配使用固定槽位，避免成员/发言状态改变其余组的位置。组内沿用发言者优先及稳定行位算法，只允许在本组有效容量内替换，禁止跨组抢位。
- 本段的高度预算覆盖每种动态条方向，方向只随设置、结构或可用几何重新计算。渲染前在目标显示器工作区转换到未缩放 CSS 逻辑单位（物理像素除以 `DPI/96` 与用户缩放）。沿用 §4.2 的 `P`、`A = P + 8px`、`T = 8px + topOffsetLogical`，以 `W` 表示工作区 CSS 高度。要求 `windowTop = A - T = P - topOffsetLogical >= 0`，总高上限为 `min(900px, W, T + W - A)`，等价于 `min(900px, W, W - P + topOffsetLogical)`。若 `A < T`，应改变方向或在 Rust 同屏钳位后重算。固定开销包含上下 `8px` 边距、`topOffsetLogical`、每组 `18px + 2px`、组距 `6px`、按组预留的折叠角标 `20px + 2px`、有额外服务器时的全局摘要 `20px + 2px`，及向下动态条固定保留的 `76px + 4px`。一组 `n` 行开销 `26n + 2(n-1)`。先试向上，顶部不足则试向下；方向与高度计算以固定预留槽位为准。当前锚点无解时在同屏测试最小布局、由 Rust 校验钳位。
- 多服每次计算使用同一集合、配置及几何快照，且人数和高度均须通过，依次 ① 按分配逆序减额外席位，② 由低到高削减保留的基础席位至每组最少 1，③ 由低到高减少展示组数，显示 `+N 个服务器` 全局摘要（由 `overflowServerCount` 加上本地裁掉的合格组数，不计手动隐藏或断线占位），④ 仍不足只留最高优先级组的一行与标头，省略摘要、角标及动态条。第②、③、④步统一且仅使用本次集合提交的 `heightPriorityKeys`，禁止读取实时仲裁排名，即使仅因工作区变化重算也沿用该集合的序列。只要普通布局存在未显示的合格组，即使只触发配置的组数上限，也必须保留摘要预算。每次减组重算固定开销。单服只计算唯一组，无组间高度优先级。严禁改变 `26px` 行高、`18px` 头像尺寸或添加滚动条；仍超高由 §4.2 校验。
- **两级零抖动**。说话、耳语、静音、录音、AFK、麦克风标记、动态条 0↔3 和锁定/编辑切换均保持既有行屏幕坐标。组增删、仲裁换组或显式配置/可用几何变化允许一次确定性结构重排，存活组相对顺序保持。
- **多服断线占位**。已入选组暂时断线立即清成员、发言证据与本组动态，在原槽位发布“重连中”，基于断线时刻保留最多 `2,000ms`。占位计入展示组数上限，以保留的有效容量计入全局人数预算。单纯断线时，前端沿用该次断线前已提交的配额和已渲染布局（含高度降级结果、摘要槽及动态条方向），冻结占位预算和尺寸，保持各组的有效容量、顺序与存活组行位。摘要数字同步扣除被裁掉的断线组，降到零时隐藏文字并保留原摘要槽高度。初次装入集合、无既有渲染布局时按当前集合和几何计算，固定槽按容量预留，不用空成员数推导占位高度。占位不是空位，普通候选不可自动抢占；其他真实空位仍可按剩余预算入选，禁止叠加超出组数上限。
- **占位例外从高到低**。① `viewEpoch` 变化（单/多服、来源模式、Mock 进出），立即清旧视图占位；② 手动来源最后一组断线且同源无合格接替时，立即提交空视图；③ 用户显式隐藏该键，立即移除该组；④ 工作区缩小触发确定性高度降级，按固定 `heightPriorityKeys` 优先裁减占位组（占位低于所有存活组）；⑤ 其余情况正常保留 2s。期限以单调时钟计算，达到断线时刻加 `2,000ms` 即过期。高度裁减仅改变渲染，不把 Arbiter 集合内的占位当作可补位的空位。显式改动组数或人数配置时按新预算一并重算，不超出新上限。
- **复连与到期**。期限内且原槽仍保留时，经 §3.2 唯一确认与该占位同源同服、尚未入选且未隐藏的 Ready 新连接在一次 `collectionRevision` 提交中替换旧键，继承原槽位顺序及当时可见布局的有效容量，成员和水位从新基线静默建立，不触发整屏重排。身份未确认及所有 v1.1 TS3 重连均按普通新连接独立入选，原占位持续至到期或上述更高优先级规则生效。2s 到期时，移除及候选补位（如有）在同一次 `collectionRevision` 提交中原子完成。

### 5.3 进出频道临时动态条（Activity Feed）
- **展开方向**：默认位于成员列表上方。靠近工作区顶部且上方空间不足时向下展开。方向按最大 3 条高度（`76px`）、成员区缩放高度与工作区可用空间判定。向上动态条使用编辑框外的独立透明层，仅在锁定态显示，条目贴底并在单服模式与首个成员胶囊相距 `4px`；多服使用下文首标头规则。向下展开时，动态条与列表底部（有折叠角标时为角标底部）相距 `4px`。同侧 0～3 条的增删与退场保持成员位置不变。
- **内容与限流**：`+ {nickname} 进入频道` / `- {nickname} 离开频道`；默认停留 `4 秒`（可配 `2 ~ 10s` 或关闭），最多同时显示 `3 条`，超额淘汰最早一条（被淘汰旧条立即移除，任意时刻含 160ms 退场条目在内总渲染数严格 `<= 3`）；最后一条自然到期时完整播放退场动画后卸载；重同步/自己切频道或会话切换/暂停时立即清空退场状态且静默不触发。单服和多服在窗口隐藏或动态条关闭期间仍需消费当前就绪会话的事件 ID，重显或重新启用后不得重播历史事件，包括在隐藏期间收到、重显后才匹配到成员增量的动态。

**v1.1 多服聚合**：全局只有一个动态队列和槽位，最多三条（含退场中的条目）。向上条目末端距首个标头 `4px`，向下从全组末端或摘要之后留 `4px`，增删和退场均使用固定预留空间。文案前缀如 `[TS6·主服#1]`。设置页和悬浮窗统一以运行内连接 ID 作为编号，编号与入选子集和显示顺序无关。对同连接、同语音会话、同方向的真实进/出事件，从首事件起开固定 `500ms` 窗口合并计数（如 `[TS6·主服#1] + 5 人进入`）；不跨服合并。同方向单条沿用昵称文案。组同步/断线/被移除/手动隐藏只清本组动态，未显示的分组不产可见动态；真实源在被 Mock 接管期间以及分组隐藏、无画面、关闭动态条或恢复期间均消费事件并推进静默水位，禁止重播。窗口暂停立即清空动态、聚合和退场；前端按连接、入选生命周期、语音会话及基线修订维护单调消费水位。Mock 自身可按当前剧本发动态。安装任意基线时，以其 `sequence` 建立该连接的动态条静默水位，丢弃该水位及以下的迟到动态；`sessionId` 或 `revision` 切换时随新基线重建水位并清本组旧动态。后续动态还须满足 §3.2 的关联增量已应用、顺序和去重规则。

## 6. 设置界面、单实例、系统托盘与模拟预览

### 6.1 单实例、端口冲突与配置一致性

- **界面语言**。Schema v2 的 `system.language` 仅接受 `zh-CN` 和 `en-US`，旧配置缺失时采用简体中文，读取时不重写有效 v2 文件。仅设置窗口通过 `set_system_setting` 提交 `setting: "language"`，原子保存成功后刷新系统状态、托盘和错误文案。与自动检查字段相同，严格拒绝未知字段的旧程序无法读取新增字段，降级前应备份配置。
- **自动检查偏好**。Schema v2 的 `system.autoCheckUpdates` 为布尔值，默认开启。旧配置缺少该字段时按开启读取，读取有效 v2 配置不触发重写。通过 `set_system_setting` 提交 `setting: "autoCheckUpdates"`，与其他系统设置一起原子保存。关闭后仍可手动检查。写入新字段后，严格拒绝未知字段的旧程序无法读取这份配置，降级前应备份并使用兼容的配置。
- **单实例锁**：v1.0 必选 `tauri-plugin-single-instance`，作为 Rust 端**第一个注册的插件**；二次启动时仅唤起已有主窗口，不重复创建托盘/悬浮窗/TCP Server/热键。
- **配置唯一真相源**：
  - 统一路径：`%APPDATA%\TeamSpeakOverlay\`（Rust 与 TS3 插件解析完全一致）。
  - 主配置文件 `config.json`（含 `schemaVersion`、迁移逻辑与损坏时自动备份并恢复默认配置）为唯一真相源；`ts3_bridge.ini` 为派生文件，插件只读。
  - `schemaVersion: 1` 的顶层包含 `dataSource`、`overlays` 与 `system`。两端字段定义见 [Rust 配置模型](../src-tauri/src/config/model.rs) 与 [TypeScript 配置类型](../src/types/config.ts)，默认值以 [共同测试夹具](../src/types/config.defaults.test.json) 校验。
  - `system` 包含 `autoStart`（默认 `false`）、`minimizeToTrayOnClose`（默认 `true`）、`closeBehaviorRemembered`（默认 `false`）、`hotkeyEnabled`（默认 `false`）、`toggleLockHotkey`、`toggleVisibilityHotkey` 和可选的 `toggleLyricsLockHotkey`、`toggleLyricsVisibilityHotkey`。四项默认均未绑定，歌词两项缺失按 `null` 读取，未绑定时省略写入。已有组合不变。旧程序会拒绝含新增字段的配置，降级前请先清空两项歌词绑定。旧版 `schemaVersion: 1` 缺少 `toggleVisibilityHotkey` 或 `closeBehaviorRemembered` 时分别按 `null` 和 `false` 读取，保留已有设置。各组合以 `Ctrl+Alt+Shift+主键` 顺序保存所选修饰键，可逐项清空。保留绑定时可关闭快捷键总开关，应用会注销快捷键。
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

> 自 v1.0 M1-T4 起，由 `OverlayManager` 与 `OverlayRegistry` 管理窗口生命周期。v1.0 创建 `main` 与 `overlay-voice`，v1.1 接入独立的 `overlay-lyrics`（见 §4.3）。语音悬浮窗隐藏创建并默认锁定，前端确认文档透明后调用 `overlay_ready`；锁定且无有效数据时自动隐藏，解锁编辑态显示 4 条静态占位成员并支持无激活拖拽与快捷锁定。
>
> M2-T4 起新增异步 `repair_ts6_pairing` 命令并仅限 `main` 窗口调用（在 `capabilities/main.json`、`build.rs`、`lib.rs` 权限测试与命令内 `window_auth` 鉴权保持一致），单飞防重、等待授权期拒绝重复触发并等待真实清钥回执；`ConfigStore` 持锁维护单调递增 `revision: u64`（`update` / `apply_patch` 写盘成功返回 `(AppConfig, revision)`），`ConfigSyncCoordinator` 按 `last_applied_revision` 串行应用并拒绝并发交错的过期旧版本覆盖新运行态；`update_config` / `patch_config` 依次尝试同步悬浮窗、`SourceCoordinator::apply_data_source_config` 与 `Ts6Runtime::set_port`（不因单项失败跳过后续子系统，聚合全部错误返回）。

#### v1.1 配置 Schema v2（P1-06）

`schemaVersion: 2` 保留 v1 顶层 `dataSource`、`overlays`、`system` 和原有节点，仅为模块 A 增加必需的 `overlays.voice.multiServer`。该节点包含四项字段，新增整份配置、共享默认夹具及迁移使用同一默认值。

```json
{
  "enabled": false,
  "maxVisibleServers": 3,
  "maxVisibleUsersPerGroup": 5,
  "maxVisibleUsersTotal": 12
}
```

- 显式按版本解码：缺版本或 0 先按 v1 旧规则补齐；规范 v1 先用 v1 类型解析和校验，再完整复制原配置，附加默认 `multiServer`，将 `schemaVersion` 置 2，校验 v2 后原子提交。保留位置 `x/y/monitorId`、显隐、两项热键和系统选择、外观、单服上限、来源模式及端口等全部原值。运行时锁定仍遵循重启强制锁定。迁移写入失败保留原文件并报错。重新加载有效 v2 不重复迁移。损坏备份策略与未来版本保护分开处理。
- 读取先检查版本，当前程序不认识更高版本则返回 `FutureVersion` 并保留原始字节。回退 v1.0 读取 v2 时同样走该保护，所有写入口在错误状态拒绝写入（含退出与自动保存），禁止重建默认配置、创建损坏备份或重派生 INI 覆盖运行数据。回退发布验证对比原始文件字节，升级状态下重新启动 v1.1 可继续读取。
- `main` 的 `patch_config` 扩展为 `overlays.voice.multiServer` 下四个字段的部分提交，严格拒绝未知字段、错误类型和越界数值，按 §5.2 上限校验，保持原事务和窗口鉴权。隐藏状态当前只保存在运行内存，Schema v2 无持久隐藏字段。密钥与派生 INI 格式沿用既有安全契约。

### 6.2 设置界面与系统托盘

- **即时切换语言**。设置窗口按系统状态刷新四页、开发者工具、提示及弹窗。通过同源 `BroadcastChannel` 发布语言标识，后打开的悬浮窗主动请求当前语言。悬浮窗无权读取系统配置。切换不重连客户端，不改写服务器名、昵称、真实歌词及发布原文。原生窗口标题、托盘菜单、来源、工具提示按当前语言刷新，命令错误在脱敏后按语言映射，未知中文错误在英文界面按类别提供提示。
- **正式版检查**。仅 `main` 可以调用 `check_for_updates()` 和 `open_release_page({ version })`。系统设置加载完成且允许自动检查后延迟 15 秒检查一次，保存设置时暂停计时。先手动检查则本次运行不再自动检查。请求进行中不重复发起，自动失败静默，手动失败区分连接失败、访问受限和发布信息不完整。
- 后端只读取本项目的公开 GitHub Releases，按[路线图 §3.1](./ROADMAP_V1.1_V1.2.md#31-模块-d应用内更新检查github-releases)筛选，按主、次、修订号取最高正式版并与应用构建版本比较。每页 50 条，最多 10 页，每页最多 2 MiB。分页限时 12 秒，单次请求限时 6 秒，未取得完整列表时不宣称已是最新版本。
- 无正式版时返回 `null`，否则返回 `latestVersion`（不带 v）、`updateAvailable`、`notes`、`installerSha256` 和 `pluginSha256`。仅有新版时读取对应标签下的 `SHA256SUMS.txt`（最多 32 KiB），按目标文件名和安装程序版本匹配。缺失、重复或格式异常的摘要返回 `null`，不阻止查看版本。校验值供用户自行核对。打开发布页只接受三段数字版本，由后端拼接固定项目的 `/releases/tag/vX.Y.Z`，不自动下载或安装。

- **v1.1 来源摘要与连接管理**。暂停的客户端卡片显示「已暂停」及原因，隐藏运行状态、端口编辑与重新配对，抑制该来源的错误提示。设置页活动摘要及托盘提示从 §3.1 的 `activeSources` 生成，混合显示「TS6 + TS3」，单源显示「TS6」「TS3」或「Mock 预览」，空数组时设置页「当前使用」显示「未连接」，托盘仍显示「无活动来源」。各真实源卡按数组包含关系区分正在展示或后台就绪，并显示 Ready 连接数及独立的同步状态；手动未就绪时提示正在等待选定来源，仅剩占位时悬浮窗显示“重连中”。托盘编辑态维持琥珀，锁定态有活动来源为绿、无活动来源为灰。TS3 卡的「连接详情」分别显示插件版本 `pluginVersion` 与实际线协议 `bridgeProtocolVersion`，已认证 v1 每次运行最多提示一次升级。连接与数据源页用 §3.1 的 `main` 专用 IPC 列出所有在线连接、未入选与已隐藏状态及仍有效的占位。逐项提供「隐藏／取消隐藏」；键失效时刷新清单并报告操作失败，标记仅在本次运行有效。
- **错误与提醒**：操作失败、提交校验错误和需要处理的系统或数据源警告使用居中的 Fluent Dark 模态框，支持「知道了」、Esc 和遮罩关闭。操作成功后在设置窗口右下角显示浮层，不占用内容区高度。新消息替换旧消息并重新计时，显示 2.5 秒后淡出。
- **设置页模块**：连接与数据源（TS6 状态与配对、TS3 状态/端口/插件安装指引）、语音悬浮窗（显隐/锁定/屏幕位置示意/重置到主屏左上角、最大显示人数、成员进出提示、外观与对齐）、歌词悬浮窗（v1.1 歌词启用、显隐、锁定、实时位置预览与主屏底部重置、机器人连接、凭据管理和外观设置）、通用与系统（开机自启、关闭最小化到托盘、默认禁用的快捷键录制、结构化分级轮转日志与一键打开目录、开发者选项、关于）。开发者选项默认关闭，由设置窗口在本机保存偏好。开启后侧栏「调试工具」分组显示「开发者与调试」页，提供 Mock 预览及语音、歌词两个悬浮窗的位置诊断。仅主设置窗口读取系统显示器列表，结合语音窗口物理矩形展示所在屏幕与大致方位。布局页在语音窗口解锁且就绪时监听该窗口的 Tauri 移动事件，每帧仅绘制最新物理位置，松手后以防抖提交的状态为准，不改变锚点存储、拖动及回退规则。关闭开发者选项时先停止活动模拟并恢复真实数据源，停止失败则保留入口。
- **项目链接与关于**：侧栏 GitHub 图标打开项目主页。「通用与系统」的「关于」展示当前构建版本、作者、项目主页和问题反馈。仅设置窗口 `main` 可调用 `open_project_link`，参数 `target` 仅接受 `repository` 和 `issues`。Rust 将其映射至 https://github.com/yhxglsa2016/Teamspeak-Overlay 及其 `/issues` 页面，由系统默认浏览器打开。禁止前端传入网址或路径。打开失败时提示检查默认浏览器。
- **侧栏快捷控制**：启用歌词后，可在任意设置页显示或隐藏歌词悬浮窗，不改变歌词功能启用状态、连接或位置锁定。联动模式由语音拖动开关统一控制两个窗口，独立模式分别控制。歌词拖动开关与歌词设置页共用窗口实时锁定状态，未就绪时禁用，隐藏期间也可切换锁定，窗口保持隐藏。
- **歌词位置与锁定**：主窗口的 `get_lyrics_status` 和 `lyrics-status-changed` 返回用户选择的显隐状态 `userVisible`（与播放状态无关），在歌词窗口可用时附带可选 `location`（`ready/locked/physicalX/physicalY/width/height/dpi/dragMoves/displayChanges`），不传歌词正文。解锁时复用语音预览逻辑，单独监听 `overlay-lyrics` 的移动事件。重置恢复主屏工作区底部居中。主窗口调用 `set_lyrics_overlay_locked` 时，联动模式同步控制语音与歌词，独立模式仅操作歌词。联动时从任一窗口点击锁定都同时锁定两个窗口。独立时只锁定发起操作的窗口。切入联动以当前语音锁定状态为准，切入独立保留各自状态，重启均强制锁定。启用状态与锁定方式逐次保存，保存成功后再切换控制范围。
- **Mock 模拟预览**：通过统一 `VoiceStateStore` 分发快照、增量与动态事件，支持**可重复的固定测试剧本** `s01`（12 人频道快速轮流插话）、`s02`（12 人频道 10 人同时发言与满席优先发言者插话）、`s03`（人数在 `N` 与 `N+1` 之间反复进出，`N` 取当前配置 `overlays.voice.maxVisibleUsers` 并钳位至 `3..=20`，`N = 8` 保持经典行为，同一 `(script, N)` 重复执行完全确定，成员命名池扩至 22 人）与 `showcase`（综合状态演示），支持显式 `seed` 的确定性随机模拟（自动生成种子限制在 JavaScript 安全整数 `1..=9007199254740991` 内，界面展示的种子可原样复现），以及手动快捷控制（加载 5 人/12 人预设、第 11 人插话开关、10 人同时发言含优先发言者、耳语切换、成员进出频道、闭麦、闭耳、硬件禁用、Away、录音、优先发言者开关与重置）。固定 12 人手动动作会校验标准成员 ID 集合（`mock:1:1001`～`mock:1:1012`）是否完整，任一缺失时先原子切回标准 12 人预设再执行，避免半途 `UnknownMember` 与部分状态污染。开启、切换、关闭或重置 Mock 时均先递增单调 `task_generation` 并终止旧模拟任务再触发会话重置，旧任务不得向新会话泄漏增量或动态事件；剧本/随机后台线程自然退出回调前严格校验 `task_generation` 仍匹配当前任务才清除运行中标记并向 `main` 定向推送 `mock://state` 事件刷新 Mock 面板，避免切换预设或退出时的过期回调竞态。Mock 控制命令 `get_mock_state`、`start_mock_preset`、`run_mock_script`（可选 `maxVisibleUsers`，缺省读取后端当前配置 `N`）、`start_mock_random`、`trigger_mock_action`、`stop_mock` 仅允许 `main` 窗口调用。
- **系统托盘**：左键/双击唤起设置页；右键菜单按显示、拖动、常用命令分组。勾选表示已开启显示偏好或允许拖动。启用歌词后增加歌词显隐项，联动时共同控制拖动，独立时分别控制。常用命令为「恢复置顶」「打开设置」「退出程序」。`src-tauri/src/tray/` 在单实例插件之后创建唯一系统托盘，图标按「编辑态琥珀 > 已连入绿 > 未连接灰」切换，并通过 `OverlayManager` / `VoiceStateStore` 与设置页共享运行状态。
- **启动与退出**：Windows 登录自启时在托盘启动，手动启动时打开设置页。主窗口收到关闭请求时，如未记住关闭习惯，先阻止关闭并向 `main` 发送 `system://close-prompt`，由设置窗口询问「最小化到托盘」或「退出软件」。勾选记住时，先原子保存行为及 `closeBehaviorRemembered = true`，再执行所选动作。未勾选只执行当次动作。主动切换通用与系统中的关闭到托盘开关也记住选择。最小化到托盘保留悬浮窗和数据源，退出软件与托盘「退出程序」共用同一清理流程。只执行一次清理，先释放热键，再向 `main` 发送 `system://prepare-exit`，最多等待 1.2 秒接收 `submit_exit_config({ patch })` 交接的未发防抖补丁。主窗口先排空已提交的补丁队列。随后停止 TS3 Bridge 监听、仲裁到期计时器、TS6 与 Mock，冲刷待保存拖拽坐标，将交接的配置补丁原子写盘后退出进程。
- **v1.0 M2-T4 设置页接线**：「连接概览」成功读取连接列表且列表为空时，提供「前往客户端设置」入口，切换到同页的「客户端设置」标签。读取中或读取失败时不显示该入口。「连接与数据源」页实时展示当前使用的客户端、TS6 九态认证徽章、中文授权状态、服务器加入和频道同步状态、脱敏 `lastError`（如有）与逐态中文引导。授权拒绝和协议不兼容以模态框提示。未暂停的客户端卡片始终提供「连接详情」入口。弹窗展示 TS6 授权、服务器、频道同步或 TS3 插件版本、协议、监听端口，以及对应客户端的已同步连接数、同步进度和脱敏的最近错误（如有）。卡片保留状态徽章和简短引导。未连接/连接中提示在 TS6 `Settings → Remote Apps` 启用本地连接；`AwaitingApproval` 提示前往 TS6 客户端弹窗点击允许并禁用「重新配对」按钮（附等待授权确认提示，防止重复弹窗）；`Rejected` 醒目提示授权被拒绝或密钥已撤销且已停止自动重试，提供「重新配对」按钮并附 TS6 端 `Settings → Remote Apps` 撤销旧授权指引；`Incompatible` 展示协议不兼容与脱敏诊断信息；`Ready` 且 `ts6.ready === true` 时结合 `activeSource` 区分文案（`ts6` 提示已实时驱动语音悬浮窗、`mock` 提示已就绪当前由 Mock 模拟预览接管、其余提示后台已就绪当前未作为活动数据源）；重新配对成功提示“已重新请求配对，请在 TS6 弹窗中确认授权”，失败展示后端真实中文错误。
- **v1.0 M3-T7 设置页接线**：TS3 状态卡区分监听等待、已连接鉴权中、已认证等待入服、频道同步中、就绪和监听异常，显示当前监听端口、鉴权成功的插件版本及中文提示。TS6 与 TS3 分别保存端口。TS3 保存失败后恢复当前端口，并展示后端中文错误。「打开插件目录」调用仅限 `main` 的 `open_ts3_plugin_directory`，命令仅打开包含安装包的固定资源或开发目录，设置卡提供 `package_inst.exe` 手动安装指引。
- **M4-T2 设置页接线**：「通用与系统」页新增诊断日志卡片，展示实际日志目录、当前日志级别、单文件 `5 MB` 最多保留 `5` 个文件的轮转策略与全级别自动脱敏说明，并说明默认 `INFO` 仅记录昵称、服务器地址与 UID 的长度摘要。「打开日志目录」按钮调用仅限 `main` 的 `open_logs_directory`（目录不存在时自动创建），失败时弹窗展示后端真实中文错误；诊断信息通过仅限 `main` 的 `get_diagnostics_info` 读取，不可用时回退展示默认规范值。

---

## 7. Monorepo 目录结构与固定工具链

- **前端包管理器**：固定 **`pnpm`**（统一 `pnpm-lock.yaml` 与构建脚本）。
- **安装包格式**：Tauri v2 生成适用于 Windows 10/11 x64 的双语 NSIS 安装程序，默认仅为当前用户安装。交互式安装和覆盖升级均允许选择简体中文或 English，已有安装语言用于预选，否则按系统语言匹配，未匹配时回退到简体中文。卸载向导沿用已保存的安装语言。安装器语言与应用内 `system.language` 偏好独立。安装器检测 WebView2 Runtime，缺失时联网下载微软引导程序并显示安装界面（`downloadBootstrapper`，`silent: false`）。主程序与 NSIS 的安装、卸载图标使用同一个应用 ICO。托盘沿用专用图标及其连接、编辑状态变体。普通卸载仅清理指向当前安装实例的自启项，并在明确选择删除应用数据后移除 `%APPDATA%\TeamSpeakOverlay`。覆盖升级保留自启项和用户数据。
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

Release 验收通过 `scripts/perf/measure-release.ps1` 采样。CPU 以各进程累计 CPU 时间增量除以有效墙钟采样时长和逻辑处理器数，空闲与 20 人交替场景使用主进程及其关联 WebView2 树合计值。内存分别记录工作集和私有字节，句柄按进程组合计。进程更替或读取缺口须带入结论；汇总按计划采样间隔检查覆盖率与最大相邻时间戳缺口，缺口超限、覆盖不足或 WebView2 缺失时明确标记 `incomplete`，WebView2 缺失时其工作集、私有字节和句柄趋势也标记 `incomplete`。合成压测在 `ts3_bridge.ini` 出现后于有界 `5` 秒内轮询确认目标 `PID` 真正持有 Bridge 监听端口后再启动负载。长稳报告提供每小时斜率与各时段中位数，验收时结合全程原始序列复核。运行方式及实测记录见 [M4 性能验收](verification/v1.0/M4-performance.md)。

显式设置 `TS_OVERLAY_PERF_FILE` 为尚不存在的绝对路径时，TS3 才记录性能样本。计时从包含完整帧末尾的 TCP 读取开始，覆盖解码、增量更新、仲裁与 Store 发布。分片快照另以完整发送至 Bridge 心跳回包的往返测量覆盖所有分片。发言首帧探针随集合增量分发，单服及多服各组仅在由静音开始的成员进入可见席位、完成 React 提交后采样，于首次 `requestAnimationFrame` 后的任务回报。Active20 采样没有有效首帧时汇总失败。突发中合并、未提交或不可见事件单独计数。P50、P95、P99 使用最近秩，自动结果仍需用实机画面复核。CSV 仅包含时间、当前测试连接的帧序号、固定事件类别和成员计数。采样回报命令仅授予 `overlay-voice`，禁止写入凭据与成员标识。默认运行时不创建采样文件、采样数据或帧回调。120 人合成压测保留正式统计窗口内全部突发轮次（不再截断前 `1,000` 轮），汇总输出标注总轮次、预热轮次、正式轮次与是否截断。旧报告可用声明的轮次或初版 Large120 报告每轮 64 条增量推算总轮次。已记录或保留的轮次低于总数时，标记统计已截断且不完整。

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

1. **多服务器同屏上下展示悬浮窗（TS6 & TS3，v1.1 模块 A）**。阶段任务与验收见路线图 §2.4。冻结目标见本文 §2、§3、§4.2、§5.2～§5.3 与 §6.1，实施与门禁见工程规范 §5.2。
2. **独立歌词悬浮窗（v1.1 模块 B，已实现）**。窗口、机器人连接、凭据存储与命令权限见 §4.3，设置入口见 §6.2。
3. **其他 v1.1+ 迭代项**
   - 真实 TeamSpeak 用户头像本地缓存（允许 TS3 宿主下载，Overlay 仅读本地缓存、2 MiB/魔数校验、GIF 静态首帧、复用 `ChannelMember.avatarHash` / `avatarUrl` 预留字段，18px 零抖动替换首字母头像）。
   - v1.2：GitHub Releases 正式版更新检查（自动与手动均排除 RC 等预发布版本）、简中/英双语 i18n 与跨平台评估。
   - 后续版本（未排期）：纯 JSON 主题预设导入/导出。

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
| 2026-12-19 | MS-T03。§2、§3.1～3.4、§4.2、§5.2～5.3、§6.1、§9 冻结 v1.1 模块 A。明确 v1 兼容、批次清单及移除屏障、麦克风证据、集合回放和回包防倒退、人数与同屏高度预算、动态条及 Schema v2 无损迁移。 |
| 2026-12-19 | MS-T03 GA 一轮修订。§2、§3.1～§3.2 与 §6.2 冻结多来源状态、连接管理、同服边界和动态水位；§3.4.3 补全 Bridge v2 局部/全量恢复、失败批次提示和超限增量；§4.2、§5.2～§5.3 统一保存坐标、断线占位及高度降级。 |
| 2026-12-19 | §3.4.3 补齐 Bridge v2 本地头像可选字段及生命周期、v1 麦克风证据与批次覆盖后的局部恢复重试下界。 |
| 2026-12-19 | v1.1 总终审批次 2。§1、§2、§4.3、§6.1～§6.2、§9 同步已实现的独立歌词窗口、DPAPI 凭据和最小权限；§5.3 同步多服动态消费与连接编号；§8 记录集合首帧采样门禁。 |
| 2026-12-20 | DEF-004。§3.3 记录缺少订阅完成事件时的 TS6 晚加入就绪判据、成员补齐及进出动态边界。 |
| 2026-12-20 | DEF-003 修复同步。§3.3 补充 TS6 每连接/每成员已确认耳语锁存：仅 `status === 1` 且 `isWhisper === true` 建立耳语，普通连续发言/停止后普通重启不继承耳语，普通事件不覆盖已确认耳语且不反推耳语；停止、切频道及 `Ready` 离开/断线/重连/快照重建清除，真正缺失停止帧时锁存保持至下一有效停止或边界（不凭超时推测），前端 `250ms` 停止缓冲保持耳语视觉态。 |
| 2026-12-20 | DEF-003。§3.4.2 补充 TS3 普通发言停止与仍在接收的耳语交叠时的投影规则。 |
| 2026-12-20 | DEF-003 实机复验。§3.4.2 补记普通停止时仍为真的宿主发言标志，以及显式耳语停止的优先级。 |
| 2026-12-20 | DEF-005。§3.4.3 和 §9 同步 TS3 SDK 可下载头像，Overlay 仅读取经校验的本地文件。 |
| 2026-12-20 | §3.3 补充 TS6 服务器头像更新、本地匹配与回退规则。 |
| 2026-12-20 | §3.4.3 补充 TS3 本人短路径、全员标准路径、属性通知和同名换图重读。 |
| 2026-12-20 | §3.4.2～3.4.3 明确 TS3 重入回调隔离和连续换图校验。§5.2～5.3 明确断线摘要计数与隐藏时动态消费。 |
| 2026-12-21 | §6.2 将 Mock 模拟迁入可选的开发者与调试页。 |
| 2026-12-21 | §6.2 语音悬浮窗显示屏幕与方位，位置参数移至开发者页。 |
| 2026-12-21 | §6.2 增加语音窗口拖动预览，保留 300ms 防抖保存。 |
| 2026-12-21 | §6.2 增加歌词位置预览和联动开关，补充主窗口可选位置字段。 |
| 2026-12-21 | §6.2 成功反馈改为自动消失的浮层。 |
| 2026-12-21 | §6.2 补充无在线连接时的页内跳转。 |
| 2026-12-21 | §6.2 将设置侧栏入口名称统一为「歌词悬浮窗」。 |
| 2026-12-21 | §6.2 在开发者页补充歌词窗口位置诊断。 |
| 2026-12-21 | §6.2 更新客户端设置入口和「当前使用」状态文案。 |
| 2026-12-21 | §4.2、§6.2 同步锁定菜单与连接状态文案，授权和频道同步分开说明。 |
| 2026-12-21 | §3.2、§6.2 明确手动来源的连接暂停、恢复和状态提示。 |
| 2026-12-21 | §6.2 增加侧栏歌词显示与独立拖动控制，明确隐藏时的操作范围。 |
| 2026-12-21 | §4.2、§4.3、§6.1～6.2 统一双向锁定、独立显隐、快捷键配置与托盘菜单。 |
| 2026-12-21 | §3.2、§4.2、§5.3、§6.2 明确来源恢复、快捷键冲突与退出处理、延迟动态和歌词锁定切换规则。 |
| 2026-12-21 | §6.2 新增项目主页、反馈入口与设置窗口权限边界。 |
| 2026-12-21 | §9 更新 v1.2 范围，主题延期，更新检查仅面向正式版。 |
| 2026-12-21 | §6.1、§6.2 记录自动检查偏好、正式版筛选、命令权限与校验值展示。 |
| 2026-12-21 | §6.2 简化托盘菜单，分组显示并统一勾选含义。 |
| 2026-12-21 | §6.1～6.2 补充语言偏好、即时切换与托盘四字文案。 |
| 2026-12-22 | §6.2 将 TS6 和 TS3 的连接信息与最近错误集中到详情弹窗，简化重连指引。 |
| 2026-12-22 | 语音悬浮窗初始位置改为主屏工作区左侧贴边居中。 |
| 2026-12-22 | §7 补充 NSIS 双语选择、升级与卸载语言规则。 |
| 2026-12-22 | 同步验证记录的版本目录链接。 |
