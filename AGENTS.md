# AGENTS.md — TeamSpeak Overlay 协作与执行总纲

> 本文件面向所有参与本项目开发与审阅的 Coding Agent（Codex 等）。**请勿在本文件内重复或偏离下游规范，所有详细设计、协议、UI 参数与门禁命令均以引用文档为唯一真相源（Single Source of Truth）。**

---

## 1. 必读文档路由（Source of Truth）

开始任何设计、编码或重构任务前，按任务类型先读取对应权威文档：

| 文档 / 资源 | 职责与权威范围 |
| :--- | :--- |
| [docs/PRD.md](./docs/PRD.md) | **产品与技术总书**：系统架构、统一领域模型、TS6 Remote Apps 协议、TS3 插件与可信 TCP Bridge 协议、多悬浮窗框架、动态席位算法、里程碑（M0~M4）与验收用例矩阵。 |
| [docs/UI_SPEC.md](./docs/UI_SPEC.md) | **UI 设计规范**：Design Tokens、FPS 独立胶囊尺寸红线（`26px` 行高 / `18px` 头像 / 右侧最多 2 图标）、Windows 11 Fluent Dark 设置界面规范。 |
| [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) | **工程开发规范**：工具链锁定（`pnpm` / Rust / MSVC x64 `/MT`）、三端编码红线、日志脱敏、累积式里程碑门禁与 Git 规范。 |
| [docs/TASKS.md](./docs/TASKS.md) | **MVP 里程碑与原子任务清单**：`M0~M4` 共 28 个原子任务、依赖拓扑、单任务 DoD、5 组阶段交接门禁（`G0~G4`）、19 项验收追踪矩阵与当前执行看板。 |
| [docs/prototype.html](./docs/prototype.html) | **交互视觉参考**：仅作视觉比例、动效与配色对照；**所有业务逻辑、席位算法与状态字段一律以 `docs/PRD.md` 为准**。 |
| `assets/icons/raw/` | **视觉原稿**：主图标（`app-icon.jpg`）、托盘图标（`tray-icon.jpg`）与 5 个状态图标参考合图（`status-icons-sheet.jpg`）。 |

---

## 2. 不可违背的核心红线

1. **零反作弊风险红线**：严禁任何游戏进程注入、内存读取、图形 API Hook 或全局输入 Hook（详见 [docs/PRD.md](./docs/PRD.md) §4 与 [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) §3.1）。
2. **密钥与隐私边界**：`config.json` 严禁存明文密钥；TS6 `apiKey` 与 Bridge `tokenDpapi` 严格遵循 DPAPI 契约与全级别日志脱敏（详见 [docs/PRD.md](./docs/PRD.md) §3.4.3 / §6.1 与 [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) §3.1 / §4）。
3. **禁止跳过里程碑**：严格按 `M0 → M1 → M2 → M3 → M4` 顺序推进，未完成 M0 技术验证前不得盲目编写全量业务代码（详见 [docs/PRD.md](./docs/PRD.md) §9）。
4. **UI 零抖动红线**：严格遵守 [docs/UI_SPEC.md](./docs/UI_SPEC.md) §3 与 §5 的尺寸、右侧双图标上限与说话状态不改字重约束。
5. **TS3 宿主安全**：C++17 插件严禁异常跨 C ABI、严禁回调阻塞网络、严禁 `detach` 后台线程（详见 [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) §3.3）。

---

## 3. Agent 标准执行工作流

1. **分支纪律**：所有日常开发在 `dev` 分支（或其派生的短期功能分支）进行；未经用户明确指令，禁止直接修改 `main` 分支或执行破坏性 Git 操作（`reset --hard` / `push --force`）。
2. **先核对再动手**：若在实机验证（尤其是 M0 阶段的 TS6 协议抓包或 Windows 窗口行为）中发现与文档假设不符，**先同步修订 `docs/PRD.md` 并向用户说明**，再提交实现代码，严禁私自静默偏离规范。
3. **门禁自检**：完成每个任务或里程碑前，必须执行 [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) §5 中对应阶段的**累积式检查门禁**，并在回复中如实报告命令执行结果与未覆盖项。
4. **保持边界克制**：仅修改与当前任务直接相关的文件；不擅自引入未在 [docs/PRD.md](./docs/PRD.md) 与 [docs/DEV_STANDARDS.md](./docs/DEV_STANDARDS.md) 中约定的重量级依赖或额外包管理器。
5. **提交规范**：遵循 Conventional Commits（`<type>(<scope>): <subject>`），保持单次提交粒度清晰、可回滚。

---

## 4. 文档与代码同步协议（Doc-Code Sync Protocol）

1. **双向同步强制要求**：凡是涉及功能增删、交互逻辑变更、接口字段调整、数据模型改动或状态流转修改，严禁只改代码不改文档，必须在同一次任务中同步更新对应设计文档（纯内部重构、测试补充与工程配置调整除外）。
2. **变更留痕**：更新文档时直接修订现状描述以保持单一事实来源，并在文档底部 `## 变更记录 (Changelog)` 追加日期与简述（若无此章节则于文末新增）。
3. **交付自检**：汇报“修改完成”前，必须显式列出本次同步更新的文档路径及段落；若未触及需求、接口或交互变更，须明确说明“无文档变更及原因”。

---

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 初始化 `AGENTS.md` 并加入文档与代码同步协议（Doc-Code Sync Protocol）。 |
| 2026-12-18 | 在 §1 文档路由表中引入 [docs/TASKS.md](./docs/TASKS.md)（MVP 里程碑与原子任务清单）。 |
