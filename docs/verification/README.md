# 验证记录

[文档首页](../README.md) · [工程门禁](../DEV_STANDARDS.md) · [测试样本](../fixtures/README.md)

**查整体验收进度**请先看 [v1.1 候选发布验收清单](V1.1-acceptance-checklist.md)。报告中的勾选项、待复核项、哈希和环境均对应各自的候选版本。自动化结果和实机结论请分开核对。

## v1.1 · 多服务器、头像与歌词

| 主题 | 验证记录 |
| --- | --- |
| 发布与复审 | [验收清单](V1.1-acceptance-checklist.md) · [2026-12-20 项目复审](v1.1/V1.1-project-audit-2026-12-20.md) |
| 阶段门禁 | [GB · 阶段 B](v1.1/V1.1-gb-stage-b.md) · [GC · 阶段 C](v1.1/V1.1-gc-stage-c.md) · [GD · 阶段 D](v1.1/V1.1-gd-stage-d.md) |
| 多服接入 | [MS-T01 · TS6 协议探针](v1.1/V1.1-ms-t01-ts6.md) · [MS-T02 · TS3 多连接探针](v1.1/V1.1-ms-t02-ts3.md) · [MS-T05 · 连接存储](v1.1/V1.1-ms-t05-store.md) |
| 多服显示 | [MS-T12 · 集合同步](v1.1/V1.1-ms-t12-collection-sync.md) · [MS-T13 · 分组、席位与动态条](v1.1/V1.1-ms-t13-multi-server.md) · [MS-T14 · 窗口高度与混合 DPI](v1.1/V1.1-ms-t14-native-geometry.md) |
| 头像 | [AV-T0 · 客户端缓存](v1.1/V1.1-av-t0-avatar-probe.md) · [AV-T1 · 解码与回退](v1.1/V1.1-av-t1-avatar.md) |
| 歌词 | [LY-T0 · 协议探针](v1.1/V1.1-ly-t0-lyrics-probe.md) · [LY-T1 · 适配器](v1.1/V1.1-ly-t1-adapter.md) · [LY-T2 · 悬浮窗](v1.1/V1.1-ly-t2-overlay.md) |

## v1.0 · 初始里程碑

| 阶段 | 验证记录 |
| --- | --- |
| M0 技术验证 | [Windows 透明窗口](v1.0/M0-windows.md) · [TS6 Remote Apps](v1.0/M0-ts6.md) · [TS3 API 26](v1.0/M0-ts3.md) |
| M1 工程与交互 | [G1 交接验收](v1.0/M1-g1.md) |
| M2、M3 客户端接入 | [TS6 端到端联调](v1.0/M2-ts6.md) · [TS3 自动化验证](v1.0/M3-ts3.md) |
| M4 打包与性能 | [NSIS 安装包](v1.0/M4-packaging.md) · [性能采样与长稳](v1.0/M4-performance.md) |

## 归档约定

报告按对应版本放入 `v主版本.次版本/`，保留原任务编号和文件名。新增报告时在上表对应主题补充入口。跨版本引用请用相对链接。v1.1 验收清单保留在当前目录，方便继续使用原有入口。

## 变更记录 (Changelog)

- 2026-12-22 按版本整理 23 份报告，按主题索引全部 24 份验证文档。
