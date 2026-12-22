# TS6 Remote Apps 脱敏样本

`smoke/` 下的 JSON 和 NDJSON 为 **synthetic/smoke** 离线门禁冒烟样本；实机脱敏样本统一归档在 `capture/` 目录下，按 T601～T604 或组合场景命名，并在验证记录中关联文件与事件序号。

| 路径 | 内容 |
| --- | --- |
| `smoke/already-joined.json` | 人工构造的已有连接初始快照 |
| `smoke/join-later.ndjson` | 人工构造的空连接认证与后入服事件 |
| `capture/t601-t604-join-later-and-dual-server.ndjson` | TS6 6.0.0 新版白名单实机样本：覆盖 T601 后入服（`status 1→4` 与 `info.clientId`）、T604 双服务器并发与 Tab 切换、T602 重连快照（`connections[].status === 4`） |
| `capture/t602-already-joined-and-deny.ndjson` | TS6 6.0.0 拒绝授权 `close(1006)` 与已在服 `auth` 快照实机样本 |
| `capture/t602-full-states-and-recording.ndjson` | TS6 6.0.0 完整 9 步状态流（含 `isRecording`、`talkStatusChanged`、`inputMuted`/`outputMuted`/`away`）实机样本 |

NDJSON 首行为元数据，后续每行一条按 `seq` 排序的记录。JSON 使用相同的 `header` 和 `records`。元数据包含 `schemaVersion`、`source` 和 `clientVersion`。以序号重放 `receive.frame`，使用 `open`、`close` 和 `marker` 追踪连接与操作边界。序号和 ID 别名仅在同一文件内可比。字段脱敏范围、采集和复核步骤见 [M0-ts6.md](../../verification/v1.0/M0-ts6.md)。

在仓库根目录运行 `node scripts/m0/verify-ts6-fixtures.mjs`。门禁递归检查本目录中的样本，并分别报告 synthetic/smoke 与 capture 数量。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-18 | 建立 TS6 脱敏样本目录约定与离线冒烟样本。 |
| 2026-12-18 | 将 3 份 TS6 6.0.0 实机脱敏样本统一归档至 `capture/` 并同步目录索引。 |
| 2026-12-18 | 替换为新版白名单实机样本 `capture/t601-t604-join-later-and-dual-server.ndjson`（覆盖 T601/T602/T604）。 |
| 2026-12-22 | 同步验证记录的版本目录链接。 |
