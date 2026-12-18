[CmdletBinding()]
param(
    [switch]$StagePlugin
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$pluginName = 'ts_overlay_bridge.ts3_plugin'
$pluginPath = Join-Path $repoRoot "ts3-plugin/$pluginName"
$stagedPluginPath = Join-Path $repoRoot "src-tauri/resources/ts3-plugin/$pluginName"

function Get-ArtifactHash([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf) -or
        (Get-Item -LiteralPath $Path).Length -eq 0) {
        throw "Missing or empty release artifact: $Path"
    }
    # The Tauri hook can launch Windows PowerShell with PowerShell 7's module path.
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        $stream = [IO.File]::OpenRead($Path)
        try {
            [BitConverter]::ToString($sha256.ComputeHash($stream)).Replace('-', '').ToLowerInvariant()
        } finally {
            $stream.Dispose()
        }
    } finally {
        $sha256.Dispose()
    }
}

function Copy-PluginResource {
    if (-not (Test-Path -LiteralPath $pluginPath -PathType Leaf)) {
        throw "Missing $pluginName. Run scripts/release/build-release.ps1, or build the TS3 plugin and run ts3-plugin/scripts/pack-plugin.ps1 before bundling."
    }
    $expectedHash = Get-ArtifactHash $pluginPath
    if ((Test-Path -LiteralPath $stagedPluginPath -PathType Leaf) -and
        (Get-Item -LiteralPath $stagedPluginPath).Length -gt 0 -and
        (Get-ArtifactHash $stagedPluginPath) -ceq $expectedHash) {
        return
    }
    Copy-Item -LiteralPath $pluginPath -Destination $stagedPluginPath -Force
    if ((Get-ArtifactHash $stagedPluginPath) -cne $expectedHash) {
        throw 'The staged TS3 plugin differs from the standalone package.'
    }
}

if ($StagePlugin) {
    if ($env:TAURI_ENV_TARGET_TRIPLE -and $env:TAURI_ENV_TARGET_TRIPLE -cne 'x86_64-pc-windows-msvc') {
        throw "The release installer requires x86_64-pc-windows-msvc, got $env:TAURI_ENV_TARGET_TRIPLE."
    }
    Copy-PluginResource
    return
}

function Find-CMakeTools {
    $vswherePath = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $cmakeSubdir = 'Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin'
    $candidates = @(
        if (Test-Path -LiteralPath $vswherePath -PathType Leaf) {
            $installation = & $vswherePath -products Microsoft.VisualStudio.Product.BuildTools -version '[18.0,19.0)' -latest -requires Microsoft.VisualStudio.Component.VC.CMake.Project -property installationPath
            if ($LASTEXITCODE -eq 0 -and $installation) {
                Join-Path $installation $cmakeSubdir
            }
        }
        Join-Path 'D:/Program Files (x86)/Microsoft Visual Studio/18/BuildTools' $cmakeSubdir
    )
    foreach ($candidate in $candidates) {
        if ((Test-Path -LiteralPath (Join-Path $candidate 'cmake.exe') -PathType Leaf) -and
            (Test-Path -LiteralPath (Join-Path $candidate 'ctest.exe') -PathType Leaf)) {
            return $candidate
        }
    }
    throw 'Could not find cmake.exe and ctest.exe in Visual Studio 2026 Build Tools.'
}

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    Write-Host "> $Program $($Arguments -join ' ')"
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE."
    }
}

Push-Location -LiteralPath $repoRoot
try {
    $package = Get-Content -LiteralPath 'package.json' -Raw -Encoding UTF8 | ConvertFrom-Json
    $tauri = Get-Content -LiteralPath 'src-tauri/tauri.conf.json' -Raw -Encoding UTF8 | ConvertFrom-Json
    $cargo = Invoke-Checked cargo @('metadata', '--format-version', '1', '--no-deps', '--locked', '--manifest-path', 'src-tauri/Cargo.toml') | ConvertFrom-Json
    $appCrate = $cargo.packages | Where-Object name -CEQ $package.name
    $pluginVersion = (Select-String -LiteralPath 'ts3-plugin/package.ini' -Pattern '^Version\s*=\s*(\S+)\s*$').Matches.Groups[1].Value
    if ($tauri.version -cne $package.version -or $appCrate.version -cne $package.version -or
        $pluginVersion -cne $package.version) {
        throw 'The desktop and TS3 plugin release versions must match.'
    }
    if ($package.author -cne 'yhxglsa2016' -or ($appCrate.authors -join ',') -cne $package.author -or
        $tauri.bundle.publisher -cne $package.author) {
        throw 'The release author and publisher must be yhxglsa2016.'
    }

    $cmakeBin = Find-CMakeTools
    Invoke-Checked (Join-Path $cmakeBin 'cmake.exe') @('-S', 'ts3-plugin', '-B', 'ts3-plugin/build', '-G', 'Visual Studio 18 2026', '-A', 'x64')
    Invoke-Checked (Join-Path $cmakeBin 'cmake.exe') @('--build', 'ts3-plugin/build', '--config', 'Release')
    Invoke-Checked (Join-Path $cmakeBin 'ctest.exe') @('--test-dir', 'ts3-plugin/build', '-C', 'Release', '--output-on-failure', '--no-tests=error')
    & './ts3-plugin/scripts/pack-plugin.ps1'
    Copy-PluginResource
    Invoke-Checked pnpm @('exec', 'tauri', 'build', '--bundles', 'nsis')

    $releaseDir = Join-Path $cargo.target_directory 'release'
    $nsisDir = Join-Path $releaseDir 'bundle/nsis'
    $installerPath = Join-Path $nsisDir "$($tauri.productName)_$($tauri.version)_x64-setup.exe"
    $installerHash = Get-ArtifactHash $installerPath
    $installerMetadata = (Get-Item -LiteralPath $installerPath).VersionInfo
    if ($installerMetadata.ProductVersion -cne $package.version -or
        $installerMetadata.CompanyName -cne $package.author -or
        $installerMetadata.Comments -cne $package.description) {
        throw 'The NSIS executable version, publisher or description does not match the release metadata.'
    }
    $pluginHash = Get-ArtifactHash $pluginPath
    $releasePluginPath = Join-Path $releaseDir "ts3-plugin/$pluginName"
    if ((Get-ArtifactHash $releasePluginPath) -cne $pluginHash -or
        (Get-ArtifactHash $stagedPluginPath) -cne $pluginHash) {
        throw 'The application resource copies differ from the standalone TS3 plugin.'
    }

    $installerRelative = (Resolve-Path -LiteralPath $installerPath -Relative) -replace '^\.[/\\]', '' -replace '\\', '/'
    $checksumsPath = Join-Path $nsisDir 'SHA256SUMS.txt'
    @(
        "$installerHash  $installerRelative"
        "$pluginHash  ts3-plugin/$pluginName"
    ) | Set-Content -LiteralPath $checksumsPath -Encoding ascii

    Write-Host "TS3 plugin resource SHA-256 matches: $pluginHash"
    Write-Host "SHA-256 manifest (paths relative to the repository root): $checksumsPath"
    Get-Content -LiteralPath $checksumsPath
} finally {
    Pop-Location
}
