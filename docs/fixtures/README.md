# 协议测试样本

[文档首页](../README.md) · [验证记录](../verification/README.md) · [工程规范](../DEV_STANDARDS.md)

| 样本 | 使用场景 | 数据来源 |
| --- | --- | --- |
| [TS6 Remote Apps](ts6/README.md) | 授权、入服、成员状态与事件回放 | `smoke/` 为合成样本，`capture/` 为实机脱敏转录 |
| [TS6 多服务器](ts6/v1.1-probe/README.md) | 连接标识、前后台事件与多服协议验证 | 按样本标记区分合成与实机证据 |
| [TS3 Bridge](bridge/README.md) | Rust 与 C++ 共用的认证、消息、分帧和版本兼容测试 | 确定性合成向量 |
| [歌词服务](lyrics/README.md) | 适配器、播放状态和传输异常回放 | 离线合成数据 |

## 校验 TS6 样本

在仓库根目录执行以下命令。

```powershell
node scripts/m0/verify-ts6-fixtures.mjs
node scripts/v1.1/verify-ts6-multiserver.mjs
```

样本路径由脚本和跨端测试引用。保留现有目录层级，按各目录说明添加脱敏数据。请勿提交原始协议帧、真实凭据或可识别用户的信息。

## 变更记录 (Changelog)

- 2026-12-22 补充各协议样本的用途、来源与校验入口。
