[CmdletBinding()]
param(
    [ValidateSet('Idle','Active20','Large120')][string]$Scenario = 'Idle',
    [ValidateRange(1,86400)][int]$DurationSeconds = 30,
    [ValidateRange(1,1440)][int]$DurationMinutes,
    [ValidateRange(1,300)][int]$IntervalSeconds = 1,
    [ValidateRange(0,120)][int]$WarmupSeconds = 5,
    [int]$ProcessId,
    [string]$ExePath,
    [string]$OutputDirectory,
    [switch]$SampleLatency
)

$ErrorActionPreference = 'Stop'
if (!$ExePath) { $ExePath = Join-Path $PSScriptRoot '../../src-tauri/target/release/teamspeak-overlay.exe' }
if ($DurationMinutes) {
    if ($PSBoundParameters.ContainsKey('DurationSeconds')) { throw 'Specify one duration switch.' }
    $DurationSeconds = $DurationMinutes * 60
}
if ($IntervalSeconds -gt $DurationSeconds) { throw 'The sampling interval exceeds the duration.' }
if ($ProcessId -and $SampleLatency) { throw 'Enable latency when launching the test process.' }
if ($SampleLatency -and $Scenario -eq 'Idle') { throw 'Latency sampling requires a workload.' }
$instrument = !$ProcessId -and ($SampleLatency -or $Scenario -eq 'Large120')
if ($instrument -and ($DurationSeconds -gt 300 -or $DurationSeconds + $WarmupSeconds -gt 360)) {
    throw 'Limit instrumented runs to 300 seconds and 360 seconds including warmup. Disable instrumentation for long runs.'
}
$node = (Get-Command node.exe -ErrorAction Stop).Source
. (Join-Path $PSScriptRoot 'process-tree.ps1')
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path ([IO.Path]::GetTempPath()) "overlay-perf-$([guid]::NewGuid().ToString('N'))"
}
$directory = $PSCmdlet.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $directory) { throw 'Specify a new output directory for each run.' }
$null = New-Item -ItemType Directory -Path $directory
$csv = Join-Path $directory 'process.csv'
$perfFile = Join-Path $directory 'pipeline.csv'
$perfProfile = Join-Path $directory 'profile'
$app = $null
$load = $null

function Wait-Until($Condition, [int]$TimeLimit, [string]$Failure) {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 100
    } while ($deadline.Elapsed.TotalSeconds -lt $TimeLimit)
    throw $Failure
}

function Start-TestApp {
    if (Get-Process teamspeak-overlay -ErrorAction SilentlyContinue) {
        throw 'Close the existing overlay before launching an isolated instance, or use -ProcessId to attach.'
    }
    $run = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    if ($run) {
        try {
            if ($run.GetValueNames() -contains 'TeamSpeakOverlay') {
                throw 'Use a test Windows user without the TeamSpeak Overlay startup entry, or attach to the running app.'
            }
        } finally { $run.Dispose() }
    }
    $resolved = (Resolve-Path -LiteralPath $ExePath).Path
    if ([IO.Path]::GetFileName($resolved) -ine 'teamspeak-overlay.exe') {
        throw 'Specify a Release teamspeak-overlay.exe.'
    }
    $appDataDir = Join-Path $perfProfile 'TeamSpeakOverlay'
    $null = New-Item -ItemType Directory -Path $appDataDir -Force
    $bridge = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $ts6 = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    try {
        $bridge.Start()
        $ts6.Start()
        @{
            schemaVersion = 0
            dataSource = @{ mode = 'ts3'; defaultPreferred = 'ts3'; ts3BridgePort = $bridge.LocalEndpoint.Port; ts6Port = $ts6.LocalEndpoint.Port }
            system = @{ minimizeToTrayOnClose = $false }
        } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $appDataDir 'config.json') -Encoding ascii
    } finally {
        $bridge.Stop()
        $ts6.Stop()
    }
    # Only the test process inherits these directories and the optional probe.
    $info = [Diagnostics.ProcessStartInfo]::new($resolved)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($resolved)
    $info.EnvironmentVariables['APPDATA'] = $perfProfile
    $info.EnvironmentVariables['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $perfProfile 'WebView2'
    $info.EnvironmentVariables.Remove('TS_OVERLAY_PERF_FILE')
    if ($instrument) { $info.EnvironmentVariables['TS_OVERLAY_PERF_FILE'] = $perfFile }
    [Diagnostics.Process]::Start($info)
}

function Start-BridgeLoad($App) {
    $ini = Join-Path $perfProfile 'TeamSpeakOverlay/ts3_bridge.ini'
    Wait-Until { if ($App.HasExited) { throw 'Release app exited during startup.' }; Test-Path -LiteralPath $ini } 20 'Bridge INI was not created.'
    $match = [regex]::Match([IO.File]::ReadAllText($ini), '\A\[bridge\]\r?\nport=(\d+)\r?\ntokenDpapi=([A-Za-z0-9+/=]+)\r?\n\z')
    if (!$match.Success) { throw 'Invalid isolated Bridge INI.' }
    $port = [int]$match.Groups[1].Value
    $listener = $null
    $listenerDeadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($App.HasExited) { throw 'Release app exited during startup.' }
        $listener = Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort $port -State Listen -ErrorAction SilentlyContinue |
            Where-Object { $_.OwningProcess -eq $App.Id } |
            Select-Object -First 1
        if ($listener) { break }
        Start-Sleep -Milliseconds 100
    } while ($listenerDeadline.Elapsed.TotalSeconds -lt 5)
    if (!$listener) { throw 'The isolated app does not own its Bridge port.' }
    Add-Type -AssemblyName System.Security
    $key = [Security.Cryptography.ProtectedData]::Unprotect(
        [Convert]::FromBase64String($match.Groups[2].Value), $null,
        [Security.Cryptography.DataProtectionScope]::CurrentUser
    )
    try {
        if ($key.Length -ne 32) { throw 'Invalid isolated Bridge key.' }
        $info = [Diagnostics.ProcessStartInfo]::new($node)
        $info.Arguments = '"{0}" {1} {2} "{3}"' -f (Join-Path $PSScriptRoot 'bridge-load.mjs'), $port, $Scenario, $directory
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $worker = [Diagnostics.Process]::Start($info)
        try {
            $worker.StandardInput.WriteLine([Convert]::ToBase64String($key))
            $worker.StandardInput.Close()
            return $worker
        } catch {
            if (!$worker.HasExited) { $worker.Kill() }
            $worker.Dispose()
            throw
        }
    } finally {
        [Array]::Clear($key, 0, $key.Length)
    }
}

try {
    $app = if ($ProcessId) { Get-Process -Id $ProcessId } else { Start-TestApp }
    if ($app.ProcessName -ine 'teamspeak-overlay') { throw 'PID must identify teamspeak-overlay.exe.' }
    $appPath = $app.MainModule.FileName
    $appStart = $app.StartTime.ToUniversalTime()
    Wait-Until {
        if ($app.HasExited) { throw 'Release app exited during startup.' }
        [OverlayPerf.ProcessTree]::WebViewChildren($app.Id).Count -gt 0
    } 30 'No associated WebView2 process tree appeared.'
    if (!$ProcessId -and $Scenario -ne 'Idle') {
        $load = Start-BridgeLoad $app
        Wait-Until {
            if ($load.HasExited) { throw 'Synthetic Bridge load exited during startup.' }
            Test-Path -LiteralPath (Join-Path $directory 'ready')
        } 25 'Synthetic Bridge load did not become ready.'
    }
    if ($instrument -and !(Test-Path -LiteralPath $perfFile -PathType Leaf)) {
        throw 'The Release app did not create its performance capture.'
    }
    Write-Host "Warming up $Scenario, PID $($app.Id). Output: $directory"
    Start-Sleep -Seconds $WarmupSeconds
    $cpu = Get-CimInstance Win32_Processor
    $os = Get-CimInstance Win32_OperatingSystem
    $windows = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    @{
        scenario = $Scenario
        source = if ($ProcessId) { 'attached' } elseif ($load) { 'isolated-bridge' } else { 'isolated-idle' }
        durationSeconds = $DurationSeconds
        intervalSeconds = $IntervalSeconds
        warmupSeconds = $WarmupSeconds
        instrumented = $instrument
        cpu = $cpu.Name -join '; '
        physicalCores = ($cpu | Measure-Object NumberOfCores -Sum).Sum
        logicalProcessors = [Environment]::ProcessorCount
        memoryBytes = [long]$os.TotalVisibleMemorySize * 1KB
        os = $os.Caption
        osVersion = "$($windows.DisplayVersion) $($windows.CurrentBuild).$($windows.UBR)"
        executableVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo($appPath).ProductVersion
        executableSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $appPath).Hash.ToLowerInvariant()
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $directory 'run.json') -Encoding UTF8

    Write-Host "Sampling $Scenario for $DurationSeconds seconds."
    $root = @{ Id = $app.Id; Start = $appStart; Stamp = [Diagnostics.Stopwatch]::GetTimestamp() }
    $capture = [Diagnostics.Stopwatch]::StartNew()
    $previous = $null
    $first = $null
    $next = 0
    do {
        if ($load -and $load.HasExited) { throw 'Synthetic Bridge load exited during sampling.' }
        $reading = Get-OverlayReading $root $previous
        if ($null -eq $first) { $first = $reading.Row.elapsed_s }
        $reading.Row | Export-Csv -LiteralPath $csv -Append -NoTypeInformation -Encoding UTF8
        $previous = $reading
        if ($reading.Row.elapsed_s - $first -ge $DurationSeconds) { break }
        $next = [Math]::Min($DurationSeconds + $first, $next + $IntervalSeconds)
        $sleepMs = [Math]::Ceiling(($next - $capture.Elapsed.TotalSeconds) * 1000)
        if ($sleepMs -gt 0) { Start-Sleep -Milliseconds $sleepMs }
    } while ($true)
    if ($load) {
        $null = New-Item -ItemType File -Path (Join-Path $directory 'stop')
        if (!$load.WaitForExit(15000) -or $load.ExitCode -ne 0) { throw 'Bridge load did not complete.' }
        # Allow already committed frame probes to arrive before taking the summary.
        if ($instrument) { Start-Sleep -Milliseconds 300 }
    }
    & $node (Join-Path $PSScriptRoot 'summarize.mjs') $directory
    if ($LASTEXITCODE -ne 0) { throw 'Performance summary failed.' }
    Write-Host "Completed. See $(Join-Path $directory 'summary.json')"
} finally {
    if ($load) {
        if (!$load.HasExited) { $load.Kill(); $load.WaitForExit() }
        $load.Dispose()
    }
    if ($app) {
        if (!$ProcessId -and !$app.HasExited) {
            if (!$app.CloseMainWindow() -or !$app.WaitForExit(5000)) {
                if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
            }
        }
        $app.Dispose()
    }
}
