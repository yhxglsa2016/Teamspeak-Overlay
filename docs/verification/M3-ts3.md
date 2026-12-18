# M3-T7 TS3 自动化验证记录

执行日期为 2026-12-18。测试环境为 Windows x64、MSVC Release 与本机回环网络。

## G3 自动化门禁

| 命令 | 结果 |
| :--- | :--- |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 通过，14 个测试文件、142 个测试 |
| `pnpm build` | 通过。Vite 输出两条关于 `lucide-react` 的 `use client` 指令警告 |
| `cargo fmt --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 通过，232 个测试 |
| `cmake -S ts3-plugin -B ts3-plugin/build -A x64` | 通过，官方 SDK API 26 头文件校验成功 |
| `cmake --build ts3-plugin/build --config Release` | 通过，生成 x64 Release DLL |
| `ctest --test-dir ts3-plugin/build -C Release --output-on-failure` | 通过，4/4 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | 通过，清单和 DLL 版本为 1.0.0，26 个 C ABI 导出齐全，仅依赖 4 个白名单系统 DLL，未检测到动态 CRT，ZIP 含预期的两个条目 |
| `pnpm exec tauri build --no-bundle` | 通过，生成桌面可执行文件 |
| `pnpm exec tauri build --no-bundle --config src-tauri/tauri.ts3.conf.json` | 通过，发行资源目录中的插件包与打包输出 SHA-256 一致 |
| `node scripts/m0/verify-ts6-fixtures.mjs` | 通过，脱敏自测与 5 份脱敏样本 |

正式插件包位于 `ts3-plugin/ts_overlay_bridge.ts3_plugin`，本次产物 SHA-256 为 `F0451627332481C6228D8982AFD85DF6339DB1F25D209F51F9B9AF9D1946111B`。

## 自动化覆盖

- **B01 / B02** 使用 JSON 夹具和本地 TCP 对端验证拆包、粘包、限长、非法帧、分片重组、双向鉴权和未认证数据拒绝。
- **T301 / T302 / T303** 使用 SDK 模拟回调及 C++ 网络测试覆盖当前 Handler 初始快照、Release DLL 加载与卸载、有界停止和队列恢复。
- **C02** 使用 Rust TCP 对端和 DPAPI 派生配置验证端口切换、旧会话清空、新会话接管及写入失败回滚。C++ 网络测试验证插件重新读取 INI 并连接新端口。
- **A01** 在同一个协调器上运行 TS6 WebSocket、TS3 TCP 与 Mock，验证 10 秒保持期、30 秒自身发言窗口、双方抢占、手动指定源空态，以及接管和恢复期间的成员与动态条隔离。
- 设置页测试渲染六种 TS3 状态，核对版本、端口和安装指引，并模拟 IPC 验证专用端口保存、失败回滚及目录操作。Rust 权限测试核对主窗口命令保护和 Capability。

## 人工实机待测

- [ ] 在 TeamSpeak 3.6.x x64 内完成安装、启用、禁用、重载、卸载和 `package_inst.exe` 手动安装。
- [ ] 实测 T301、T302、T303、C02 和 A01，包括真实 TS3 与 TS6 同时连接、自动优先级、双方自身发言抢占及手动源失效空态。
- [ ] 实测 TS3 多服务器 Tab、非当前 Handler 过滤、设置卡显示与 Explorer 目录打开。
- [ ] 在未安装 VS 和 VC++ Redistributable 的干净 Windows 环境验证 DLL 载入。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 记录已执行的 G3 自动化门禁及 TeamSpeak 宿主待测项。 |
