# 参与 TeamSpeak Overlay

欢迎提交文档修正、翻译、问题复现或代码。小改动可以直接提交 PR。涉及协议、数据迁移或较大交互调整时，建议先用[功能建议](https://github.com/yhxglsa2016/Teamspeak-Overlay/issues/new/choose)讨论兼容性与影响范围。安全问题请走[私密报告](SECURITY.md)。

**English** — Fork the repository, branch from `dev`, and open your pull request against `dev`. Include the test commands you ran and clearly identify any remaining device checks. Never post credentials or real server data.

## 本地开发

1. Fork 并克隆仓库，在最新的 `dev` 上创建 `feat/`、`fix/`、`docs/` 等主题分支。请勿直接在 `main` 开发。
2. 按 [README 开发说明](README.md#本地开发与构建)准备 Windows x64 环境。运行 `pnpm install --frozen-lockfile`，再执行 `pnpm exec tauri dev`。
3. 先查看[产品规格](docs/PRD.md)、[界面规范](docs/UI_SPEC.md)及[工程规范](docs/DEV_STANDARDS.md)。复现显示问题时可先使用[内置模拟](docs/FAQ.md)，并注明数据来自模拟还是真实客户端。

## 提交前检查

- 仅修改相关文件。改变行为时同步更新说明、变更记录和回归测试。界面文字请同时检查简体中文和英文。
- 保持游戏进程隔离、凭据保护和 TS3 宿主安全。请勿提交本机配置、原始协议数据、凭据、构建目录或含真实用户信息的截图。
- 按[工程规范 §5](docs/DEV_STANDARDS.md)运行对应检查。插件可用 `.\scripts\release\build-release.ps1 -PluginOnly` 构建和测试。自动化、实机和未覆盖项目分开记录。
- 每个提交聚焦一件事，例如 `fix(overlay): 修复切换显示器后的位置偏移`。类型与范围用英文，简述用中文。

## 拉取请求

将目标分支设为 **dev**。按 [PR 模板](.github/pull_request_template.md)说明改动原因、复现与验证结果。界面改动请附脱敏截图。请遵守[社区行为准则](CODE_OF_CONDUCT.md)。

## 变更记录 (Changelog)

- 2026-12-22 新增开发、验证与提交指南。
