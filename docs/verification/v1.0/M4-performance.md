# M4-T4 Release 性能验收记录

执行日期为 2026-12-19。测试对象为 `feat/m4-t4-perf-tooling` 上基于 `dev @ 3ea0215` 构建的 TeamSpeak Overlay 1.0.0 x64 Release。

## 环境

| 项目 | 实测环境 |
| :--- | :--- |
| 系统 | Windows 11 专业工作站版 x64，26H2，26300.9974 |
| 处理器与内存 | Intel Core i7-12700H，14 物理核 / 20 逻辑处理器，系统可见 31.70 GiB |
| 显示 | NVIDIA GeForce RTX 3060 Laptop GPU，系统报告物理屏 2560×1440 / 144 Hz，同机另有虚拟显示适配器 |
| 运行时 | WebView2 159.0.4402.55，PowerShell 7.6.9，Node.js 26.13.0，pnpm 12.16.1 |

## 复现命令

在 Windows 的交互式桌面会话中，从仓库根目录运行。启动模式使用可丢弃的 AppData 和 WebView2 配置，要求当前用户下无运行中的 Overlay 及 Overlay 开机自启注册表项。若有常用实例或其自启配置，使用单独测试账户，或传 `-ProcessId` 仅采集该 PID，并自行准备对应场景。直接启动时，设置页正常显示，悬浮窗收到有效语音数据后显示。

```powershell
pnpm exec tauri build --no-bundle

# 四组短时运行。每组默认 5 秒预热、30 秒采样，报告输出至各自的临时目录。
.\scripts\perf\measure-release.ps1 -Scenario Idle
.\scripts\perf\measure-release.ps1 -Scenario Active20
.\scripts\perf\measure-release.ps1 -Scenario Active20 -SampleLatency
.\scripts\perf\measure-release.ps1 -Scenario Large120

# 正式空闲验收与 8 小时长稳。
.\scripts\perf\measure-release.ps1 -Scenario Idle -DurationSeconds 300
.\scripts\perf\measure-release.ps1 -Scenario Active20 -DurationMinutes 480 -IntervalSeconds 30

# 对自行布置场景的现有进程采样，替换为实际 PID。
.\scripts\perf\measure-release.ps1 -ProcessId 12345 -Scenario Active20 -DurationSeconds 300

# 统计单测和大频道自动化回归。
node --test scripts/perf/summarize.test.mjs
pnpm exec vitest run windows/overlays/voice/seatAllocator.test.ts --silent=false
Push-Location src-tauri
cargo test large_snapshot_reassembles_before_burst_deltas -- --nocapture
Pop-Location
```

`-OutputDirectory` 可指定一个尚不存在的目录，`-ExePath` 可指定其他候选 Release 文件。每次采集产生 `run.json`、`process.csv` 和 `summary.json`。合成负载另产出 `workload.json`，启用帧采样时生成 `pipeline.csv`。用 `node scripts/perf/summarize.mjs <报告目录>` 可复算汇总。分享时只需这些报告文件，`profile/` 是测试实例的运行目录。

## 统计口径

- **进程与 CPU**。由主进程 PID 和创建时间定位 Windows 进程树，只汇总关联的 `msedgewebview2.exe`。CPU 采用累计执行时间差，除以采样墙钟时间和 20 个逻辑处理器。总值由主进程与所有关联 WebView2 相加。任一进程退出后剩余 CPU 可能无法读取，采样报告会提示缺口。
- **内存与句柄**。分别记录工作集、私有字节与句柄数。工作集逐进程求和，共享页可能重复计算。长稳筛查同时要求 8 小时覆盖、四个四分时段的中位数持续增长，以及每小时斜率达到 5 MiB 或 10 个句柄。筛查结果需结合进程更替、缓存预热和原始曲线复核。150 MB 是 PRD 的优化目标。
- **20 人与 120 人负载**。20 人按固定顺序每 200 ms 切换发言人。120 人用填充后的合成昵称让快照超过单帧上限，分片走真实的回环 Bridge 和双向鉴权。先发送完整快照，再用中断的快照触发 `server_request` 并重发，随后每轮连发 64 条开麦、入频道、停麦、离频道增量。每轮用 `ping/pong` 作发布屏障，核对已发送和已发布的快照、增量与发言开始数。往返时间含 Node 调度、回环传输、协议和 Store 处理。
- **首帧延迟**。仅在 `-SampleLatency` 或 `Large120` 开启。计时从 Rust 收到完整帧末尾的 TCP 读取开始，终点为可见发言状态提交 React 后的首个 `requestAnimationFrame` 后续任务。后端 Store 使用单调时钟，跨进程首帧沿用本机墙钟。同一采样窗口内按最近秩统计 P50、P95、P99，并保留未匹配到帧的开始事件数。突发中的开始和停止可能同帧合并，需要以 20 人场景验证首帧指标。首帧报告用于逼近画面变化时间，显示器呈现和动画起点仍由后续实机复核。 [MDN 的帧回调时序说明](https://developer.mozilla.org/en-US/docs/Web/API/Window/requestAnimationFrame)

## 实测结果

四组冒烟使用同一 Release 文件，SHA-256 为 `2b3163498c130eec935cd7e8d48ee640c1e6c5bb42360d179a89b16ba294254f`。本机原始报告位于 `%TEMP%\overlay-m4t4-baseline-20261219-015536\{idle,active,latency,large}`。

| 场景 | 采样时长 / 读数 | 平均 CPU 主进程 / WebView2 / 合计 | 主进程峰值 工作集 MiB / 私有 MiB / 句柄 | WebView2 峰值 工作集 MiB / 私有 MiB / 句柄 | 合计工作集峰值 MiB |
| :--- | :--- | :--- | :--- | :--- | ---: |
| 空闲 | 30.07 s / 32 | 0.000% / 0.021% / **0.021%** | 35.46 / 10.16 / 407 | 395.28 / 229.78 / 3,332 | 430.73 |
| 20 人交替发言 | 30.01 s / 31 | 0.013% / 0.833% / **0.846%** | 35.86 / 10.36 / 407 | 463.24 / 296.63 / 3,362 | 499.09 |
| 20 人交替发言，启用首帧采样 | 30.07 s / 32 | 0.026% / 0.943% / 0.969% | 36.06 / 10.67 / 410 | 489.21 / 323.24 / 3,285 | 525.27 |
| 120 人快照及突发，启用采样 | 30.02 s / 31 | 0.416% / 1.471% / 1.887% | 36.52 / 12.24 / 410 | 533.07 / 349.30 / 3,352 | 569.55 |

空闲冒烟低于 1%，5 分钟完整测量仍待补跑。20 人交替发言冒烟低于 2%。工作集峰值高于 150 MB 优化目标，WebView2 占主要部分。这些样本用于建立基线，8 小时趋势和内存硬上限仍待确认。

20 人首帧采样窗口内，148 次发言开始全部收到有效首帧回报，P50 / P95 / P99 为 **1.794 / 6.429 / 9.647 ms**。同期 296 条增量的 TCP 读取至 Store 发布 P50 / P95 / P99 为 0.120 / 0.326 / 0.661 ms。

120 人的初始与恢复快照各为 96,539 字节、7 片。完整发送至回包分别为 2.791 ms 和 2.419 ms，末次 TCP 读取至 Store 发布分别为 0.890 ms 和 1.204 ms。客户端收到 1 次重同步请求。含预热在内的 137 轮共发送 8,768 条增量，Store 全部发布。64 条一轮的往返 P50 / P95 / P99 为 9.988 / 22.481 / 26.909 ms。正式采样窗口内 7,137 条增量的 TCP 读取至 Store 发布 P50 / P95 / P99 为 2.076 / 7.035 / 10.510 ms。突发场景的 1,784 个发言开始均未形成单独的首帧回报，首帧指标以 20 人场景为准。

120 人席位分配在本机 Vitest 运行 400 次，P95 为 0.078 ms，逐次验证八席上限和原有可见成员行位。
Rust Debug 定向回归中，120 人快照和随后 320 条按序增量从发送到测试收集器确认发布共耗时 17.357 ms。

另以 Windows PowerShell 5.1 运行 20 人首帧兼容性冒烟，5.07 秒内取得 25 个样本，P95 为 3.596 ms。四组主要基线的 `summary.json` 均从原始记录复算并逐字节对比通过。

## 覆盖情况

| 用例 | 本轮证据 | 待人工复核 |
| :--- | :--- | :--- |
| S01 | 20 人轮流发言的实际 Release CPU 和首帧采样。120 人席位回归检查抢占时其他可见行保持原位 | 12 人真实画面中的行位与高亮切换 |
| S02 | 现有席位自动化检查八席约束、优先发言者抢占及隐藏发言人数 | 真实窗口同时发言的行位及折叠角标 |
| S03 | 现有席位、控制器与 Mock 自动化反复跨过阈值，120 人负载另验证高频进出发布 | 阈值附近的画面平稳性 |
| T303 | CTest 插件队列及 worker 覆盖溢出重建，Release 走 Bridge 完成分片中断后的重同步，Rust 回归验证 120 人分片后连续发布 320 条增量 | TS3 宿主真实回调溢出后，无永久亮灯 |
| A01 | Rust 本地 TCP、WebSocket 与 Mock 共享 Store 切换测试通过 | 装有 TS3 和 TS6 的候选版本实机反复切换 |

## 自动化门禁结果

| 命令 | 实测结果 |
| :--- | :--- |
| `pnpm install --frozen-lockfile` | 通过 |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 通过，16 个测试文件、150 项 |
| `pnpm build` | 通过，仍有两条 Vite 关于 `lucide-react` 的模块指令警告 |
| `cargo fmt --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 通过，278 项 |
| `node --test scripts/perf/summarize.test.mjs` | 通过，4 项 |
| `node scripts/m0/verify-ts6-fixtures.mjs` | 通过，脱敏器自测及 5 份样本 |
| CMake 配置 x64 及 `cmake --build ts3-plugin/build --config Release` | 通过 |
| `ctest --test-dir ts3-plugin/build -C Release --output-on-failure --no-tests=error` | 通过，4/4 |
| `.\ts3-plugin\scripts\pack-plugin.ps1` | 通过，验证 x64、26 个导出、静态 CRT 及插件包结构 |
| `pnpm exec tauri build --no-bundle` | 通过，生成 1.0.0 Release 主程序 |
| `pnpm exec tauri build --bundles nsis` | 通过，生成 1.0.0 x64 安装程序 |

## 待长稳与实机补跑

- [ ] 同一候选版本完整空闲 5 分钟，复核平均 CPU `< 1%`。
- [ ] 连续运行 8 小时，保存完整原始序列并检查进程更替、工作集、私有字节及句柄走势。
- [ ] 复核人工视觉延迟和首帧样本覆盖，记录刷新率、焦点状态及实际画面时间，并完成表中的实机用例。
- [ ] 结合 8 小时样本及多机复测确定内存硬上限。
- [ ] 在干净 Windows 上完成 G4 安装、TS3 插件加载与最终全矩阵验收。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-19 | 记录 M4-T4 Release 性能工具用法、短时实测基线、自动化证据及后续验收项。 |
| 2026-12-20 | 首帧汇总发现重复开始序号时排除歧义配对并标记不完整；记录真实开始数，复验时用新采样目录。 |
| 2026-12-22 | 移入 v1.0 验证目录，保留原验证结论。 |
