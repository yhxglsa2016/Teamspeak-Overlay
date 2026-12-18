# TS6 Remote Apps 脱敏样本

当前 `smoke/` 下的 JSON 和 NDJSON 均为 **synthetic/smoke**，用于校验门禁，**待实机抓包替换**。样本中的事件顺序、字段、值和结构均为校验输入。经核对的实机样本统一归档到 `capture/`，按 T601～T604 或组合场景命名，并在验证记录中关联文件与事件序号。

| 路径 | 内容 |
| --- | --- |
| `smoke/already-joined.json` | 人工构造的已有连接初始快照 |
| `smoke/join-later.ndjson` | 人工构造的空连接认证与后入服事件 |
| `capture/` | 实机脱敏归档位置，待采集 |

NDJSON 首行为元数据，后续每行一条按 `seq` 排序的记录。JSON 使用相同的 `header` 和 `records`。元数据包含 `schemaVersion`、`source` 和 `clientVersion`。以序号重放 `receive.frame`，使用 `open`、`close` 和 `marker` 追踪连接与操作边界。序号和 ID 别名仅在同一文件内可比。字段脱敏范围、采集和复核步骤见 [M0-ts6.md](../../verification/M0-ts6.md)。

在仓库根目录运行 `node scripts/m0/verify-ts6-fixtures.mjs`。门禁递归检查本目录中的样本，并分别报告 synthetic/smoke 与 capture 数量。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-18 | 建立 TS6 脱敏样本目录约定与离线冒烟样本。 |
