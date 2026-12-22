# M2-T4 TS6 端到端接入、设置页与真实语音联调 —— 验证记录

- **验收日期**：2026-12-18
- **验收分支**：`dev`（最终基线提交 `39c9fe4`，累计合入 `M2-T1~M2-T4`、G2 终审修复批次 1~3 与双服实机切换修复）
- **验收范围**：M2 完整端到端闭环（代码集成、两轮只读终审 16/16 闭环、194 项 Rust 单测 + 132 项前端单测、实机 TS6 联调与 G2 放行）
- **自动化与复审结论**：**PASS（一轮 Codex `gpt-6.3-astra` 终审检出 1 P0 + 7 P1 + 8 P2 全部闭环；二轮 `Gemini 4 Neon High` 只读复审 `PASS`）**
- **人工实机验收结论**：**G2 PASS（用户已于 2026-12-18 完成真实 TS6 6.0.0 实机联调并确认 G2 通过）**

---

## 1. 自动化门禁结果（本地执行）

| 检查项 | 命令 | 结果 |
| :--- | :--- | :---: |
| 前端依赖锁定 | `pnpm install --frozen-lockfile` | PASS |
| 前端类型检查 | `pnpm typecheck` | PASS |
| 前端单元测试 | `pnpm test` | PASS（13 文件 / 132 项） |
| 前端生产构建 | `pnpm build` | PASS |
| Rust 格式化校验 | `cargo fmt --check` | PASS |
| Rust 静态检查 | `cargo clippy --all-targets -- -D warnings` | PASS |
| Rust 单元与集成测试 | `cargo test` | PASS（194 项，含双服自身切频道/激活麦/发言切换回归） |
| M0 TS6 样本回归 | `node scripts/m0/verify-ts6-fixtures.mjs` | PASS（脱敏器自测 + 5 份样本） |
| 桌面客户端构建 | `pnpm exec tauri build --no-bundle` | PASS（生成 `teamspeak-overlay.exe`） |

---

## 2. 后端端到端自动化测试证据（本地 `127.0.0.1:0` 回环 WS 替身，零外部依赖）

| 用例 / 覆盖项 | 测试函数（`sources::ts6::runtime::tests` / `sources::coordinator::tests`） | 验证要点 | 结果 |
| :--- | :--- | :--- | :---: |
| `T601` | `t601_late_join_syncs_staged_events_into_ready_and_drives_store` | 适配器先启动；`auth` 空连接后持续处于 `Synchronizing`；`connectStatusChanged 1→4`、`channels`、`clientMoved`、`channelsSubscribed` 分阶段同步进入 `Ready`；随后 `talkStatusChanged` 增量写入 `VoiceStateStore` | PASS |
| `T602` | `t602_existing_server_auth_snapshot_becomes_ready_immediately` | `auth` 初始快照（`status=4`）经会话直接进入 `Ready`，成员/频道属性写入 `VoiceStateStore` | PASS |
| `T603` | `t603_abnormal_close_rejects_without_retry_and_repair_pairs_again` | 首次配对 `AwaitingApproval` 收到异常断连（无 close 帧）进入 `Rejected` 且 220ms 内不重试、无新连接；调用 `repair()` 清旧密钥重连，新 `apiKey` 写入 DPAPI 并恢复 `Ready` | PASS |
| `T604` | `t604_dual_server_switch_and_client_id_reuse_stay_isolated` | 双服务器连接切换（`connectionId 1 ↔ 2`）各自递增 `session_id`；相同 `clientId 10/11` 在不同连接下以 `ts6:<conn>:<id>` 隔离；非当前连接增量不污染当前快照 | PASS |
| `A01` | `a01_mock_and_ts6_switch_repeatedly_without_stale_state_or_activity` | TS6 就绪后反复开启/停止 Mock（3 轮）；Mock 期间 TS6 属性变化被仲裁器拦截不写入 Store；停止 Mock 后立即恢复 TS6 最新快照与全新 `session_id`，无旧成员、无虚假进出动态 | PASS |
| `Mock 重启会话` | `coordinator_mock_activation_is_fresh_and_deactivation_restores_ts6` | Mock 重启分配全新会话；停用后向 TS6 派发 `MockDisabled` 重同步请求 | PASS |
| 配置模式动态切换 | `config_mode_switch_clears_without_fallback_and_restores_on_ts6_or_auto` | 手动 `ts3` 立即清空快照且等待后不回退到就绪 TS6；切回 `auto` / `ts6` 立即以新会话静默重同步 TS6，无虚假动态 | PASS |
| `ts6Port` 动态切换 | `ts6_port_change_restarts_adapter_on_new_loopback_port` | 运行中切换端口 A→B→A，旧连接收敛，新端口中认证快照就绪并建立新 `session_id` | PASS |
| 优雅关闭 | `graceful_shutdown_joining_runtime_and_stopping_mock_releases_tasks` | 停止 TS6 运行时等待后台认证/传输任务退出、WebSocket 连接关闭；随后停止 Mock，Store 清空且无残留运行状态 | PASS |
| 命令权限 | `commands::ts6::tests::repair_ts6_pairing_is_main_window_only`；`tests::command_capabilities_are_scoped_to_the_intended_windows` | `repair_ts6_pairing` 仅 `main` 窗口可用，`overlay-voice` 与非法 label 返回 `WindowAccessDenied`；`capabilities/main.json`、`build.rs`、`lib.rs` 权限列表一致且 `overlay-voice` 不包含该权限 | PASS |
| G2 批次 1（`P0-01`/`P1-01`/`P1-04`/`P2-02~04`） | `saturated_queue_shutdown_repair_and_set_port_never_deadlock`、`hanging_tcp_handshake_shutdown_exits_within_bound`、`mock_random_thread_and_ts6_shutdown_together_without_deadlock`、`p101_*`、`p204_*`、`logging::tests::*`、`security::tests::*` | 饱和队列关闭无死锁、有界关闭超时、单调 `connection_gen` 帧隔离、`last_error` 与全量下游帧脱敏、`tungstenite` 日志上限 `WARN`、DPAPI RAII 易失清零与 4 MiB 帧上限 | PASS |
| G2 批次 2（`P1-02`/`P1-03`/`P2-01` 解析侧） | `sources::ts6::protocol::tests::*`、`sources::ts6::session::tests::*` | 路径 A 显式区分 `Known/Redacted/Missing/Unknown`、保持 `connections[]` 原始顺序、非法 `connections` 产生 `IncompatiblePayload` 标记、自身切频道清除过期发言不伪造 `last_talk_ended_at_ms`、他人离服清除客户端缓存 | PASS |
| G2 批次 3（`P1-05` 重新配对与 `Rejected` 切端口） | `p105_repair_during_awaiting_approval_is_rejected_without_second_auth_request`、`p105_concurrent_repair_is_single_flight`、`p105_repair_returns_error_when_key_store_clear_fails_and_never_reconnects`、`p105_set_port_while_rejected_preserves_rejected_until_explicit_repair` | `AwaitingApproval` 拒重不重弹授权、并发 `repair` 单飞、`store.clear()` 失败返回真实中文错误且不继续重连、`Rejected` 切端口保持 `Rejected` 直到显式 `repair` | PASS |
| G2 批次 3（`P1-06` 配置版本顺序与端口一致） | `commands::config::tests::p106_*`、`sources::coordinator::tests::p106_*`、`sources::ts6::runtime::tests::p106_*` | `ConfigStore` 单调 `revision` + `ConfigSyncCoordinator` 拒绝旧版本覆盖、子系统同步失败不短路并聚合报错、原子 `apply_data_source_config`、`Ts6Runtime` 停机后 `set_port` 持续返回 `Err` 不短路 `Ok` | PASS |
| G2 批次 3（`P1-07` 非活动源抢占与到期重算） | `sources::arbiter::tests::p107_*`、`sources::coordinator::tests::p107_*`、`sources::ts6::runtime::tests::p107_*` | 双源 Ready 下非活动 TS6 自身发言（`talkStatusChanged`/`clientPropertiesUpdated`/初始快照）立即抢占 TS3、`ready=false` 清除 `last_self_talk_ms`、`next_recompute_deadline_ms` + `ArbiterDeadlineTimer` 精确到期切换并干净停止 | PASS |
| G2 批次 3（`P2-01` 运行时接线 + `P2-07` Mock 代号校验） | `p201_auth_ok_with_invalid_connections_promotes_runtime_to_incompatible_without_retry`、`sources::mock::tests::p207_stale_task_generation_completion_is_ignored_on_switch_and_stop` | `status.code==0` 非法 `connections` 推进认证态至 `Incompatible` 并停止重试；Mock `task_generation` 拦截切预设/停机后的过期结束回调 | PASS |
| 双服务器实机切换修复（`39c9fe4`） | `sources::ts6::protocol::tests::dual_ready_servers_switch_on_self_channel_move_mic_activation_or_self_talk_only` | 双服同时 `Ready` 时，自身切频道/激活麦克风/开口发言自动切回该服并静默重置，后台他人事件绝不抢占 | PASS |
| 既有回归 | `sources::mock::tests::*`、`sources::ts6::protocol::tests::*`、`sources::ts6::auth::tests::*`、`sources::arbiter::tests::*` 等 | Mock 确定性剧本、9 态认证、协议样本回放、仲裁边界与既有前端测试全部持续通过 | PASS |

---

## 3. 前端自动化测试证据（`src/components/settings/settingsModel.test.ts`）

| 覆盖项 | 验证要点 | 结果 |
| :--- | :--- | :---: |
| TS6 九态徽章与引导 | 枚举 `disconnected / connecting / authenticating / awaiting_approval / authenticated / synchronizing / ready / rejected / incompatible` 全部九态，校验中文徽章、色调与逐态引导文案（含 `Settings → Remote Apps`、弹窗点击「允许」、协议不兼容等提示） | PASS |
| 重新配对按钮状态 | 常规态启用「重新配对」；`AwaitingApproval` 禁用并明确提示等待 TS6 客户端授权确认；`Rejected` 展示撤销旧授权指引；忙碌态显示「配对中…」并禁用；加载中禁用 | PASS |
| 活动数据源与 `ts6.ready` 文案区分（`P2-06`） | `none / ts6 / ts3 / mock` 活动源说明及 `ts6.ready === true` 时按 `activeSource` 区分「已实时驱动语音悬浮窗」「已就绪（当前由 Mock 模拟预览接管）」「后台已就绪（当前未作为活动数据源）」 | PASS |

---

## 4. 密钥与隐私边界核查（自动化与代码审查）

- `config.json` 模型与补丁白名单不含任何密钥字段；`apiKey` 不进前端状态、IPC 返回值或托盘状态。
- 认证成功帧在转发给协议会话前移除 `apiKey`；运行时日志仅记录状态机迁移与密钥是否更新布尔值，不输出明文密钥。
- DPAPI 往返与密钥保留/清除由既有 `security::tests`、`sources::ts6::auth::tests` 与新增 `T603` 回环测试持续覆盖。

---

## 5. 真实 TS6 客户端实机验收结果（2026-12-18）

用户于 Windows 11 实机运行 Release 产物 `src-tauri/target/release/teamspeak-overlay.exe` 联调 **TeamSpeak 6 (`6.0.0`)**，并在双服务器并发实测中定位并闭环了“双服同时在线时在服务器 1 切换频道不自动切回显示”的问题（提交 `39c9fe4`），同时实测确认 TS6 6.0.0 纯点击左侧服务器 Tab 不下发任何 Remote Apps WebSocket 帧（仅切视图），最终确认 **G2 通过**：

| 用例 / 检查项 | 实机验证结论 | 状态 |
| :--- | :--- | :---: |
| `T601` | 先启动 Overlay，TS6 后连入服务器，经分阶段事件同步自动展示成员列表 | PASS |
| `T602` | TS6 已在服务器频道时启动 Overlay，正确解析 `auth` 初始快照展示成员 | PASS |
| `T603` | 拒绝授权/撤销密钥与重新配对链路正常，不反复弹窗 | PASS |
| `T604` | 双服务器同时在线实测：连入新服自动切换，自身在原服切频道/激活麦/发言自动切回且无串服（ID 复用同步由确定性合成夹具覆盖） | PASS |
| `A01` | TS6 与 Mock 反复切换及模式切换无状态残留与虚假动态 | PASS |
| 语音与属性实时表现 | 真实语音、闭麦/闭耳/Away/录音与频道进出驱动悬浮窗正常 | PASS |
| 断线恢复与设置页交互 | 九态徽章、配对引导、端口与优雅退出符合规范 | PASS |
| `W01` / `W02` | 窗口置顶、无激活与穿透交互无回归 | PASS |

---

## 6. 结论

- **M2-T1～M2-T4 全部完成，G2 自动化门禁（132 前端单测 + 194 Rust 单测 + 5/5 M0 样本 + Release 构建）、两轮只读终审（16/16 全闭环）与用户真实 TS6 实机联调均已 PASS。**
- **G2 正式放行**，具备进入 **M3（TS3 Native Plugin 与可信 TCP Bridge）** 的全部前置条件。

---

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 初版 M2-T4 端到端集成与自动化验证记录。 |
| 2026-12-18 | G2 修复批次 3 收口同步：补充 G2 终审全部修复批次（`P0-01`、`P1-01~P1-07`、`P2-01~P2-08`）回归证据与最新自动化测试统计（前端 13 文件 / 132 项、Rust 193 项、M0 样本 5 份）。 |
| 2026-12-18 | G2 实机复测与正式放行归档：补录二轮复审 `PASS`、双服务器并发实机切换修复（`39c9fe4`，Rust 单测 194 项）及用户确认 G2 通过结论。 |
| 2026-12-22 | 移入 v1.0 验证目录，保留原验证结论。 |
