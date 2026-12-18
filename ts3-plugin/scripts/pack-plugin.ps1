[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$pluginRoot = Split-Path -Parent $PSScriptRoot
$buildDir = Join-Path $pluginRoot 'build'
$manifestPath = Join-Path $pluginRoot 'package.ini'
$dllName = 'ts_overlay_bridge_win64.dll'
$dllPath = Join-Path (Join-Path $buildDir 'Release') $dllName
$dllEntryName = "plugins/$dllName"
$packagePath = Join-Path $pluginRoot 'ts_overlay_bridge.ts3_plugin'

if (-not (Test-Path -LiteralPath $dllPath -PathType Leaf)) {
    throw "Release DLL not found. Build first with cmake --build ts3-plugin/build --config Release."
}

$dumpbinPath = (Get-Content -LiteralPath (Join-Path $buildDir 'dumpbin-path.txt') -Raw).Trim()
if (-not (Test-Path -LiteralPath $dumpbinPath -PathType Leaf)) {
    throw "MSVC dumpbin.exe not found at '$dumpbinPath'. Reconfigure the plugin with Visual Studio Build Tools."
}

function Invoke-Dumpbin([string]$Option, [string]$Path) {
    $output = & $dumpbinPath /NOLOGO $Option $Path
    if ($LASTEXITCODE -ne 0) {
        throw "dumpbin $Option failed with exit code ${LASTEXITCODE}: $($output -join [Environment]::NewLine)"
    }
    $output
}

function Test-PluginDll([string]$Path) {
    $headers = Invoke-Dumpbin /HEADERS $Path
    if (-not ($headers -match '^\s*File Type: DLL\s*$') -or
        -not ($headers -match '^\s*8664 machine \(x64\)\s*$')) {
        throw 'The packaged binary must be a Windows x64 DLL.'
    }

    $requiredExports = @(
        'ts3plugin_name'
        'ts3plugin_version'
        'ts3plugin_apiVersion'
        'ts3plugin_author'
        'ts3plugin_description'
        'ts3plugin_setFunctionPointers'
        'ts3plugin_init'
        'ts3plugin_shutdown'
    )
    $exports = foreach ($line in (Invoke-Dumpbin /EXPORTS $Path)) {
        if ($line -cmatch '^\s*\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(ts3plugin_\w+)\s*$') {
            $Matches[1]
        }
    }
    foreach ($name in $requiredExports) {
        if ($exports -cnotcontains $name) {
            throw "Missing C ABI export: $name"
        }
    }

    $imports = foreach ($line in (Invoke-Dumpbin /IMPORTS $Path)) {
        if ($line -match '^\s*(\S+\.dll)\s*$') {
            $Matches[1]
        }
    }
    $dynamicCrt = $imports -match '^(api-ms-win-crt-.*|ucrtbase[d]?|msvcr\w*|msvcp\w*|vcruntime\w*|concrt\w*|vccorlib\w*)\.dll$'
    if ($dynamicCrt) {
        throw "Dynamic CRT imports found: $($dynamicCrt -join ', ')"
    }

    Write-Host "DLL validated: x64, $($requiredExports.Count) required exports, no dynamic CRT imports."
    Write-Host "Imported DLLs: $($imports -join ', ')"
}

function Test-PackageManifest([IO.Compression.ZipArchiveEntry]$Entry) {
    $entryStream = $Entry.Open()
    $buffer = [IO.MemoryStream]::new()
    try {
        $entryStream.CopyTo($buffer)
        $bytes = $buffer.ToArray()
        if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
            throw 'Root package.ini must be UTF-8 without a BOM.'
        }

        $strictUtf8 = [Text.UTF8Encoding]::new($false, $true)
        $manifest = $strictUtf8.GetString($bytes)
        if ([string]::IsNullOrWhiteSpace($manifest) -or $manifest.Contains([string][char]0)) {
            throw 'Root package.ini must contain UTF-8 manifest text.'
        }
    } finally {
        $buffer.Dispose()
        $entryStream.Dispose()
    }
}

$stageDir = Join-Path $buildDir ('pack-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $stageDir
$stagedPackage = Join-Path $stageDir 'package.zip'
$stagedDll = Join-Path $stageDir $dllName

try {
    $zip = [IO.Compression.ZipFile]::Open($stagedPackage, [IO.Compression.ZipArchiveMode]::Create)
    try {
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $manifestPath, 'package.ini')
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $dllPath, $dllEntryName)
    } finally {
        $zip.Dispose()
    }

    $zip = [IO.Compression.ZipFile]::OpenRead($stagedPackage)
    try {
        $manifestEntry = $zip.GetEntry('package.ini')
        $dllEntry = $zip.GetEntry($dllEntryName)
        if ($zip.Entries.Count -ne 2 -or $null -eq $manifestEntry -or $null -eq $dllEntry) {
            throw "Expected exactly two ZIP entries: root package.ini and $dllEntryName."
        }

        Test-PackageManifest $manifestEntry
        [IO.Compression.ZipFileExtensions]::ExtractToFile($dllEntry, $stagedDll)
    } finally {
        $zip.Dispose()
    }

    Test-PluginDll $stagedDll
    if ([IO.File]::Exists($packagePath)) {
        [IO.File]::Replace($stagedPackage, $packagePath, [NullString]::Value)
    } else {
        [IO.File]::Move($stagedPackage, $packagePath)
    }
    Write-Host "Package validated: UTF-8 without BOM, root package.ini and $dllEntryName."
    Write-Host "Created $packagePath"
} finally {
    Remove-Item -LiteralPath $stagedPackage, $stagedDll -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $stageDir
}
