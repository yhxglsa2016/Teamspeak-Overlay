# M0-T2 TS6 Remote Apps 采样记录

2026-12-18 已在 Windows 11 x64 本机 **TeamSpeak 6 (`6.0.0`)** 上完成全部实机 Remote Apps（`127.0.0.1:5899`）采样，使用新版白名单重采并归档 3 份脱敏真实样本至 `docs/fixtures/ts6/capture/`（`t601-t604-join-later-and-dual-server.ndjson`、`t602-already-joined-and-deny.ndjson`、`t602-full-states-and-recording.ndjson`），`node scripts/m0/verify-ts6-fixtures.mjs` 全部 PASS。

## 实机验收结论与关键协议实锤（TS6 6.0.0）

| 用例 / 项目 | 结论 | 实测确认的真实行为与字段 |
| :--- | :--- | :--- |
| **T601 后入服初始化** | **PASS** | 新版白名单实机样本（`t601-t604-join-later-and-dual-server.ndjson`）完整记录：未入服 `auth` 返回 `connections: []`、`currentConnectionId: 0`；入服依次推送 `connectStatusChanged`（`status: 1→2→3→4`，其中 `status: 2/3/4` 通过 `info.clientId` 下发自身 ID）→ `serverPropertiesUpdated` → `channels` → `clientMoved`（频道 ID 为十进制字符串，成员早于订阅完成到达）→ `channelsSubscribed` → `clientSelfPropertyUpdated` → `clientPropertiesUpdated`。 |
| **T602 已在服快照** | **PASS** | `auth`（如 `seq 174`）直接返回 `connections: [{ id, clientId, status: 4, channelInfos, clientInfos, properties }]`，`clientInfos` 元素字段为 `channelId`、`id`、`properties`。**关键发现**：用户停留在 TS6 设置页时 `currentConnectionId` 可能为 `0`，M2 须回退选择 `connections` 中首个 `status === 4` 的活跃连接。 |
| **T603 授权与重连** | **PASS** | 首次配对拒绝时，TS6 6.0.0 直接以 `close(code: 1006)` 断开 WS（无 JSON 错误帧）；允许返回 `status.code === 0` 与 `apiKey`；断线后携已有 `apiKey` 静默重连（`seq 172→174`）无弹窗通过。 |
| **T604 双服务器并发与 Tab 切换** | **PASS（ID 复用转 M2-T2 夹具）** | 样本 `t601-t604-join-later-and-dual-server.ndjson` 实采双服务器同时在线（`connectionId: 1` 含 3 名成员，`connectionId: 8` 含 12 名成员）并完成 A→B→A 切换与 B 断开（`status: 0`）：两连接各自独立推送携带 `connectionId` 的事件，均遵循 `channels → clientMoved → channelsSubscribed` 顺序；切换 Tab 未观察到 `currentConnectionIdChanged` 独立事件，M2 须以 `connectionId` 严格隔离会话。**ID 复用说明**：查证官方 TS3 API 26 SDK `public_definitions.h`（L18～22），TS3/TS6 共用服务端协议，`clientID` 为按连接作用域分配的 `uint16_t`（`anyID`）且同服强制 `TS3_MIN_SECONDS_CLIENTID_REUSE = 300s`，因此跨服/重连 ID 复用碰撞已由用户拍板交由 M2-T2 确定性夹具与 M2-T4 联调覆盖。 |
| **状态字段映射** | **PASS** | `talkStatusChanged` 为 `{ clientId, connectionId, isWhisper: false, status: 1\|0 }`；`clientSelfPropertyUpdated` 省略 `clientId`，发送 `{ connectionId, flag, newValue, oldValue }`；`clientPropertiesUpdated.properties` 实锤全部布尔字段：`away`（`true`/`false`）、`flagTalking`、`inputDeactivated`、`inputHardware`（`true`=启用）、`inputMuted`（`true`/`false`）、`isPrioritySpeaker`、`isRecording`（`true`/`false`）、`outputHardware`（`true`=启用）、`outputMuted`（`true`/`false`）。受单人无管理员测试环境限制，双人入站耳语（`isWhisper: true`）与管理员授予 `isPrioritySpeaker: true` 显式延至 M2-T4 联调复核（字段名与布尔类型已在快照中确认）。 |
| **官方 `identifier` 约束** | **PASS（已同步 PRD）** | 官方要求 `identifier` 仅允许 `a-z` 与 `.`；已同步至 `docs/PRD.md` §3.3，并已用合规标识 `io.github.yhxglsa.teamspeakoverlay.capture` 与简体中文简介完成实机授权验证。 |

## 采集与离线校验

需要 Node.js 22+。在 TS6 的 Settings → Remote Apps 启用本地连接。仓库根目录运行以下命令，将示例版本替换为 About 页面显示的版本，且每轮使用新的输出文件。

```powershell
$ts6Sample = Join-Path $env:TEMP 'm0-ts6-t601.ndjson'
node scripts/m0/capture-ts6.mjs --client-version 6.0.0-beta3 --out $ts6Sample
node scripts/m0/verify-ts6-fixtures.mjs $ts6Sample
node scripts/m0/verify-ts6-fixtures.mjs
```

自定义端口时加 `--port <端口>`。采样器仅连接 `127.0.0.1`，使用独立项目标识 `io.github.yhxglsa.teamspeakoverlay.capture`。握手依据公开的 `auth` 格式构造，每次 WebSocket 建立后发送一次。以实际 TS6 授权提示及回复确认兼容性。 [TeamSpeak 官方 Remote Apps 公告](https://community.teamspeak.com/t/teamspeak-5-0-0-beta54-x/22988)

- 输入 `m` 并回车记录操作标记，序号可写入验证记录。用 `d` 断开，等待终端显示关闭后按 Enter 手动重连。输入 `q` 完成采集。
- 新进程发起一次无密钥认证。授权成功下发的密钥仅在本次进程内存中使用，手动重连沿用已有密钥。成功响应省略新密钥时仍沿用旧值。拒绝或撤销后采样器等待人工操作。重新配对时结束旧进程，在 TS6 撤销旧授权后以新文件启动。
- 先离线校验临时文件。记录目标版本、用例、操作对应序号、实际事件及差异，再将校验通过的脱敏文件归档到 [样本目录](../../fixtures/ts6/README.md)。`source: capture` 来自采样器，现场操作与证据仍需人工核对。已观察到的契约差异应先同步到 PRD §3.3 及受影响段落，再提交依赖该差异的实现。

## 脱敏与可回放范围

- 密钥、完整 UID、昵称、名称和错误文本等使用 `[REDACTED]`，敏感字段中的嵌套内容整体替换。仅白名单事件名、协议字段及受限状态值可原样保留。未知属性名改为对象内的 `unknownFieldN`，未知标量统一遮盖或保留原有 `null`，未知事件名也遮盖。遇到影响映射的未知事件或字段时，先根据公开资料核对固定名称并补充白名单，再重采。
- 已知协议 ID 根据第一次出现的顺序替换为文件内一致的小整数别名，保留数值和十进制字符串的区别、零值以及同一 ID 在不同连接中的重复。64 位整数字面量按原始十进制解析后再分配别名。原 ID 与别名的映射只存在于内存。
- 先脱敏再写入，采样日志只输出固定诊断与标记序号。无效、非文本、超大或无法安全处理的帧以 `invalid` 记一条。复核未知字段、截断或缺失的关键事件，必要时重采。离线门禁检查记录次序、认证请求与回复外层结构、ID 别名及脱敏规则，并报告样本来源分类。保留采样器生成的 JSON 表示，允许调整字段之间的空白。重复键会导致校验失败。

## T601～T604 实机采集清单

| 用例 | 操作 | 回填证据 |
| --- | --- | --- |
| T601 后入服 | TS6 启动并启用 Remote Apps，保持未入服。启动采样并授权，标记后加入服务器、进入频道、再换频道。 | `auth` 回复中连接状态，从入服到自身 ID、当前连接、频道和成员齐备的事件顺序，成员加入、移动和离开事件。 |
| T602 已在服 | TS6 先进入有其他测试成员的频道，再启动采样。配对成功后逐项触发下表状态并恢复，每次用 `m` 标记。 | `auth` 是否直接提供 `connections`、`currentConnectionId`、`clientInfos`、`channelInfos`。记录本端与远端成员的快照、增量及恢复值。 |
| T603 授权与重连 | 新进程拒绝首轮授权并留出观察时间。手动重新配对并同意。在同一进程用 `d` 和 Enter 重连验证已有密钥。退出 TS6，待连接关闭后重启 TS6 再按 Enter。随后撤销授权并用旧密钥再次手动认证。 | 标记拒绝、首次成功、已有密钥、客户端退出与重连、撤销和重新配对的序号。记录状态码、密钥字段存在性、每次认证的 `authMode` 及客户端提示次数。 |
| T604 Tab 与 ID 复用 | 同时加入两个测试服务器，标记 A→B→A 切换。保持两个连接存活，分别触发成员事件。找出不同连接中的相同 Client ID，或反复离服、入服直到观察到 ID 重用。 | 记录切换产生的实际事件或未发事件区间，当前连接指针和成员事件的连接归属。用同一文件的 ID 别名及断开、重新入服的序号验证复用。未触发复用时记为待补。 |

### 待确认的字段映射

以下均为 PRD 假设或公开资料中的候选。逐项记录报文类型、字段路径、类型、置位与恢复值、快照缺失和增量缺失语义。设备状态须核对极性。 [公开 Remote Apps 类型参考](https://github.com/DerTyp7/react-teamspeak-remote-app-api#types)

| 操作 | 候选字段或判定点 |
| --- | --- |
| 普通发言开始及停止 | `talkStatus`、`flagTalking`，记录枚举值及触发事件 |
| 同频道与跨频道耳语开始及停止 | `talkStatus`、耳语标记，核对频道外发送者的 ID 和当前频道成员快照 |
| 麦克风静音、扬声器静音及恢复 | `inputMuted` / `input_muted`、`outputMuted` / `output_muted` |
| 禁用并恢复输入设备 | `inputHardware`、`inputDeactivated`、`inputHardwareDisabled` |
| 切换 Away | `away`，检查显式关闭与属性省略 |
| 开启及停止录音 | `isRecording`，检查显式关闭与属性省略 |
| 打开及关闭优先发言者 | `prioritySpeaker` / `isPrioritySpeaker`，在有权限的测试频道验证 |
| 自身属性更新、成员加入及离开 | `clientSelfPropertyUpdated` 是否省略 `clientId`，连接快照及增量的自身 ID 与频道成员字段 |

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-18 | 记录采样入口、脱敏规则及 T601～T604 实机待验证清单。 |
| 2026-12-18 | 完成 TS6 6.0.0 实机采样（T601/T602/T603 PASS），归档 2 份脱敏真实样本并补充 `payload.status` 与 `clientSelfPropertyUpdated` 白名单。 |
| 2026-12-18 | 补采完整 9 步状态流（`t602-full-states-and-recording.ndjson`），实锤 `isRecording`、`inputMuted`、`outputMuted`、`away`、`talkStatusChanged(1/0)` 与频道切换。 |
| 2026-12-18 | 按 G0 终审修正 T601 事件顺序为 `channels → clientMoved → channelsSubscribed`，更新合规 `APP_ID` 与 `capture/` 路径，标记 T601 待新版白名单重采。 |
| 2026-12-18 | 使用新版白名单与合规 `APP_ID` 重采 `t601-t604-join-later-and-dual-server.ndjson`，完整覆盖 T601（`status 1→4` 与 `info.clientId`）、T602（`connections[].status === 4`）与 T604 双服务器并发切换。 |
| 2026-12-18 | 补充官方 SDK `TS3_MIN_SECONDS_CLIENTID_REUSE = 300s` 佐证并修正正文合规 `APP_ID` 引用，经用户确认完成 M0-T2 与 G0 放行。 |
| 2026-12-22 | 移入 v1.0 验证目录，保留原验证结论。 |
