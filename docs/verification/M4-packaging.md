# G4 1.0.0 候选安装包验证记录

冻结日期为 2026-12-19。工作分支为 `fix/t05-field-feedback`，基线为 `dev @ 08285eb`。

## 构建环境

| 项目 | 实测环境 |
| :--- | :--- |
| 系统 | Windows 11 专业工作站版 x64，26H2，构建 26300.9974 |
| 前端 | Node.js 26.13.0，pnpm 12.16.1 |
| 桌面端 | Rust 1.99.1（`x86_64-pc-windows-msvc`），Tauri CLI 2.13.1，NSIS 3.13 |
| TS3 插件 | Visual Studio 2026 Build Tools 18.11.12328.437，MSVC 19.51.36260.0，Windows SDK 10.0.26100.0，CMake/CTest 4.3.1-msvc1 |
| SDK 与解包 | TeamSpeak 3 插件 SDK API 26，由 CMake 校验固定头文件摘要；用已有便携版 7-Zip 26.06 x64 检查 NSIS 产物，仅向发布进程的 `PATH` 加入其目录 |

## 实际执行的自动化门禁

| 命令 | 结果 |
| :--- | :--- |
| `pnpm install --frozen-lockfile` | 通过 |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 通过，17 个测试文件、178 项测试 |
| `pnpm build` | 通过。Vite 仍报告两条 `lucide-react` 的 `use client` 模块指令警告 |
| `cargo fmt --check`（`src-tauri`） | 通过 |
| `cargo clippy --all-targets -- -D warnings`（`src-tauri`） | 通过 |
| `cargo test`（`src-tauri`） | 默认并行，300 项通过 |
| `node --test scripts/perf/summarize.test.mjs` | 通过，9 项 |
| `node scripts/m0/verify-ts6-fixtures.mjs` | 通过，脱敏自测及 5 份样本 |
| `cmake -S ts3-plugin -B ts3-plugin/build -G "Visual Studio 18 2026" -A x64` | 通过，通过 `vswhere.exe` 找到 Build Tools 的 CMake |
| `cmake --build ts3-plugin/build --config Release` | 通过，生成 x64 Release 插件 DLL |
| `ctest --test-dir ts3-plugin/build -C Release --output-on-failure --no-tests=error` | 通过，4/4 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | 通过，DLL 检查 26 个导出及白名单系统依赖，ZIP 含根目录清单和指定 DLL |
| `.\scripts\release\build-release.ps1` | 通过。依次执行插件构建和测试、插件包校验、Tauri 正式 NSIS 打包、四方插件摘要比对及发布清单回读 |

## 产物与资源校验

以下路径相对仓库根目录。清单位于 `src-tauri/target/release/bundle/nsis/SHA256SUMS.txt`，已逐条回读核验。

| 产物 | 路径 | 字节数 | SHA-256 |
| :--- | :--- | ---: | :--- |
| NSIS 安装程序 | `src-tauri/target/release/bundle/nsis/TeamSpeak Overlay_1.0.0_x64-setup.exe` | 3,000,824 | `87cfdb3c3b6e78842b2f78d4420b9b4fc13063577a9970f017ab28a9557fb127` |
| 独立 TS3 插件包 | `ts3-plugin/ts_overlay_bridge.ts3_plugin` | 144,009 | `9226d0ab737ecd2bd37861a4c135a11ea0745171ab5eef6003c984f08a0f75d0` |

- 发布脚本用 7-Zip 从最终 NSIS 文件解出 `ts3-plugin/ts_overlay_bridge.ts3_plugin`，核对其 SHA-256 与独立包、Tauri 暂存资源及 Release 资源副本一致。此前批次 2 的独立复核也确认内置 `README.txt` 与仓库原文的 SHA-256 一致。
- Rust 测试模拟带空格及中文的 Windows 安装路径，使用实际 Tauri 资源映射验证 `open_ts3_plugin_directory` 的目录查找，覆盖安装资源优先、同名目录无效、插件缺失及开发态回退。生成的 NSIS 脚本将插件写入安装目录的 `ts3-plugin\` 子目录。
- 解出的主程序是 x64，安装程序使用 Tauri 默认的 x86 Unicode NSIS 启动器。解出的主程序与本地 Release 可执行文件相差 3 字节，对应 Tauri 打包时写入的包类型标记。生成的 NSIS 脚本为安装和卸载程序指定了同一 ICO，托盘的三种状态由专用 PNG 提供。 [Tauri NSIS 安装器目标说明](https://v2.tauri.app/reference/config/#nsisinstallertarget)
- Windows 文件属性确认主程序与安装程序的版本均为 `1.0.0`，公司名均为 `yhxglsa2016`，安装程序内含简体中文简介。生成的 NSIS 脚本将同一发布者写入卸载注册表。安装程序的 Authenticode 状态为 `NotSigned`。
- 检查生成的 NSIS 脚本，确认启用简体中文、当前用户安装以及 WebView2 缺失时联网下载并运行微软引导程序的分支。界面和下载行为仍待干净机验证。 [Tauri WebView2 安装模式说明](https://v2.tauri.app/distribute/windows-installer/#downloaded-bootstrapper)

- 在 `src-tauri/target/release/nsis/x64/installer.nsi` 确认包含 `windows/release-metadata.nsh`，且在卸载区段末尾调用 `NSIS_HOOK_POSTUNINSTALL`。卸载确认页读取删除数据勾选状态，静默卸载可以通过 `/DELETEAPPDATA` 显式选择。钩子检查 `$UpdateMode` 后才读取当前用户的 `TeamSpeakOverlay` 启动项，仅在命令匹配当前 `$INSTDIR` 下的主程序与 `--autostart` 参数时删除。仅在 `$DeleteAppDataCheckboxState = 1` 时清理当前用户的 `$APPDATA\TeamSpeakOverlay`。

## T05 实机反馈回归

用户在 Windows、TS3 3.6.x 与 TS6 6.0.0 上完成第一至第五阶段的核心实机验收。下列为修复后的回归覆盖。

| 反馈 | 回归证据 |
| :--- | :--- |
| 首次关闭与持久化 | 旧版配置兼容性、默认偏好、主窗口命令权限及关闭询问界面测试通过。 |
| 快捷键录制 | 前端覆盖中文 IME 合成态、物理键位、数字及全部 11 个标点键。Rust 覆盖 Win32 OEM 映射、序列化回读及主键盘数字。 |
| 错误和提醒 | 前端验证警告和错误使用独立对话框，端口、颜色、诊断、热键和系统相关错误接入同一模态反馈。 |
| 日志 | 全级别脱敏回归通过。真实日志格式保留 Bridge 回环监听与停止消息的独立字段。TS6 退避事件前 3 次为 INFO，后续为 DEBUG。 |
| 悬浮窗固定布局 | Rust 覆盖混合 DPI 下的尺寸、顶部偏移、负坐标命中、拖拽锚点保存和强制恢复穿透的相关状态。 |
| 动态条 | 前端覆盖 4px 间距预算、3 条上限、上方槽位和顶部方向选择，锁定切换保持展开方向。 |
| TS3 初始发言 | CTest 的 SDK 假件在插件初始化前将自身与远端成员标记为发言。两者均在首份快照映射为发言且具有开始时间。现有采集已查询所有频道成员的 CLIENT_FLAG_TALKING，初始值取决于 TS3 宿主提供的状态。 |

### 冻结后 Windows 冒烟

用本次发布生成的桌面可执行文件在当前 Windows 的隔离应用数据目录中运行，以 Mock 频道驱动悬浮窗。验证原生关闭请求会打开询问，Esc 可取消，未勾选时只执行一次，勾选后再点击关闭直接隐藏。通用与系统改为退出后，下一次关闭完整退出。验证 Windows 成功注册 Ctrl+1 和 Alt+[，以及无效 TS3 端口触发的模态框可点击遮罩关闭。

连续执行 100 次锁定／编辑切换。逐次比较原生窗口的物理坐标、宽高及 WebView 首个成员胶囊的坐标、宽高，结果一致，窗体穿透样式随状态切换。实测向上动态条与首个胶囊相距 4 CSS px，重置至屏幕顶部后动态条向下展开。编辑态下强制终止测试进程，重启后确认默认锁定且 HWND 穿透样式生效。实际文件日志保留 TS3 回环监听启停记录，TS6 离线时只记录前三次 INFO 重试。

本次 Windows 冒烟只使用一块屏幕。负坐标、副屏混合 DPI、拖拽锚点由 Rust 回归覆盖；实体双屏拔插、游戏 Alt+Tab、中文 IME 实机录制及新版与 TS3/TS6 宿主联调仍可按原场景复测。

## 待实机／干净机验证清单

本次重冻通过自动化门禁、NSIS 内置插件解包核验及路径测试。以下列出候选包验收步骤，干净机与连续 8 小时长稳仍待验证。使用与本页 SHA-256 一致的产物记录环境、步骤和结果。

- [ ] **全新安装与启动**。分别在干净的 Windows 10/11 x64 上，以普通用户启动安装程序。确认安装界面为简体中文，默认安装在当前用户范围。启动设置页，检查主程序图标、托盘图标和版本，在连接设置点击「打开插件目录」，确认打开安装目录下的 `ts3-plugin`，并核对包的 SHA-256。
- [ ] **保留数据卸载**。在隔离测试账户启用开机自启并保存可识别的偏好。退出主程序，从系统设置卸载，保持「删除应用数据」未勾选。确认当前实例启动项、程序、随附插件包、开始菜单入口和卸载项已移除，且 `%APPDATA%\TeamSpeakOverlay` 内的配置、派生 INI 和日志仍在。重装并确认偏好恢复。另做一次卸载，将测试账户的同名启动项设为另一安装目录下的主程序命令，确认该值保留。
- [ ] **删除数据卸载**。在同一隔离测试账户准备配置、派生 INI、日志和已启用的自启项。退出主程序，勾选「删除应用数据」再卸载。确认当前实例启动项和 `%APPDATA%\TeamSpeakOverlay` 目录被移除，并确认 TeamSpeak 客户端已单独安装的插件仍在。重装后应读取默认配置。
- [ ] **覆盖升级**。启用开机自启，保存可识别的偏好并记录启动项和用户数据。覆盖到原目录，分别检查同版本的重新安装选项与安装器的 `/UPDATE` 流程。确认自启项与数据保留，程序可启动，开始菜单、卸载项与托盘没有重复，内置插件包更新至本页记录的 SHA-256。
- [ ] **缺少 WebView2 的安装**。在确认缺少 WebView2 Runtime 的隔离 Windows 快照中联网安装，确认安装程序检测缺失、显示微软引导安装界面，并在安装 Runtime 后启动应用。使用已有 Runtime 的快照验证跳过下载。
- [ ] **C01 单实例**。从开始菜单或安装目录重复启动，确认只唤起现有设置窗口，只有一个托盘实例。
- [x] **W04 强制恢复穿透**。本次 Windows 冒烟已在编辑态强杀并重启，确认默认锁定及 HWND 鼠标穿透样式。
- [ ] **T301 已进入频道时启用插件**。在没有 VS Build Tools 的环境中，从安装目录用 TS3 安装器安装插件，先禁用插件，再进入 TS3 频道并启用。确认 Bridge 连接并立即获得完整成员快照，然后验证 TS3 插件可以卸载。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-19 | 归档 M4-T3 发布构建、自动化验证证据与待实机验收清单。 |
| 2026-12-19 | 归档 G4 批次 2 最终 1.0.0 候选包、完整发布构建证据与三组卸载及覆盖升级验收步骤。 |
| 2026-12-19 | 归档 G4 二轮复审尾项的全量自动化门禁与重冻产物。发布脚本完成四份插件的摘要比对与校验清单回读。 |
| 2026-12-19 | 同步 T05 七项实机反馈的回归覆盖与 1.0.0 候选包重冻结果。 |
