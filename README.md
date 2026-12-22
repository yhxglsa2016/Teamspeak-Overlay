<p align="center"><img src="src-tauri/icons/icon.png" width="96" alt="TeamSpeak Overlay"></p>
<h1 align="center">TeamSpeak Overlay</h1>
<p align="center">在游戏里看清谁在说话，同时查看 TeamSpeak 6 和 3 的多个服务器。</p>
<p align="center"><strong>简体中文</strong> · <a href="README.en.md">English</a></p>
<p align="center">
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/yhxglsa2016/Teamspeak-Overlay"></a>
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/yhxglsa2016/Teamspeak-Overlay/total"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Windows 10 / 11 x64" src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4">
  <img alt="TeamSpeak 3 / 6" src="https://img.shields.io/badge/TeamSpeak-3%20%2F%206-2580C3">
</p>
<p align="center">
  <strong><a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest">下载 Windows 最新版</a></strong> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="docs/FAQ.md">常见问题</a> ·
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/issues/new/choose">反馈问题</a>
</p>

![双服语音与歌词预览，绿色高亮正在发言的成员，琥珀色高亮耳语，右侧图标表示闭麦或离开](docs/images/overlay-preview.png)

<sub>效果预览 · 使用项目的语音和歌词组件渲染，成员、服务器、歌词和背景均为示例。下方设置页为 Windows 实机截图。</sub>

## 快速开始

1. 从 [最新正式版](https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest) 下载 Windows x64 安装程序和 `SHA256SUMS.txt`。标有 **Pre-release** 的是候选版，部分功能可能与正式版不同。
2. 核对文件后运行安装程序。新版向导可选择简体中文或 English，已发布的 v1.1.0 安装包仅提供中文向导。安装语言与应用内语言分别设置。应用安装到当前 Windows 用户，缺少 WebView2 Runtime 时会联网启动微软安装引导程序。
3. 打开「连接与数据源 → 客户端设置」，按下方说明接入 TS6 或 TS3。游戏建议使用**无边框窗口模式**。
4. 在左下角「快捷控制」打开「显示语音悬浮窗」，解锁拖动并移到合适的位置。调整好后关闭拖动，鼠标点击就能穿透到游戏。

<details>
<summary>如何核对下载文件的 SHA-256？</summary>

在下载目录打开 PowerShell，把下面的文件名换成实际文件名。将输出的 `Hash` 与清单中对应文件所在行的第一列比较。独立 TS3 插件也可用相同方法核对。若不一致，请重新下载并确认版本。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath '.\实际下载的文件名.exe'
```

</details>

**还没连接 TeamSpeak？** 打开「通用与系统 → 常规与快捷键 → 开发者选项」，进入侧栏「开发者与调试」，选择「加载 5 人频道」。试完点击「停止并清空 Mock」，恢复真实数据源。

## 客户端兼容性

| 功能 | TeamSpeak 6 | TeamSpeak 3.6.x x64 |
| --- | --- | --- |
| 接入方式 | 内置 Remote Apps | 安装随附的 Bridge 插件 |
| 成员列表、发言高亮、闭麦与静音 | 支持 | 支持 |
| 多服务器分组与耳语提示 | 支持 | 支持 |
| 头像 | 依赖客户端提供图片 | 依赖宿主下载和缓存，换图可能延迟 |

头像不可用时显示昵称首字母。歌词需要单独的音乐机器人服务。建议使用窗口化或无边框窗口模式，独占全屏下可能看不到悬浮窗。

## 连接 TeamSpeak

### TeamSpeak 6

在客户端的 `Settings → Remote Apps` 启用本地连接，确认端口与悬浮窗设置一致。在 TS6 弹窗中允许授权，再加入服务器和语音频道。若之前拒绝了授权，可在「TS6 Remote Apps」卡片中重新配对。

### TeamSpeak 3.6.x x64

1. 关闭 TS3 客户端，在悬浮窗的 TS3 卡片中点击「打开插件目录」。
2. 双击随安装程序附带的 `ts_overlay_bridge.ts3_plugin`。若 Windows 未关联此文件类型，用 TS3 安装目录里的 `package_inst.exe` 打开。
3. 重启 TS3，在「工具 → 选项 → 扩展 → 我的扩展」确认 **TeamSpeak Overlay Bridge** 已启用。加入频道后，在「连接概览」查看会话。

**同时用两个客户端时**，将「客户端选择方式」设为「自动」，再到「语音悬浮窗 → 布局与人数」开启「同时显示多个服务器」。选择「仅 TS6」或「仅 TS3」会暂停另一端的连接。

## 界面与使用技巧

| 语音悬浮窗 · 外观与动态 | 歌词悬浮窗 · 歌词外观 |
| :---: | :---: |
| [![语音设置，可调进出提示、背景不透明度、缩放、对齐与主题色](docs/images/voice-settings.jpg)](docs/images/voice-settings.jpg) | [![歌词设置，可调单双行、主副歌词颜色、字号、描边和最大宽度](docs/images/lyrics-settings.jpg)](docs/images/lyrics-settings.jpg) |

- **大频道只看重点**。在「布局与人数」限制每组人数和总人数。席位不足时优先展示活跃发言者，发言高亮不改变行高和字重。
- **接入歌词**。需要可用的 [teamspeak-music-bot](https://github.com/ZHANGTIANYAO1/teamspeak-music-bot) 服务。在「歌词悬浮窗 → 机器人连接」填写服务地址，按需使用 API Key 或 WebUI 用户名和密码登录。只有一个机器人时可留空机器人 ID。连接其他设备时请使用 HTTPS 或 WSS。
- **单独调整歌词位置**。在「显示与位置」启用并显示歌词，选择「独立锁定」，解锁后可用示例歌词定位。锁定后，暂停播放或没有歌词时会自动隐藏。
- **游戏中快速切换**。右键托盘图标，勾选「语音显示」「歌词显示」控制显隐，勾选「语音拖动」「歌词拖动」允许移动。联动模式下使用「全部拖动」。也可在「通用与系统」设置全局快捷键。
- **切换语言**。进入「通用与系统 → 常规与快捷键 → 界面语言」选择 English。切回中文的路径是 `System → General & shortcuts → Language`。设置、托盘及悬浮窗提示即时切换，偏好自动保存。
- **检查更新**。「通用与系统 → 关于」可手动检查 GitHub 正式版，查看发布说明与可用的 SHA-256 校验值。自动检查可关闭，不会自动安装，也不会提示 RC 等预发布版本。

<details>
<summary>悬浮窗没有显示，先检查什么？</summary>

1. 查看「连接概览」是否已有活动会话，并确认目标客户端没有被暂停、会话没有被手动隐藏。
2. 确认「语音显示」已勾选。没有有效数据时，锁定的语音窗会自动隐藏。可先解锁查看示例成员。
3. 换过显示器时，使用「重置到主屏左上角」。如果被其他窗口盖住，右键托盘图标选择「恢复置顶」。
4. 仍有问题，可在「通用与系统 → 诊断日志」打开日志目录。反馈时请注明版本、客户端和复现步骤，分享前检查并移除个人信息和凭据。

</details>

## 工作方式与隐私

应用使用独立的透明置顶窗口，不向游戏注入代码、不读取游戏内存，也不使用图形 API Hook 或全局输入 Hook。TS6 通过官方 Remote Apps 接入，TS3 插件通过仅监听本机回环地址的 TCP Bridge 同步状态。授权密钥和歌词登录凭据由 Windows 当前用户的 DPAPI 保护。

## 本地开发与构建

<details>
<summary>展开环境要求、开发命令、测试及打包流程</summary>

需要 Windows x64、Node.js 22.12 或更新版本、`package.json` 锁定的 pnpm、Rust stable（含 `rustfmt` 和 `clippy`）、Visual Studio 2022 或 2026 的 C++ x64 工具与 Windows SDK、支持对应生成器的 CMake/CTest 3.25+。完整打包还需要支持解包 NSIS 的 7-Zip。首次构建需要联网获取依赖和固定版本的 TS3 SDK。

```powershell
pnpm install --frozen-lockfile
pnpm exec tauri dev
```

在仓库根目录逐项运行自动化门禁与完整打包。

```powershell
pnpm typecheck
pnpm test
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
node --test scripts/perf/summarize.test.mjs
node scripts/m0/verify-ts6-fixtures.mjs
node scripts/v1.1/verify-ts6-multiserver.mjs
.\scripts\release\build-release.ps1
```

发布脚本构建并测试 MSVC x64 Release 插件，校验其结构，再构建 NSIS 安装程序和 SHA-256 清单。默认输出如下。

| 文件 | 位置 |
| --- | --- |
| `TeamSpeak Overlay_<版本>_x64-setup.exe` | `src-tauri/target/release/bundle/nsis/` |
| `ts_overlay_bridge.ts3_plugin` | `ts3-plugin/` |
| `SHA256SUMS.txt` | `src-tauri/target/release/bundle/nsis/` |

推送到 `main`、`dev` 或提交拉取请求时，GitHub Actions 会执行全量自动化门禁。推送与项目版本一致的标签（如 `v1.1.0`）会在门禁通过后创建 Release 草稿。候选标签（如 `v1.1.0-rc.7`）生成预发布草稿，包内版本仍为 `1.1.0`。手动运行「Windows 发布构建」可以在 Actions 中下载同样的三件资产。

</details>

## 项目结构与文档

| 路径 | 内容 |
| --- | --- |
| [src/](src/) | React 设置界面、中英词典、语音和歌词悬浮窗、席位算法 |
| [src-tauri/](src-tauri/) | Rust 后端、Windows 集成及打包配置 |
| [ts3-plugin/](ts3-plugin/) | C++17 原生插件、测试与插件打包脚本 |
| [scripts/](scripts/) | 发布、性能采集与脱敏夹具校验 |
| [docs/PRD.md](docs/PRD.md) | 产品范围、协议、技术设计与验收用例 |
| [docs/UI_SPEC.md](docs/UI_SPEC.md) | 界面尺寸、交互与视觉规范 |
| [docs/DEV_STANDARDS.md](docs/DEV_STANDARDS.md) | 工具链、编码规范与累计门禁 |
| [docs/TASKS.md](docs/TASKS.md) | 任务与里程碑 |
| [docs/verification/](docs/verification/) | 各阶段验证记录 |

## 反馈与贡献

- [查看版本历史](CHANGELOG.md) · [排查安装、连接与显示问题](docs/FAQ.md)
- [报告问题或提交建议](https://github.com/yhxglsa2016/Teamspeak-Overlay/issues/new/choose) · [私密报告安全问题](SECURITY.md)
- [贡献指南](CONTRIBUTING.md) · [社区行为准则](CODE_OF_CONDUCT.md) · [第三方组件说明](THIRD_PARTY_NOTICES.md)

## 许可证

项目源码采用 [MIT 许可证](LICENSE)。第三方依赖及 SDK 各自适用其许可证。

作者及版权人 **yhxglsa2016**。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-19 | 新增项目介绍、安装与开发指南、自动化构建和发布流程。 |
| 2026-12-21 | 新增双服语音与歌词效果预览、设置页实机截图，更新接入、双语、托盘、正式版检查和候选构建说明。 |
| 2026-12-22 | 增加双语导航、兼容性表、下载和社区入口。 |
| 2026-12-22 | 说明双语安装向导与应用内语言的区别。 |
