# M0-T3 TS3 API 26 最小插件验证

## 工具链与 SDK 锁定

| 项目 | 要求与实测值 |
| --- | --- |
| CMake | 最低 3.25。本次使用 Visual Studio 随附的 4.3.1-msvc1；使用 Visual Studio 18 生成器时需 CMake 4.2 或更新版本。 |
| MSVC | Visual Studio Build Tools 2026 18.11.3，v145 工具集 14.51.36231，`cl.exe` 19.51.36260.0。 |
| 构建配置 | Windows SDK 10.0.26100.0，x64 Release，`/std:c++17 /MT /W4 /EHsc /utf-8`。 |
| SDK | 官方 TS3 Client Plugin SDK 发布标签 `26`。完整提交为 `b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6`。 |
| SDK 归档 SHA-256 | `b1a2885207aa1f4768956ca7965a66ea86f0af1878f31dfddefb5fa274bb5dc4`。 |
| SDK 头文件组 SHA-256 | `9b20c293120a037ef882d469628a9419c1c14d8808c2ccfab31d836eb783d165`。按 CMake 中的顺序将七个头文件的换行归一为 LF，各算一次 SHA-256，再拼接小写十六进制摘要并计算 SHA-256。 |

默认通过 CMake FetchContent 按完整提交获取归档，并在解压前校验归档 SHA-256。两种获取路径均校验 SDK 头文件。 [官方 API 26 发布页](https://github.com/teamspeak/ts3client-pluginsdk/releases/tag/26) · [锁定提交归档](https://codeload.github.com/teamspeak/ts3client-pluginsdk/tar.gz/b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6) · [CMake Visual Studio 18 生成器文档](https://cmake.org/cmake/help/v4.2/generator/Visual%20Studio%2018%202026.html)

离线时，将锁定归档解压到本地，或准备该提交的 Git 工作副本。首次配置时把 `TS3_SDK_DIR` 指向含 `include/` 的 SDK 根目录。

```powershell
cmake -S ts3-plugin -B ts3-plugin/build -A x64 "-DTS3_SDK_DIR=C:/path/to/ts3client-pluginsdk"
```

## 自动化检查结果

在仓库根目录运行下列命令。配置和构建需要可用的 CMake 与 Visual Studio C++ Build Tools。打包脚本使用配置阶段记录的同一工具链中的 `dumpbin.exe`。

| 命令 | 结果 | 证据 |
| --- | --- | --- |
| `cmake -S ts3-plugin -B ts3-plugin/build -A x64` | PASS | 通过 FetchContent 获取官方 SDK，归档与头文件校验通过。 |
| `cmake --build ts3-plugin/build --config Release` | PASS | 生成 `ts3-plugin/build/Release/ts_overlay_bridge_win64.dll`，无编译警告或错误。 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | PASS | 生成 `ts3-plugin/ts_overlay_bridge.ts3_plugin`。ZIP 仅含根目录 `package.ini` 和 `plugins/ts_overlay_bridge_win64.dll`，清单经严格 UTF-8 解码且无 BOM。PowerShell 7.6.9 与 Windows PowerShell 5.1 均通过重复打包。 |

- DUMPBIN `/HEADERS` 确认包内 DLL 为 x64（`8664`）。`/EXPORTS` 确认 8 个未修饰符号：`ts3plugin_name`、`ts3plugin_version`、`ts3plugin_apiVersion`、`ts3plugin_author`、`ts3plugin_description`、`ts3plugin_setFunctionPointers`、`ts3plugin_init`、`ts3plugin_shutdown`。 [锁定提交的 SDK 参考声明](https://github.com/teamspeak/ts3client-pluginsdk/blob/b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6/src/plugin.h)
- 编译命令含 `/MT`，DUMPBIN `/DIRECTIVES` 显示对象文件使用 `/DEFAULTLIB:LIBCMT`。包内 DLL 经 `/IMPORTS` 检查仅导入 `KERNEL32.dll`，无动态 CRT 导入。 [DUMPBIN /IMPORTS](https://learn.microsoft.com/en-us/cpp/build/reference/imports-dumpbin)
- 本地 SDK 路径配置与 Release 构建通过，改动过的 SDK 头文件被拒绝。带 BOM 或非法 UTF-8 的清单、使用动态 CRT 或缺少必需导出的 DLL 均被打包脚本拒绝，已有安装包的 SHA-256 保持一致。
- 本地 DLL 加载测试通过，验证插件返回 API 26 和版本 `1.0.0`，可以多次初始化、关闭、卸载和重新加载。模拟日志回调抛出 C++ 异常时，初始化返回失败码 `1`，关闭正常返回。

## TS3 3.6.x Windows x64 实机验收

### 实机环境与结论（PASS）

- **操作系统**：`Windows 11 (26300) x64`
- **TS3 客户端**：`TeamSpeak Client 3.6.2 (2023-09-20 09:48:13) 64bit`
- **元信息确认**：安装器及「我的扩展」页面中作者 `yhxglsa2016` 与中文描述显示正常，无乱码。
- **验收结果**：安装、启用、禁用、再启用、卸载与重新安装/重载全部 **PASS**，全程无 API 版本告警、无加载报错、宿主无卡死或崩溃。

#### 脱敏日志证据（UTC 时间戳，已剔除服务器地址/昵称/UID）

| 阶段 | 结果 | 脱敏日志与文件证据 |
| --- | --- | --- |
| 安装 | PASS | `package_inst.exe` 将 `ts_overlay_bridge_win64.dll`（117,248 字节）释放至 `%APPDATA%\TS3Client\plugins\`。 |
| 启动加载（T301 基础项） | PASS | `07:05:25.478 Loading plugin: ts_overlay_bridge_win64.dll` → `07:05:25.498 TeamSpeak Overlay Bridge \| M0 plugin initialized` |
| 禁用与再启用（T302 基础项） | PASS | `07:05:34.930 M0 plugin shut down` → `07:05:35.735 M0 plugin initialized` → `07:05:37.067 M0 plugin shut down` → `07:05:37.762 M0 plugin initialized` |
| 卸载 | PASS | `07:06:07.067 M0 plugin shut down` → `07:06:07.732 Addons \| Successfully uninstalled TeamSpeak Overlay Bridge` |
| 重新安装与重载 | PASS | 卸载后重新安装 `ts_overlay_bridge.ts3_plugin` 成功释放 DLL（`15:06:17` 本地时间），并在连续卸载/重载循环中（`06:49:54`→`06:50:06`、`07:03:02`→`07:03:22`）均正常记录 `Loading plugin` 与 `M0 plugin initialized`。 |

### 复测步骤参考

验收前在 TS3 的「关于」页面确认客户端版本和 x64 架构，准备自动打包生成的 `ts_overlay_bridge.ts3_plugin`。

1. **安装**。退出 TS3，双击安装包，确认安装器显示 `TeamSpeak Overlay Bridge`、版本 `1.0.0` 并完成安装。文件未关联时，可将 TS3 安装目录中的安装器路径替换到下列命令中，再执行。 [TeamSpeak 社区安装指引](https://community.teamspeak.com/t/how-can-i-install-a-ts3plugin/19403)

   ```powershell
   & 'C:\path\to\TeamSpeak 3 Client\package_inst.exe' (Resolve-Path '.\ts3-plugin\ts_overlay_bridge.ts3_plugin').Path
   ```

2. **启用（T301 基础项）**。启动 TS3，进入「工具 → 选项 → 扩展 → 我的扩展」（Tools → Options → Addons → My Addons），确认插件可识别。若已自动启用，先禁用，再加入测试频道并启用插件。确认客户端日志出现 `M0 plugin initialized`，没有 API 版本或加载错误，频道连接保持正常。
3. **禁用（T302 基础项）**。保持在频道内，在同一界面禁用插件。确认客户端日志新增 `M0 plugin shut down`，界面仍可操作、宿主无卡死或崩溃。再次启用，确认日志新增一次初始化记录。
4. **卸载**。先禁用插件，然后在「我的扩展」中选择卸载。若客户端提示重启，完成重启。确认插件从列表消失且启动日志没有新的该插件初始化记录。若客户端界面没有卸载按钮，退出 TS3 后，只从实际插件目录移走 `ts_overlay_bridge_win64.dll`，再启动确认。默认用户插件目录是 `%APPDATA%\TS3Client\plugins`。 [TeamSpeak 社区手动移除说明](https://community.teamspeak.com/t/teamspeak-3-client-crashes-caused-by-plugins/37528?page=4)
5. **重载**。用同一安装包重新安装并启用，确认插件重新出现在列表中，且日志有新的初始化记录。再禁用一次并确认关闭日志。若需要恢复验收前的状态，按上一步卸载。

交回 Windows 与 TS3 版本、各步骤 PASS/FAIL 及对应的初始化、关闭或报错日志时间戳。日志筛选 `TeamSpeak Overlay Bridge` 即可，记录中去除服务器地址、昵称与 UID。

M0 的 T301/T302 只验收基础加载与卸载。已在频道时生成完整快照由 M3-T4 验收，网络发送期间的安全卸载由 M3-T6 验收。安装器兼容性与客户端装卸结果纳入 G0 汇总。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| --- | --- |
| 2026-12-18 | 记录 SDK 锁定值、自动化检查结果及 TS3 3.6.x 实机装卸步骤。 |
| 2026-12-18 | 补录 TS3 3.6.2 x64 实机安装、启用、禁用、卸载与重载 PASS 证据，并同步 `/utf-8` 构建选项。 |
| 2026-12-22 | 移入 v1.0 验证目录，保留原验证结论。 |
