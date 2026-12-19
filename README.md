# TeamSpeak Overlay

适用于 Windows 10/11 x64 的 TeamSpeak 游戏语音悬浮窗。在无边框窗口模式下显示当前频道、发言者与麦克风等状态。

## 核心功能

- **零反作弊风险设计**。使用独立的透明置顶窗口，锁定时鼠标穿透。应用不注入游戏进程、不读游戏内存，也不使用图形 API Hook 或全局输入 Hook。
- **两种数据源**。TeamSpeak 6 走官方 Remote Apps，TeamSpeak 3.6.x 使用兼容 API 26 的原生插件。TS3 插件通过仅监听本机回环地址的可信 TCP Bridge 同步状态，桥接密钥与 TS6 授权密钥使用 Windows 当前用户 DPAPI 保护。
- **FPS 动态席位**。频道人数超过席位上限时按说话活动等规则分配席位，保持已有成员行位稳定。说话高亮不改变行高和字重，避免显示抖动。
- **系统集成与诊断**。支持开机自启、系统托盘、可选快捷键、多屏定位和自动脱敏的轮转日志。离线时可使用模拟预览调整悬浮窗。

## 安装和使用

1. 在 [GitHub Releases](https://github.com/yhxglsa2016/Teamspeak-Overlay/releases) 下载 Windows x64 NSIS 安装程序和 `SHA256SUMS.txt`。在下载目录运行 `Get-FileHash -Algorithm SHA256 -LiteralPath '.\实际下载的文件名.exe'`，对照清单中对应安装程序行的第一列。下载独立 TS3 插件时也可用同一命令核对其摘要。
2. 运行安装程序，按提示为当前 Windows 用户安装。缺少 Microsoft Edge WebView2 Runtime 时，安装程序会联网启动微软引导程序。
3. 启动 TeamSpeak Overlay，打开「连接与数据源」，根据客户端完成连接。
   - **TeamSpeak 6**。在客户端 `Settings → Remote Apps` 启用本地连接，确认两端端口一致，在客户端弹窗中允许授权，然后加入频道。
   - **TeamSpeak 3.6.x x64**。关闭 TS3，通过「打开插件目录」找到随安装程序提供的 `ts_overlay_bridge.ts3_plugin`，或使用从 Release 下载的独立插件包。双击安装。若文件未关联，用 TS3 安装目录的 `package_inst.exe` 打开。重新启动 TS3，在「工具 → 选项 → 扩展 → 我的扩展」确认 `TeamSpeak Overlay Bridge` 已启用，然后加入频道，检查悬浮窗设置中的 Bridge 状态。
4. 在「语音悬浮窗」进入编辑模式并拖动定位，完成后锁定以恢复穿透。连接异常时可查看连接诊断，或在「通用与系统」打开日志目录。

## 本地开发与构建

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
.\scripts\release\build-release.ps1
```

发布脚本构建并测试 MSVC x64 Release 插件，校验其结构，再构建 NSIS 安装程序和 SHA-256 清单。默认输出如下。

| 文件 | 位置 |
| --- | --- |
| `TeamSpeak Overlay_<版本>_x64-setup.exe` | `src-tauri/target/release/bundle/nsis/` |
| `ts_overlay_bridge.ts3_plugin` | `ts3-plugin/` |
| `SHA256SUMS.txt` | `src-tauri/target/release/bundle/nsis/` |

推送到 `main`、`dev` 或提交拉取请求时，GitHub Actions 会执行全量自动化门禁。推送与项目版本一致的 `v*` 标签会在门禁通过后创建带三件资产的 Release 草稿。手动运行「Windows 发布构建」可以在 Actions 中下载同样的三件资产。

## 项目结构与文档

| 路径 | 内容 |
| --- | --- |
| [src/](src/) | React 设置界面、语音悬浮窗与席位算法 |
| [src-tauri/](src-tauri/) | Rust 后端、Windows 集成及打包配置 |
| [ts3-plugin/](ts3-plugin/) | C++17 原生插件、测试与插件打包脚本 |
| [scripts/](scripts/) | 发布、性能采集与脱敏夹具校验 |
| [docs/PRD.md](docs/PRD.md) | 产品范围、协议、技术设计与验收用例 |
| [docs/UI_SPEC.md](docs/UI_SPEC.md) | 界面尺寸、交互与视觉规范 |
| [docs/DEV_STANDARDS.md](docs/DEV_STANDARDS.md) | 工具链、编码规范与累计门禁 |
| [docs/TASKS.md](docs/TASKS.md) | 任务与里程碑 |
| [docs/verification/](docs/verification/) | 各阶段验证记录 |

## 许可证

项目源码采用 [MIT 许可证](LICENSE)。第三方依赖及 SDK 各自适用其许可证。

作者及版权人 **yhxglsa2016**。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-19 | 新增项目介绍、安装与开发指南、自动化构建和发布流程。 |
