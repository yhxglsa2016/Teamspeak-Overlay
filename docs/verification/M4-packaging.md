# M4-T3 安装包验证记录

执行日期为 2026-12-19。工作分支为 `feat/m4-t3-nsis-packaging`，基线为 `dev @ edd4b32`。

## 构建环境

| 项目 | 实测环境 |
| :--- | :--- |
| 系统 | Windows 11 专业工作站版 x64，26H2，构建 26300.9974 |
| 前端 | Node.js 26.13.0，pnpm 12.16.1 |
| 桌面端 | Rust 1.99.1（`x86_64-pc-windows-msvc`），Tauri CLI 2.13.1，NSIS 3.13 |
| TS3 插件 | Visual Studio 2026 Build Tools 18.11.12328.437，MSVC 19.51.36260.0，Windows SDK 10.0.26100.0，CMake/CTest 4.3.1-msvc1 |
| SDK 与解包 | TeamSpeak 3 插件 SDK API 26，由 CMake 校验固定头文件摘要；用 7-Zip 26.01 x64 检查 NSIS 产物 |

## 实际执行的自动化门禁

| 命令 | 结果 |
| :--- | :--- |
| `pnpm install --frozen-lockfile` | 通过 |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 通过，16 个测试文件、149 项测试 |
| `pnpm build` | 通过。Vite 仍报告两条 `lucide-react` 的 `use client` 模块指令警告 |
| `cargo fmt --check`（`src-tauri`） | 通过 |
| `cargo clippy --all-targets -- -D warnings`（`src-tauri`） | 通过 |
| `cargo test`（`src-tauri`） | 通过，277 项，含 2 项插件资源路径测试 |
| `node scripts/m0/verify-ts6-fixtures.mjs` | 通过，脱敏自测及 5 份样本 |
| `cmake -S ts3-plugin -B ts3-plugin/build -G "Visual Studio 18 2026" -A x64` | 通过，通过 `vswhere.exe` 找到 Build Tools 的 CMake |
| `cmake --build ts3-plugin/build --config Release` | 通过，生成 x64 Release 插件 DLL |
| `ctest --test-dir ts3-plugin/build -C Release --output-on-failure --no-tests=error` | 通过，4/4 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | 通过，DLL 检查 26 个导出及白名单系统依赖，ZIP 含根目录清单和指定 DLL |
| `pnpm exec tauri build --bundles nsis` | 通过。仅保留独立插件包，从空暂存状态直接打包，钩子自动恢复插件资源 |
| `powershell.exe -NoProfile -File scripts/release/build-release.ps1` | 通过。端到端构建生成安装程序、独立插件包和 SHA-256 清单 |

## 产物与资源校验

以下路径相对仓库根目录。清单位于 `src-tauri/target/release/bundle/nsis/SHA256SUMS.txt`，已逐条回读核验。

| 产物 | 路径 | 字节数 | SHA-256 |
| :--- | :--- | ---: | :--- |
| NSIS 安装程序 | `src-tauri/target/release/bundle/nsis/TeamSpeak Overlay_1.0.0_x64-setup.exe` | 2,977,968 | `ce5d7e3309d021f28b042f74ae1bf42a74c87a39a26d3bc3cbc008c0eadd603c` |
| 独立 TS3 插件包 | `ts3-plugin/ts_overlay_bridge.ts3_plugin` | 139,646 | `30d213b43e931ee6f3cf00567e41edde6c59dd7d8cb03d9f95ce97b4c4ce1b83` |

- 用 7-Zip 从最终 NSIS 文件解出 `ts3-plugin/ts_overlay_bridge.ts3_plugin` 和同目录的 `README.txt`。插件与独立包、Tauri 暂存资源及 Release 资源副本的 SHA-256 一致。安装说明与仓库原文的 SHA-256 一致。
- Rust 测试模拟带空格及中文的 Windows 安装路径，使用实际 Tauri 资源映射验证 `open_ts3_plugin_directory` 的目录查找，覆盖安装资源优先、同名目录无效、插件缺失及开发态回退。生成的 NSIS 脚本将插件写入安装目录的 `ts3-plugin\` 子目录。
- 解出的主程序是 x64，安装程序使用 Tauri 默认的 x86 Unicode NSIS 启动器。解出的主程序与本地 Release 可执行文件仅有 3 字节的 Tauri 包类型标记差异。通过 Windows Shell 提取的主程序和安装程序图标一致。生成的 NSIS 脚本也为卸载程序指定了同一 ICO，托盘的三种状态仍由专用 PNG 提供。 [Tauri NSIS 安装器目标说明](https://v2.tauri.app/reference/config/#nsisinstallertarget)
- Windows 文件属性确认主程序与安装程序的版本均为 `1.0.0`，公司名均为 `yhxglsa2016`，安装程序内含简体中文简介。生成的 NSIS 脚本将同一发布者写入卸载注册表。安装程序的 Authenticode 状态为 `NotSigned`。
- 检查生成的 NSIS 脚本，确认启用简体中文、当前用户安装以及 WebView2 缺失时联网下载并运行微软引导程序的分支。界面和下载行为仍待干净机验证。 [Tauri WebView2 安装模式说明](https://v2.tauri.app/distribute/windows-installer/#downloaded-bootstrapper)

## 待明天实机／干净机验证清单

本次完成自动化构建、静态解包和路径测试。下列各项等候 M4 实机验证，使用与本页 SHA-256 一致的产物并记录环境、步骤和结果。

- [ ] **全新安装与启动**。分别在干净的 Windows 10/11 x64 上，以普通用户启动安装程序。确认安装界面为简体中文，默认安装在当前用户范围。启动设置页，检查主程序图标、托盘图标和版本，在连接设置点击「打开插件目录」，确认打开安装目录下的 `ts3-plugin`，并核对包的 SHA-256。
- [ ] **覆盖安装**。先在应用内保存一项可识别的偏好，再在同一用户下向原目录覆盖安装。确认程序可以重新启动，偏好与 Bridge 配置可恢复，开始菜单、卸载项及托盘没有重复，内置 TS3 插件包更新到本页记录的版本和 SHA-256。
- [ ] **卸载与重装**。关闭主程序后从系统设置卸载，确认程序和随附插件包被移除，开始菜单入口与卸载项消失。记录用户数据及已通过 TS3 单独安装的插件如何保留或清理。重新安装后检查启动及配置恢复。
- [ ] **缺少 WebView2 的安装**。在确认缺少 WebView2 Runtime 的隔离 Windows 快照中联网安装，确认安装程序检测缺失、显示微软引导安装界面，并在安装 Runtime 后启动应用。使用已有 Runtime 的快照验证跳过下载。
- [ ] **C01 单实例**。从开始菜单或安装目录重复启动，确认只唤起现有设置窗口，只有一个托盘实例。
- [ ] **W04 强制恢复穿透**。进入悬浮窗编辑态后强杀进程，重启后确认默认恢复锁定与鼠标穿透。
- [ ] **T301 已进入频道时启用插件**。在没有 VS Build Tools 的环境中，从安装目录用 TS3 安装器安装插件，先禁用插件，再进入 TS3 频道并启用。确认 Bridge 连接并立即获得完整成员快照，然后验证 TS3 插件可以卸载。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-19 | 归档 M4-T3 发布构建、自动化验证证据与待实机验收清单。 |
