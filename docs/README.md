# TeamSpeak Overlay 文档

[项目首页](../README.md) · [English](../README.en.md) · [常见问题](FAQ.md) · [版本更新](../CHANGELOG.md) · [验证记录](verification/README.md)

## 从任务出发

| 我想做什么 | 从这里开始 |
| --- | --- |
| 安装、连接 TS6 或 TS3 | [快速开始](../README.md#快速开始) · [客户端兼容性](../README.md#客户端兼容性) |
| 排查不显示、授权失败或重置设置 | [常见问题](FAQ.md) · [安全问题报告](../SECURITY.md) |
| 了解已经发布的功能 | [正式版更新记录](../CHANGELOG.md) |
| 查看开发进度和后续计划 | [任务看板](TASKS.md#11-当前执行看板) · [v1.1 与 v1.2 路线图](ROADMAP_V1.1_V1.2.md) |
| 在本地构建或提交修改 | [贡献指南](../CONTRIBUTING.md) · [构建命令](../README.md#本地开发与构建) · [协作约定](../AGENTS.md) |
| 复查某项测试或实机结果 | [按版本和主题找报告](verification/README.md) · [协议样本与离线校验](fixtures/README.md) |

## 设计与开发规范

| 文档 | 负责的内容 |
| --- | --- |
| [产品与技术规格](PRD.md) | §3 数据源协议，§4 窗口框架与歌词，§5 语音席位，§6 设置与托盘，§7 安装包，§8～9 性能与验收 |
| [界面规范](UI_SPEC.md) | 设计变量、语音胶囊尺寸、设置页交互与歌词显示 |
| [工程规范](DEV_STANDARDS.md) | 工具链、跨端契约、日志脱敏、分阶段检查命令和提交约定 |
| [里程碑与任务清单](TASKS.md) | M0～M4 任务依赖、各阶段完成条件和验收追踪 |
| [视觉原型](prototype.html) · [展示图片](images/) | 原型用于对照布局和动效，业务行为以产品规格为准。图片供中英文首页共用。 |

路线图用于查计划，验证记录对应当时的提交和测试环境。判断某个版本的交付范围时，请同时核对该版本的发布说明。

## v1.1.0 宣传海报

四张海报均为 2560 × 1440 PNG。点击下方标题查看原图。

[正式发布](images/posters/01-Release.png) · [游戏零注入](images/posters/02-Zero-Injection.png) · [语音悬浮窗](images/posters/03-Voice-Overlay.png) · [同步歌词窗](images/posters/04-Lyrics-Overlay.png)

第二张的游戏画面取自 Valve 在 [Steam](https://store.steampowered.com/app/730/CounterStrike_2/) 发布的《Counter-Strike 2》预告片，游戏素材版权归原权利人所有。第四张展示的歌词功能适配 [ZHANGTIANYAO1/teamspeak-music-bot](https://github.com/ZHANGTIANYAO1/teamspeak-music-bot)。

## 变更记录 (Changelog)

- 2026-12-22 按使用、开发、规划与验证任务整理文档入口。
- 2026-12-22 增加 v1.1.0 宣传海报入口和素材来源。
