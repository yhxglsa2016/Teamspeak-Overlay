# TeamSpeak Overlay — 图标与视觉资产需求文档（Icon Assets Spec）

> **文档用途**：供你使用 Gemini 生成/修改软件及界面所需图标；生成满意后放入约定目录，交由后续开发流程进行自动切图（`pnpm tauri icon`）与极小尺寸 SVG 代码重绘。
> **关联文档**：[PRD.md](./PRD.md) · [UI_SPEC.md](./UI_SPEC.md)

---

## 1. 交付目录与文件命名约定

请将最终选定的 Gemini 生成原图统一放入工作区以下目录（目录不存在时直接新建即可）：

```text
assets/
└── icons/
    └── raw/
        ├── app-icon.png              # [必选] 软件主图标 (1024x1024 PNG)
        ├── tray-icon.png             # [必选] 系统托盘极简图标 (512x512 或 1024x1024 PNG)
        ├── status-mic-muted.png      # [必选] 闭麦图标参考稿
        ├── status-headset-muted.png  # [必选] 闭耳图标参考稿
        ├── status-away.png           # [必选] 离开 (AFK) 图标参考稿
        ├── status-recording.png      # [必选] 正在录音图标参考稿
        └── ext-lyrics.png            # [可选] v2.0 歌词悬浮窗图标参考稿
```

> **后期工程处理说明（无需你手动抠 16px 小图）**：
> - `app-icon.png`：后续由 `pnpm tauri icon` 自动生成 Windows `.ico`（含 16/32/48/256px）及安装包图标。
> - `tray-icon.png`：后续自动生成高 DPI 托盘图标，连接/断开/编辑状态由程序在右下角自动叠加 4px 状态小圆点。
> - `status-*.png`：由于最终在游戏悬浮窗中仅占 **`12px × 12px`**，后续会严格按你提供的 Gemini 生成图风格，**用代码重绘为统一 `24×24` `currentColor` 矢量 SVG**，保证在 12px 下像素级锐利且支持动态变色。

---

## 2. 软件主图标（`app-icon.png`）— 3 套备选母题

### 通用设计约束
- **尺寸与画幅**：`1:1` 正方形（建议 `1024×1024`），居中构图，四周留约 **10% 安全边距**（避免在 Windows 任务栏/安装包中裁边）。
- **配色体系**：契合 Windows 11 Fluent Dark 炭灰底（`#1E2024` ~ `#272727`）+ 核心高亮翡翠绿（`#22C55E`），禁止使用杂乱霓虹渐变或过多文字。
- **缩略图可读性**：在 Windows 任务栏缩小到 `24px × 24px` 时，主体轮廓依然清晰。

---

### 方案 1：极简现代工具风（悬浮层叠 + 声波）— 推荐
- **视觉意象**：两层圆角半透明卡片叠加（象征 Overlay 悬浮覆盖），前景卡片内嵌简洁的翡翠绿发光声波条，克制耐看、与 Win11 原生应用高度融合。
- **Gemini 生图 Prompt（可直接复制）**：
  > Design a modern minimalist Windows 11 desktop app icon for "TeamSpeak Overlay", 1024x1024, centered with 10% safe margin on a clean solid dark background. A sleek rounded squircle charcoal tile (#202226) featuring two subtle overlapping glassmorphic floating layers representing an in-game overlay, with three crisp glowing emerald green (#22C55E) audio waveform bars centered on the top layer. Fluent Design style, subtle soft top-light bevel, clean geometry, flat-modern depth, no text, no busy details, highly legible at 24px size.

---

### 方案 2：FPS 战术电竞风（极简耳机/麦 + HUD 亮环）
- **视觉意象**：深炭灰圆角底上呈现极简几何耳机轮廓与一圈翡翠绿 HUD 发光圆环，游戏玩家一眼就能认出是开黑语音悬浮工具。
- **Gemini 生图 Prompt（可直接复制）**：
  > Design a minimalist tactical gaming utility app icon for "TeamSpeak Overlay", 1024x1024, centered with 10% safe margin. A dark slate rounded square base (#1B1E23) featuring a sleek minimal white-silver headset silhouette encircled by a crisp glowing emerald green (#22C55E) HUD radar ring segment. Clean vector-like precision, subtle matte metallic finish, FPS esports utility aesthetic, zero clutter, no text, sharp and recognizable even when scaled down to 24px.

---

### 方案 3：极简字母徽标风（`TS` 几何字标 + 翡翠绿波纹）
- **视觉意象**：干净利落的粗几何无衬线 `TS` 字母徽标，右侧或外圈点缀一抹翡翠绿语音发光弧线，辨识度最直接。
- **Gemini 生图 Prompt（可直接复制）**：
  > Design a clean geometric monogram app icon for "TeamSpeak Overlay", 1024x1024, centered with 10% safe margin. A refined dark graphite rounded square (#1F2227) with bold minimalist white geometric letters "TS" seamlessly integrated with a crisp glowing emerald green (#22C55E) curved soundwave arc on the right edge. Modern Windows 11 Fluent icon craftsmanship, subtle depth and smooth lighting, balanced symmetry, crisp readability at small taskbar sizes.

---

## 3. 系统托盘图标（`tray-icon.png`）

### 设计约束
- **核心要求**：Windows 11 托盘区域极小（`16×16` ~ `32×32`），**严禁带圆角底框、复杂阴影或细碎线条**。
- **形态**：提取你最终选中的主图标里的**核心主体轮廓**（纯白或浅银灰 + 翡翠绿点缀，纯透明底），线条粗壮简洁，在深色 Windows 任务栏上高对比度清晰可辨。
- **Gemini 生图 Prompt（可直接复制）**：
  > Design an ultra-minimal flat monochrome-plus-accent system tray icon for Windows 11 taskbar, 512x512, transparent or solid black background, thick bold geometric shapes only, no background tile, no shadows, no thin lines. A bold crisp white minimalist voice wave / headset mark with a single emerald green (#22C55E) dot accent, engineered to stay razor-sharp at 16x16 pixels.

---

## 4. 语音悬浮窗状态小图标（4 个必选 + 1 个可选）

### 统一风格约束（非常重要）
- **最终渲染尺寸**：**`12px × 12px`**（每行右侧最多并排显示 2 个，总宽锁死 `27px`）。
- **风格统一**：4 个图标必须保持一致的**粗线性（相当于 `24×24` 画布上的 `2px` 圆角描边）**、纯扁平、无阴影、无复杂内部细节，方便后续 1:1 转为轻量矢量 SVG。
- **批量生成技巧**：你可以直接用下面这条**组图 Prompt** 让 Gemini 一次性生成一套风格完全统一的 4+1 图标网格，挑定后再拆开或直接把整张参考图交给我们重绘成 SVG！

### 一次生成整套风格统一状态图标的 Gemini Prompt（推荐直接复制）
> Generate a clean minimalist UI icon set arranged in a neat horizontal row on a solid dark charcoal background (#181B20), flat 2D vector style, uniform 2px rounded stroke weight, crisp geometry designed for 12px-16px tiny gaming HUD overlays, no shadows, no gradients, no text labels:
> 1. Muted microphone (microphone with a diagonal slash) in soft coral red (#F87171).
> 2. Muted headset / deafened (headphones with a diagonal slash) in soft coral red (#F87171).
> 3. Away / AFK status (minimal crescent moon or clean clock-pause icon) in warm amber (#FBBF24).
> 4. Recording indicator (classic double-ring red record dot) in vivid red (#EF4444).
> 5. Music lyrics overlay icon (minimal musical note with two short lyric lines) in emerald green (#22C55E).

### 单个图标清单与语义对照

| 文件名 | 语义 | 推荐主色 | 备注 |
| :--- | :--- | :--- | :--- |
| `status-mic-muted.png` | 闭麦 / 硬件无麦 | `#F87171` | 斜杠麦克风 |
| `status-headset-muted.png` | 闭耳（耳机静音） | `#F87171` | 斜杠耳机 |
| `status-away.png` | 离开（AFK） | `#FBBF24` | 互斥替代闭麦+闭耳 |
| `status-recording.png` | 正在录音 | `#EF4444` | 最高优先级隐私提示 |
| `ext-lyrics.png` | 歌词悬浮窗（v2.0 可选） | `#22C55E` | 设置页扩展卡片占位 |

---

## 5. 交接清单（你生成完成后）

1. 将选定的图片放入 `assets/icons/raw/`（如果 4 个状态图标是一张合图，直接放为 `assets/icons/raw/status-icons-sheet.png` 也可以，我们会按图精确代码重绘为独立 SVG 组件）。
2. 告知我们你最终敲定的主图标方案，即可将 `docs/PRD.md` + `docs/UI_SPEC.md` + `assets/icons/raw/` 一并交付 Codex 正式开工！
