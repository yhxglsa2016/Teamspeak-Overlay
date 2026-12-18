# TeamSpeak Overlay — UI 设计规范书（UI Design Specification）

> **文档版本**：v1.0 Final（已与产品经理/用户通过高保真原型评审锁定）
> **配套文档**：[PRD.md](./PRD.md) · 交互参考原型：[prototype.html](./prototype.html)
> **目标平台**：Windows 10 / 11 (x64) · React 19 + Tailwind CSS v4

---

## 1. 视觉方向总览（已锁定方案）

| 界面模块 | 锁定方案 | 核心设计原则 |
| :--- | :--- | :--- |
| **语音悬浮窗 (`overlay-voice`)** | **独立轻量胶囊条 + `18px` 头像亮环** | 面向 FPS 低视野遮挡；贴合昵称自适应宽度；说话亮环一眼可辨、沉默低干扰暗淡；右侧状态图标锁死最多 2 槽位防撑宽；为 v1.1 真实头像预留同尺寸圆形槽位。 |
| **主设置界面 (`main`)** | **Windows 11 Fluent 风格（Dark Mode）** | 与 Windows 11 系统原生视觉融合；柔和炭灰分层（`#202020` / `#272727` / `#2E2E2E`）；左侧导航 `3px` 主题色激活指示竖条；信息清晰、零冗余装饰。 |

---

## 2. Design Tokens（全局设计变量）

### 2.1 字体栈（Typography）
- **UI 正文**：`"Segoe UI Variable", "Segoe UI", "Microsoft YaHei UI", -apple-system, sans-serif`
- **数字 / 端口 / 代码**：`"Cascadia Code", "Consolas", monospace`（数值统一开启 `font-variant-numeric: tabular-nums` 防止数字变化抖动）

### 2.2 色彩系统（Color Tokens）

| Token | 色值 | 用途 |
| :--- | :--- | :--- |
| `--accent`（用户可配） | 默认 `#22C55E`（翡翠绿） | 说话高亮环、Fluent 导航竖条、激活开关 |
| `--accent-presets` | `#22C55E` / `#38BDF8` / `#A78BFA` / `#FB7185` / `#FACC15` | 设置页内置 5 个精选主题色块 + 自定义 Hex |
| `--whisper` | `#F59E0B`（琥珀色） | 耳语说话头像环与文本微亮 |
| `--danger` | `#F87171` / `#EF4444` | 闭麦、闭耳、正在录音红点、离开频道 `-` 标记 |
| `--success` | `#34D399` | 进入频道 `+` 标记、已连接状态点 |
| `--away` | `#9CA3AF` / `#FBBF24` | 暂离（Away）图标 |
| `--ov-surface` | `rgba(12, 15, 20, var(--ov-bg-alpha))`（默认 alpha `0.58`） | 悬浮窗独立胶囊背景 |
| `--ov-surface-silent` | `rgba(12, 15, 20, calc(var(--ov-bg-alpha) * 0.65))` | 沉默成员胶囊背景（更通透） |
| `--win-base` | `#202020` | 主设置窗口标题栏 & 左侧导航底色 |
| `--win-canvas` | `#272727` | 主设置窗口右侧内容区底色 |
| `--win-card` | `#2E2E2E` | 主设置窗口分组卡片背景 |
| `--win-border` | `rgba(255, 255, 255, 0.06)` | 卡片与分区极细分割线 |
| `--win-text-primary` | `#F9FAFB` | 主标题与高亮文本 |
| `--win-text-secondary` | `#D1D5DB` | 设置项标题与正文 |
| `--win-text-muted` | `#8B93A1` | 辅助说明文字 |

### 2.3 动效规范（Motion）
- **说话状态切换**：`140ms ease`（仅过渡 `color`、`background`、`border-color`、`box-shadow`、`opacity`、`filter`，严禁触发布局重排）。
- **进出频道动态条**：入场 `160ms ease-out`（`translateY(-3px) -> 0` + `opacity 0 -> 1`）；退场 `160ms ease-in` 淡出。
- **遵循 `prefers-reduced-motion`**：减弱动态效果时取消位移动画，仅保留即时状态切换。

---

## 3. 语音悬浮窗（`overlay-voice`）精确规格

### 3.1 尺寸与布局约束（FPS 低遮挡核心参数）

| 元素 | 精确尺寸 | 约束说明 |
| :--- | :--- | :--- |
| **容器宽度** | `fit-content`（`min: 104px`, `max: 168px`） | 贴合昵称自适应宽度，短名字不留多余黑边（上方动态条独立容器最大宽 `172px`） |
| **单行胶囊高度** | **`26px`**（固定行高） | 8 行成员区高 `8×26 + 7×2 = 222px`，含折叠角标（`20px + 2px`）总高 `244px` |
| **行间距** | `2px` | 紧凑排列 |
| **胶囊圆角** | `9999px`（全圆角胶囊） | 与左侧 `18px` 圆形头像同心贴合 |
| **胶囊内边距** | 左对齐：`0 8px 0 5px`；右对齐镜像：`0 5px 0 8px` | 保证头像与胶囊边缘视觉等距 |
| **头像槽位** | **`18px × 18px`** 圆形（`flex-shrink: 0`） | v1.0 渲染首字母渐变微标（`10px` 居中）；v1.1 替换为 `<img object-cover>` 零布局变动 |
| **成员昵称** | `12px`, `font-weight: 500`, `max-width: 110px` | 单行截断 `ellipsis`；**说话时不改变 `font-weight`**，防止文字变宽引发胶囊抖动 |
| **右侧状态图标区** | 图标 `12px × 12px`，间距 `3px`，**最大宽 `27px`** | 严格限制最多显示 2 个图标（见 3.3 节） |
| **折叠角标** | 高度 `20px`，`10.5px` 字号，圆角 `9999px` | 普通：`+4 人`；超额发言：`+4 人 · 2 说话中`（`2 说话中` 着 `--accent` 色） |
| **进出动态条** | 高度约 `20~22px`，`11px` 字号，最大宽 `172px` | 最多同时 3 条，默认 4s 淡出；自动向屏幕空间更充足一侧展开 |

### 3.2 成员行状态视觉矩阵

| 状态 | 胶囊背景与边框 | 头像槽位 (`18px`) | 昵称文字 |
| :--- | :--- | :--- | :--- |
| **沉默 (`silent`)** | `--ov-surface-silent` + `1px solid rgba(255,255,255,0.05)` | `opacity: 0.62`, `saturate(0.75)`，无外环 | `rgba(255,255,255,0.54)` |
| **正在说话 (`talking`)** | `linear-gradient(90deg, rgba(accent, 0.22), rgba(12,15,20, alpha+0.16))` + `1px solid rgba(accent, 0.35)` | `opacity: 1`, `saturate(1.1)`, `box-shadow: 0 0 0 1.8px var(--accent), 0 0 8px rgba(accent, 0.85)` | `#FFFFFF` |
| **耳语 (`whispering`)** | 同上，主色替换为 `--whisper (#F59E0B)` | `opacity: 1`, `box-shadow: 0 0 0 1.8px var(--whisper), 0 0 8px rgba(whisper, 0.9)` | `#FEF3C7` |

> **说明**：
> - **耳语（Whisper）**：为持续性按键发言态（仅当对方对你/你的耳语组发言或你自己向外耳语时触发，他人之间的耳语不会下发）；琥珀色环随整个耳语发言过程持续亮起，停止后经 `250ms` 缓冲熄灭。
> - **优先发言者（Priority Speaker）**：通过排序与 `>N` 人席位高位常驻保护体现，**不额外占用右侧图标槽位**。
> - **右对齐模式（`align === "right"`）**：成员行 `flex-direction: row-reverse`，高亮渐变方向镜像为 `270deg`，动态条与折叠角标均右对齐。

### 3.3 右侧状态图标区规则（防拥挤核心设计）
为保证右侧区域在任何状态组合下都**绝不超过 2 个 `12px` 图标（最大 `27px`）**：

1. **互斥合并规则**：
   - 当 `away === true`（离开/AFK）时，自动合并替代 `inputMuted`、`outputMuted` 与 `inputHardwareDisabled`（不重复堆叠闭麦/闭耳/无麦图标）。
   - `inputHardwareDisabled === true` 且未处于 `away`、未手动闭麦时，复用闭麦图标（或低饱和度灰红闭麦图标）。
2. **显示优先级（按序取前 2 个）**：
   1. `isRecording === true` → **录音小红点图标**（隐私提醒最高优先级）
   2. `away === true` → **暂离图标（月牙/时钟）**
   3. `outputMuted === true` → **闭耳图标（斜杠耳机）**
   4. `inputMuted === true || inputHardwareDisabled === true` → **闭麦图标（斜杠麦克风）**

### 3.4 编辑模式（解锁拖拽态）
- 宿主外圈显示 `1.5px dashed rgba(accent, 0.9)`（`outline-offset: 6px`）与极淡主题色底罩。
- 顶部浮出紧凑拖拽栏：`语音悬浮窗 · 按住拖动位置` + 右侧快捷 `锁定穿透` 按钮。
- 无真实语音频道数据时，自动渲染 4 条静态占位成员，方便玩家对准屏幕角落。

---

## 4. 主设置界面（`main`）精确规格（Windows 11 Fluent Dark）

### 4.1 窗口与布局
- **默认尺寸**：`860 × 580 px`（最小 `760 × 520 px`），窗口圆角遵循 Windows 11 系统原生圆角。
- **双栏结构**：
  - **左侧导航栏**：宽 `212px`，底色 `#202020`，无硬边框线。
    - 导航项：高度 `36px`，圆角 `5px`，`13px` 字号；激活项底色 `rgba(255,255,255,0.07)` + 左侧 **`3px` 宽、上下各缩进 `9px` 的 `--accent` 圆角竖条**。
    - 底部固定快捷控制卡：独立拨动开关控制「语音悬浮窗显隐」与「解锁拖动位置」。
  - **右侧内容区**：底色 `#272727`，左上角圆角 `8px`（带 `1px solid rgba(255,255,255,0.06)` 顶/左边界，典型 Win11 Settings 层次），内边距 `20px 24px`。

### 4.2 卡片与控件规范
- **分组卡片**：背景 `#2E2E2E`，边框 `1px solid rgba(255,255,255,0.06)`，圆角 `6px`，内边距 `15px 16px`。
- **行项（Setting Row）**：左文（`13px` 标题 + `11.5px` 灰字说明）右控（开关/分段按钮/滑块/操作按钮），行间分割线 `1px solid rgba(255,255,255,0.05)`。
- **状态徽章（Status Pill）**：圆角 `99px`，`11px` 字号，含 `6px` 状态圆点：
  - 已连入/正常：`rgba(34,197,94,0.14)` 底 + `#4ADE80` 字
  - 等待授权/预留：`rgba(245,158,11,0.14)` 底 + `#FBBF24` 字
  - 未连接/关闭：`rgba(255,255,255,0.07)` 底 + `#9CA3AF` 字
  - 错误/冲突：`rgba(239,68,68,0.16)` 底 + `#F87171` 字
- **四个标准页面**：
  1. `连接与数据源`（数据源模式分段切换、TS6/TS3 双列状态卡、内置 Mock 固定剧本控制栏）
  2. `语音悬浮窗`（最大人数 `N`、进出动态条开关与停留秒数、透明度/缩放/对齐/主题色板、重置位置）
  3. `扩展悬浮窗`（v2.0 语音机器人歌词悬浮窗虚线占位说明卡）
  4. `通用与系统`（开机自启、关闭最小化到托盘、默认禁用的全局快捷键开关与录制、脱敏诊断日志与打开目录）

---

## 5. 给 Codex 的前端实现红线
1. **严格 1:1 遵循上述尺寸与 Token**，尤其是语音悬浮窗的 `26px` 行高、`18px` 头像槽位、`max-width: 168px` 与右侧最多 2 图标规则。
2. **禁止在说话状态切换时改变 `font-weight` 或增减边框宽度**，确保零布局抖动。
3. **图标来源规范**：设置界面统一使用 `lucide-react`（线性 2px 描边）；软件主图标与托盘图标使用 `assets/icons/raw/app-icon.jpg` 与 `tray-icon.jpg`（去底转透明 PNG/ICO）；语音悬浮窗 4 个状态图标（含 AFK 离开电脑小人）按 `assets/icons/raw/status-icons-sheet.jpg` 风格代码重绘为 `24×24` `currentColor` 轻量 SVG 组件，禁止混用 Emoji 作为功能图标。
4. **所有昵称按纯文本渲染**，严禁 `dangerouslySetInnerHTML`。

---

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 无设计参数变更；记录 M1-T9 已按 §2 Design Tokens、§4 Fluent Dark 设置规格与 §5 lucide-react 2px 图标规范完成主设置窗口四页、底部快捷控制卡与系统托盘接入。 |
