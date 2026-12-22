# 歌词协议回放夹具

全部为确定性合成数据，按上游 [TSMusicBot v1.18.0 固定提交](https://github.com/ZHANGTIANYAO1/teamspeak-music-bot/tree/eef123c415b992b5c378bd5dfa8c61f828b646c5) 的结构构造。示例图片地址使用保留后缀 `.invalid`。夹具不需要网络、机器人或凭据。协议证据见 [LY-T0 探针报告](../../verification/v1.1/V1.1-ly-t0-lyrics-probe.md)。

| 文件 | 测试用途 |
| --- | --- |
| [playback-replay.json](playback-replay.json) | WS 初始快照、REST 状态确认和补锚、双语、单语、纯音乐、暂停、切歌、其他实例更新、空闲、机器人断开、连接 EOF、重连快照和策略关闭。 |
| [transport-cases.json](transport-cases.json) | 独立用例。REST 鉴权错误、权限拒绝、实例缺失、WS 握手拒绝、API Key 路径成功负载、无同步时间的歌词。 |

顶层 `version`、`botId`、`events` / `cases` 及条目的 `atMs`、`kind`、`name`、HTTP 方法、路径和状态属于测试驱动。仅将 `wsText.body` 序列化为 WS 文本帧，仅将 `http.body` 作为 REST JSON 正文。 `wsUpgradeRejected` 表示 HTTP 握手失败且正文为空，`wsEof` 表示无关闭帧的传输结束，`wsClose` 的码与原因属于关闭帧。测试输入无需模拟或记录请求鉴权头。时间是相对假单调时钟，自 0 ms 起由测试驱动推进。

| 回放检查点 | 预期 |
| --- | --- |
| 20–50 ms | 选定 A，REST 确认后装载歌词。见到歌词前保持隐藏。 |
| 80 ms、2320 ms | 分别命中第 1、2 行及其翻译。20 ms 的锚点为 1.22 s。 |
| 3020 ms | REST 将进度纠正至 3.8 s，实际播放时长上限为 30 s。 |
| 3600 ms | A 的暂停事件立即隐藏。 |
| 5200–5250 ms | 切歌即清除旧行。用同曲新状态构造 REST 确认；5250 ms 装载单语歌词。 |
| 5700 ms | B 的更新不改变 A 的行、进度或连接状态。 |
| 8000–8050 ms | 切到纯音乐，歌词空数组保持隐藏。 |
| 10000–12000 ms | 空闲、机器人断开和 WS EOF 均隐藏，EOF 启动重连。 |
| 13000–14000 ms | 重连只建立新一代状态，重新确认 REST 权限后才能显示。策略关闭进入需重连或重新授权状态。 |

回放关注协议输入和状态转换。针对 WS 触发的 REST 补查，可在 Mock 路由中将同一事件的 `status` 作为裸 REST 状态正文返回；异步过期、退避和时钟边界由测试用可控完成顺序和假时钟验证。 `transport-cases.json` 中成功案例应按名称组合，错误案例独立运行。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-19 | 新增 LY-T0 合成协议夹具、回放规则和检查点。 |
| 2026-12-22 | 同步验证记录的版本目录链接。 |
