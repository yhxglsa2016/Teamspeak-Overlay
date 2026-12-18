# M3-T7 TS3 自动化验证记录

G3 一轮终审修复的回归执行日期为 2026-12-19。测试环境为 Windows x64、MSVC Release 与本机回环网络。

## G3 自动化门禁

| 命令 | 结果 |
| :--- | :--- |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 通过，14 个测试文件、142 个测试 |
| `pnpm build` | 通过。Vite 输出两条关于 `lucide-react` 的 `use client` 指令警告 |
| `cargo fmt --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 通过，243 个测试 |
| `cmake -S ts3-plugin -B ts3-plugin/build -A x64` | 通过，官方 SDK API 26 头文件校验成功 |
| `cmake --build ts3-plugin/build --config Release` | 通过，生成 x64 Release DLL |
| `ctest --test-dir ts3-plugin/build -C Release --output-on-failure` | 通过，4/4 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | 通过，清单和 DLL 版本为 1.0.0，26 个 C ABI 导出齐全，仅依赖 4 个白名单系统 DLL，未检测到动态 CRT，ZIP 含预期的两个条目 |
| `pnpm exec tauri build --no-bundle` | 通过，生成桌面可执行文件 |
| `pnpm exec tauri build --no-bundle --config src-tauri/tauri.ts3.conf.json` | 通过，发行资源目录中的插件包与打包输出 SHA-256 一致 |
| `node scripts/m0/verify-ts6-fixtures.mjs` | 通过，脱敏自测与 5 份脱敏样本 |

正式插件包位于 `ts3-plugin/ts_overlay_bridge.ts3_plugin`，本次产物 SHA-256 为 `903947ACA844350A31BE7B7E83CE3276AD9C3054EF9DF70455FB145ECC3AF17D`。

## 自动化覆盖

- **B01 / B02** 使用 JSON 夹具和本地 TCP 对端验证拆包、粘包、限长、非法帧、分片重组、双向鉴权和未认证数据拒绝。
- **T301 / T302 / T303** 使用 SDK 模拟回调及 C++ 网络测试覆盖当前 Handler 初始快照、Release DLL 加载与卸载、有界停止和队列恢复。
- **C02** 使用 Rust TCP 对端和 DPAPI 派生配置验证端口切换、旧会话清空、新会话接管及写入失败回滚。C++ 网络测试验证插件重新读取 INI 并连接新端口。
- **A01** 在同一个协调器上运行 TS6 WebSocket、TS3 TCP 与 Mock，验证 10 秒保持期、30 秒自身发言窗口、双方抢占、手动指定源空态，以及接管和恢复期间的成员与动态条隔离。
- 设置页测试渲染六种 TS3 状态，核对版本、端口和安装指引，并模拟 IPC 验证专用端口保存、失败回滚及目录操作。Rust 权限测试核对主窗口命令保护和 Capability。

### G3 一轮终审回归

| 项目 | 自动化证据 |
| :--- | :--- |
| P1-01 | C++ 模拟必需查询失败，验证订阅完成和两种自身移动回调可恢复有效快照。验证无连接与非当前 Handler 不会恢复，以及导出回调在 SDK 异常后仍可自愈。 |
| P1-02 | 注入时钟覆盖同会话快照中本人从静默转为发言。本机 TCP 对端模拟队列溢出后仅重发快照，验证更新的发言开始时间触发 TS3 抢占。重发同一轮发言（含分片同步）保留原 30 秒截止时间。 |
| P1-03 | 双源在 0 秒就绪并选择 TS6，1 秒本人发言切到 TS3，3 秒停止发言。16 秒静默切频道或服务器 Tab 后立即回到 TS6，已无下一次仲裁截止时间。 |
| P1-04 | 已就绪 TCP 会话中，末片缺失且心跳持续应答时触发独立期限。增量打断分片也请求 `server_request`，等待期间合并重复请求。完整快照直接接替分片或响应恢复请求后，后续增量重新生效。三个 TCP 回归连续复跑 5 轮通过。 |
| P2-01 | C++ 交叉验证发言回调和自身属性回调的两种顺序，覆盖向外耳语、接收耳语、静默重拍与停止发言。 |
| P2-02 | Rust 验证单、双填充位的标准 Base64 及非规范别名。Windows DPAPI 集成验证启动时规范化旧 INI，原密钥仍可完成双向鉴权。 |
| P2-03 | Rust 验证配置克隆、监听任务与已认证连接共享同一个密钥所有者，停机释放最后一个引用。清零由 `BridgeSecret::drop` 执行。 |
| P2-04 | Rust 格式化 `Challenge`、`Auth` 及嵌套的 `Message`、`HandshakeStep`，验证调试输出遮盖原始证明值。 |
| P2-05 | Rust 验证通用补丁拒绝携带原值和新值的 `ts3BridgePort`，完整配置保留同值更新并拒绝变值。前端白名单过滤历史调用对象中的端口字段。 |
| P2-06 | Rust 与 C++ 共用顶层重复键、嵌套成员转义等价键、未知扩展中的重复键及跨分片的成员重复键拒绝夹具。 |

## 人工实机待测

- [ ] 在 TeamSpeak 3.6.x x64 内完成安装、启用、禁用、重载、卸载和 `package_inst.exe` 手动安装。
- [ ] 实测 T301、T302、T303、C02 和 A01，包括真实 TS3 与 TS6 同时连接、自动优先级、双方自身发言抢占及手动源失效空态。
- [ ] 实测 TS3 多服务器 Tab、非当前 Handler 过滤、设置卡显示与 Explorer 目录打开。
- [ ] 在未安装 VS 和 VC++ Redistributable 的干净 Windows 环境验证 DLL 载入。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 记录已执行的 G3 自动化门禁及 TeamSpeak 宿主待测项。 |
| 2026-12-19 | 记录 G3 一轮终审 4 项 P1、6 项 P2 的自动化回归与重新执行的累积门禁。 |
