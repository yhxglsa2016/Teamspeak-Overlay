param(
    [Parameter(Mandatory)][string]$AssetDirectory,
    [Parameter(Mandatory)][string]$SevenZip
)
$ErrorActionPreference = 'Stop'
$tag = 'v1.1.0-rc.1'
$commit = '2533cdb21c6fd988faab9a5866e556e9ebf64ddb'
$resolved = git -C (Join-Path $PSScriptRoot '../..') rev-parse --verify "refs/tags/$tag^{commit}"
if ($LASTEXITCODE -ne 0 -or $resolved -cne $commit) { throw 'RC 标签提交不匹配' }
$root = (Resolve-Path -LiteralPath $AssetDirectory).Path
$installer = Join-Path $root 'TeamSpeak.Overlay_1.1.0_x64-setup.exe'
$plugin = Join-Path $root 'ts_overlay_bridge.ts3_plugin'
$manifest = Join-Path $root 'SHA256SUMS.txt'
function Get-Sha([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
$installerHash = '83c9bfa9020efd3cd8eff199a883a163a7c1be6fb5ee13d2f5afaff357b84ccb'
$pluginHash = '303f65e7bc5bd00a476f163d4fc71a1698f7dab445b5e3d8a616de6ad4b5154f'
$exeHash = '397b7d935aa1be71a47eb6815b31e011e7fb3ac37d8ca349a27e311dc6ab4642'
$items = Get-Content -LiteralPath $manifest
if (@($items).Count -ne 2 -or
    $items -cnotcontains "$installerHash  src-tauri/target/release/bundle/nsis/TeamSpeak Overlay_1.1.0_x64-setup.exe" -or
    $items -cnotcontains "$pluginHash  ts3-plugin/ts_overlay_bridge.ts3_plugin" -or
    (Get-Sha $manifest) -cne '0acab6d90e17f97c2d84ea3e271b1891a29cd7e5e826eef08dfa3bf52bf8e7a4' -or
    (Get-Sha $installer) -cne $installerHash -or (Get-Sha $plugin) -cne $pluginHash) {
    throw 'RC 发布资产或清单不匹配'
}
$extract = Join-Path $root ('verified-' + [guid]::NewGuid().ToString('N'))
& $SevenZip e -y -spd "-o$extract" $installer 'teamspeak-overlay.exe' 'ts3-plugin/ts_overlay_bridge.ts3_plugin' | Out-Null
if ($LASTEXITCODE -ne 0) { throw '从 RC 安装包提取文件失败' }
$exe = Join-Path $extract 'teamspeak-overlay.exe'
if ((Get-Sha $exe) -cne $exeHash -or
    (Get-Sha (Join-Path $extract 'ts_overlay_bridge.ts3_plugin')) -cne $pluginHash) {
    throw 'RC 安装包内程序或插件不匹配'
}
[pscustomobject]@{ Tag=$tag; Commit=$commit; InstallerSHA256=$installerHash; PluginSHA256=$pluginHash; ExeSHA256=$exeHash; VerifiedExe=$exe }
