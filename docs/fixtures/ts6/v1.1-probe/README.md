# TS6 v1.1 多服务器探针脱敏样本

本目录用于归档 `MS-T01`（TS6 多服实机协议探针）采集并离线校验通过的脱敏转录样本。目录内仅允许存放经 `scripts/v1.1/probe-ts6-multiserver.mjs` 或离线合成、且通过 `node scripts/m0/verify-ts6-fixtures.mjs` 与 `node scripts/v1.1/verify-ts6-multiserver.mjs` 双门禁的文件。

| 路径 | 内容 |
| --- | --- |
| `synthetic-multiserver-probe.ndjson` | 离线合成多服样本（`source: synthetic/smoke`）：双服并发 `auth` 快照、非当前连接发言/耳语/成员属性变化、自身输入硬件与静音切换、`uniqueIdentifier` 字段位。 |

## 格式与脱敏约束

- 沿用 `docs/fixtures/ts6/capture/` 的 NDJSON 转录格式：首行 `{schemaVersion:1, source, clientVersion}`，后续每行一条按 `seq` 递增的 `open/send/receive/close/error/invalid/marker` 记录。
- 脱敏复用 `scripts/m0/ts6-redact.mjs` 的白名单与 ID 别名规则：`apiKey`、完整 UID（`uniqueIdentifier`）、昵称、服务器/频道名、IP/地址与错误文本统一替换为 `[REDACTED]`；未知属性与未知事件名同样遮盖。
- 原始 ID 仅以文件内别名出现；`source: capture` 的 `clientVersion` 须符合 TS6 版本格式。严禁归档明文密钥、真实 UID、IP、服务器地址或用户隐私数据。
- 字段统计摘要由 `scripts/v1.1/probe-ts6-multiserver.mjs` 输出至标准输出（可选 `--summary` 写入临时 JSON），其中仅包含字段名计数、布尔一致性与连接别名，不包含任何原始值；摘要文件不入库。

## 离线校验

```powershell
node scripts/m0/verify-ts6-fixtures.mjs
node scripts/v1.1/verify-ts6-multiserver.mjs
node scripts/v1.1/verify-ts6-multiserver.mjs docs/fixtures/ts6/capture/t601-t604-join-later-and-dual-server.ndjson
```

实机双服采集步骤、操作标记与验收清单见 [V1.1-ms-t01-ts6.md](../../../verification/v1.1/V1.1-ms-t01-ts6.md)。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-19 | 初始化 v1.1 多服探针样本目录约定与合成双服脱敏样本。 |
| 2026-12-22 | 同步验证记录的版本目录链接。 |
