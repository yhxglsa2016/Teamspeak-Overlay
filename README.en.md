<p align="center"><img src="src-tauri/icons/icon.png" width="96" alt="TeamSpeak Overlay"></p>
<h1 align="center">TeamSpeak Overlay</h1>
<p align="center">See who is speaking across TeamSpeak 6 and 3 servers while you play.</p>
<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>
<p align="center">
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/yhxglsa2016/Teamspeak-Overlay"></a>
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/yhxglsa2016/Teamspeak-Overlay/total"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Windows 10 / 11 x64" src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4">
  <img alt="TeamSpeak 3 / 6" src="https://img.shields.io/badge/TeamSpeak-3%20%2F%206-2580C3">
</p>
<p align="center">
  <strong><a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest">Download for Windows</a></strong> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/FAQ.md">FAQ (中文)</a> ·
  <a href="https://github.com/yhxglsa2016/Teamspeak-Overlay/issues/new/choose">Report an issue</a>
</p>

![Two servers with an active speaker, a whisper and synced lyrics](docs/images/overlay-preview.png)

The preview uses the app's own components with sample names and lyrics. The settings screenshots below show the desktop app in Chinese.

## Quick start

1. Download the x64 `-setup.exe` and `SHA256SUMS.txt` from the [latest stable release](https://github.com/yhxglsa2016/Teamspeak-Overlay/releases/latest). The installer includes the TS3 plugin package.
2. In PowerShell, run `Get-FileHash -Algorithm SHA256 -LiteralPath '.\your-installer.exe'` using the downloaded filename. Compare the hash with the first column of the installer line. GitHub may replace spaces with dots. If the hashes differ, stop and check the version and source.
3. Select **English** when the language dialog appears. The published v1.1.0 installer is Chinese-only. Setup installs for the current Windows user. The app has its own language setting. Setup may need an internet connection to install WebView2. Switch to English under **通用与系统 → 常规与快捷键 → 界面语言 → English**.
4. Connect a client below. In **Quick controls**, enable **Show voice overlay**, unlock to drag it, then lock it to let clicks pass through. The window starts at the middle of the left edge of the primary work area. Saved positions take precedence.

**Try it without a server.** Under **System → General & shortcuts**, enable **Developer options**. Open **Developer tools → 5 members**. Choose **Stop and clear Mock** to return to live data.

## Connect TeamSpeak

| Feature | TeamSpeak 6 | TeamSpeak 3.6.x x64 |
| --- | --- | --- |
| Connection | Built-in Remote Apps | Bundled Bridge plugin |
| Speakers, microphone and sound status | Yes | Yes |
| Multiple servers and whisper indicators | Yes | Yes, with the current plugin |
| Avatars | When supplied by the client | Subject to client downloads and cache delays |

**TeamSpeak 6** — Enable local connections in **Settings → Remote Apps**. Match the port in both apps, approve the authorization request in TeamSpeak and join a voice channel. If you denied the request, pair again from the TS6 card.

**TeamSpeak 3** — Close TS3, select **Open plugin folder** on the TS3 card and open `ts_overlay_bridge.ts3_plugin`. If Windows has no file association, use `package_inst.exe` in the TS3 install directory. Restart TS3 and check **Tools → Options → Addons → My Addons** for **TeamSpeak Overlay Bridge**. Join a channel and check **Overview**.

**Both clients** — Choose **Auto** and enable **Voice overlay → Layout & limits → Show multiple servers**. Choosing a single client pauses the other source.

## Customize the overlay

| Voice and activity | Lyrics |
| --- | --- |
| [![Voice settings](docs/images/voice-settings.jpg)](docs/images/voice-settings.jpg) | [![Lyrics settings](docs/images/lyrics-settings.jpg)](docs/images/lyrics-settings.jpg) |

- Limit members per server and in total. Active speakers get priority when seats fill up. Missing avatars fall back to initials.
- For synced lyrics, connect a [compatible music bot](https://github.com/ZHANGTIANYAO1/teamspeak-music-bot) under **Lyrics overlay → Bot connection**. Use an API key or WebUI credentials. Use HTTPS or WSS for remote connections. Unlock lyrics independently to move them. Locked lyrics hide when paused or unavailable.
- Use the tray menu or configure shortcuts in **System**. Check for stable releases under **System → About**. Automatic checks are optional and never install updates.

## Troubleshooting and privacy

Use windowed or borderless mode. Exclusive fullscreen can hide the overlay. If it is missing, check for an active session, a paused client or a hidden server. A locked overlay hides without data. Unlock it to preview members. After changing monitors, try **Reset to top left**.

To reset preferences, quit from the tray and rename `%APPDATA%\TeamSpeakOverlay\config.json` to an unused backup name. Restart to create defaults. To restore, exit and put the backup back in place. This keeps separately stored credentials and developer preferences.

The app uses an independent topmost window. It does not inject into games, read game memory or use graphics API or global input hooks. The TS3 Bridge listens on loopback. Windows DPAPI protects stored credentials for the current user.

For bugs, include client and app versions and reproduction steps. Remove names, server details and credentials from screenshots or excerpts from **System → Diagnostics**. [Report bugs or request features](https://github.com/yhxglsa2016/Teamspeak-Overlay/issues/new/choose) or [report a vulnerability privately](https://github.com/yhxglsa2016/Teamspeak-Overlay/security/advisories/new).

## Build and contribute

Use Windows x64, Node.js 22.12+, the pnpm version in [package.json](package.json), Rust stable with rustfmt and Clippy, Visual Studio C++ x64 tools with a Windows SDK, compatible CMake/CTest 3.25+ and 7-Zip with NSIS support. First builds fetch the pinned TS3 SDK.

```powershell
pnpm install --frozen-lockfile
pnpm exec tauri dev
```

The [Chinese build guide](README.md#本地开发与构建) lists verification commands and output paths. [React UI](src/) · [Rust backend](src-tauri/) · [TS3 plugin](ts3-plugin/) · [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Release history](CHANGELOG.md).

## License

[MIT](LICENSE) © yhxglsa2016. See [third-party notices](THIRD_PARTY_NOTICES.md) for dependencies and the SDK.

## 变更记录 (Changelog)

- 2026-12-22 — Added the English installation, connection and troubleshooting guide.
- 2026-12-22 — Documented the installer language choice and the v1.1.0 exception.
