[CmdletBinding(DefaultParameterSetName = 'Release')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Stage')]
    [switch]$StagePlugin,
    [Parameter(Mandatory, ParameterSetName = 'Plugin')]
    [switch]$PluginOnly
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
    $vswherePath = (Get-Command vswhere.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if (-not $vswherePath) {
        $vswherePath = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    }
    $cmakeSubdir = 'Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin'
    if (-not (Test-Path -LiteralPath $vswherePath -PathType Leaf)) {
        throw 'Could not find vswhere.exe to locate Visual Studio 2022 or 2026 Build Tools.'
    }
    $consoleEncoding = [Console]::OutputEncoding
    try {
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        $json = & $vswherePath -products '*' -version '[17.0,19.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -format json -utf8
        if ($LASTEXITCODE -ne 0) {
            throw 'vswhere.exe failed to enumerate Visual Studio installations.'
        }
        $installations = $json | Out-String | ConvertFrom-Json
    } finally {
        [Console]::OutputEncoding = $consoleEncoding
    }
    $generators = @{
        17 = 'Visual Studio 17 2022'
        18 = 'Visual Studio 18 2026'
    }
    $cmakeOnPath = Get-Command cmake.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $candidates = @(
        if ($cmakeOnPath) { Split-Path -Parent $cmakeOnPath.Source }
        foreach ($installation in $installations) {
            Join-Path $installation.installationPath $cmakeSubdir
        }
    ) | Select-Object -Unique

    # Keep the generator of an existing build tree when both toolsets are available.
    $buildCache = Get-Content -LiteralPath 'ts3-plugin/build/CMakeCache.txt' -ErrorAction SilentlyContinue
    $cachedGenerator = ($buildCache -match '^CMAKE_GENERATOR:INTERNAL=') -replace '^CMAKE_GENERATOR:INTERNAL=', ''
    foreach ($candidate in $candidates) {
        $cmake = Join-Path $candidate 'cmake.exe'
        $ctest = Join-Path $candidate 'ctest.exe'
        if (-not (Test-Path -LiteralPath $cmake -PathType Leaf) -or
            -not (Test-Path -LiteralPath $ctest -PathType Leaf)) {
            continue
        }
        $version = & $cmake --version | Select-Object -First 1
        if ($LASTEXITCODE -ne 0 -or $version -notmatch 'cmake version (\d+\.\d+)' -or
            [version]$Matches[1] -lt [version]'3.25') {
            continue
        }
        $help = & $cmake --help
        if ($LASTEXITCODE -ne 0) { continue }
        foreach ($installation in $installations) {
            $generator = $generators[([version]$installation.installationVersion).Major]
            if ((!$cachedGenerator -or $cachedGenerator -eq $generator) -and
                ($help -match "^\s*\*?\s*$([regex]::Escape($generator))\s*=")) {
                return @{ CMake = $cmake; CTest = $ctest; Generator = $generator }
            }
        }
    }
    throw 'Could not find compatible CMake/CTest 3.25+ and Visual Studio 2022/2026 x64 tools for ts3-plugin/build.'
}

function Find-SevenZip {
    $onPath = Get-Command 7z.exe, 7zz.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($onPath) { return $onPath.Source }
    $installations = Get-ItemProperty -LiteralPath @(
        'HKCU:/Software/7-Zip'
        'HKLM:/Software/7-Zip'
        'HKLM:/Software/WOW6432Node/7-Zip'
    ) -ErrorAction SilentlyContinue
    $directories = @(
        foreach ($installation in $installations) {
            $installation.Path
            $installation.Path64
        }
        Join-Path $env:ProgramFiles '7-Zip'
        Join-Path ${env:ProgramFiles(x86)} '7-Zip'
    )
    foreach ($directory in $directories) {
        if (-not $directory) { continue }
        $candidate = Join-Path $directory '7z.exe'
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    throw 'Could not find 7-Zip with NSIS support. Add 7z.exe to PATH.'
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

    $cmakeTools = Find-CMakeTools
    $releaseDir = Join-Path $cargo.target_directory 'release'
    $nsisDir = Join-Path $releaseDir 'bundle/nsis'
    $checksumsPath = Join-Path $nsisDir 'SHA256SUMS.txt'

    if (-not $PluginOnly) {
        $sevenZip = Find-SevenZip
    }
    Invoke-Checked $cmakeTools.CMake @('-S', 'ts3-plugin', '-B', 'ts3-plugin/build', '-G', $cmakeTools.Generator, '-A', 'x64')
    Invoke-Checked $cmakeTools.CMake @('--build', 'ts3-plugin/build', '--config', 'Release')
    Invoke-Checked $cmakeTools.CTest @('--test-dir', 'ts3-plugin/build', '-C', 'Release', '--output-on-failure', '--no-tests=error')
    if ($PluginOnly) {
        & './ts3-plugin/scripts/pack-plugin.ps1' -ValidateOnly
        return
    }
    if (Test-Path -LiteralPath $checksumsPath -PathType Leaf) {
        Remove-Item -LiteralPath $checksumsPath
    }
    & './ts3-plugin/scripts/pack-plugin.ps1'
    Copy-PluginResource
    Invoke-Checked pnpm @('exec', 'tauri', 'build', '--bundles', 'nsis')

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
    $extractDir = Join-Path ([IO.Path]::GetTempPath()) "teamspeak-overlay-nsis-$([guid]::NewGuid())"
    $embeddedPluginPath = Join-Path $extractDir $pluginName
    New-Item -ItemType Directory -Path $extractDir | Out-Null
    try {
        Invoke-Checked $sevenZip @('e', '-y', '-spd', "-o$extractDir", $installerPath, "ts3-plugin\$pluginName")
        if ((Get-ArtifactHash $embeddedPluginPath) -cne $pluginHash) {
            throw 'The TS3 plugin embedded in NSIS differs from the standalone package.'
        }
    } finally {
        if (Test-Path -LiteralPath $embeddedPluginPath -PathType Leaf) {
            Remove-Item -LiteralPath $embeddedPluginPath
        }
        [IO.Directory]::Delete($extractDir)
    }

    $installerRelative = (Resolve-Path -LiteralPath $installerPath -Relative) -replace '^\.[/\\]', '' -replace '\\', '/'
    $pluginRelative = "ts3-plugin/$pluginName"
    @(
        "$installerHash  $installerRelative"
        "$pluginHash  $pluginRelative"
    ) | Set-Content -LiteralPath $checksumsPath -Encoding ascii

    $manifest = @(Get-Content -LiteralPath $checksumsPath -Encoding ascii)
    if ($manifest.Count -ne 2 -or
        $manifest[0] -cne "$(Get-ArtifactHash $installerPath)  $installerRelative" -or
        $manifest[1] -cne "$(Get-ArtifactHash $pluginPath)  $pluginRelative") {
        throw 'SHA256SUMS.txt readback does not match the built artifacts.'
    }

    Write-Host "All four TS3 plugin copies match SHA-256: $pluginHash"
    Write-Host "SHA-256 manifest (paths relative to the repository root): $checksumsPath"
    $manifest
} finally {
    Pop-Location
}
