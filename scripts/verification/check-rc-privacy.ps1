param(
    [switch]$SelfTest,
    [string]$ProfileDirectory = (Join-Path $env:APPDATA 'TeamSpeakOverlay'),
    [ValidateSet('unknown','complete')][string]$RotationCoverage = 'unknown'
)
$ErrorActionPreference = 'Stop'
# Keep the normalized names aligned with logging/redact.rs, plus sessionCookie
# from earlier acceptance profiles. Escaped quotes and key separators are recognized.
$keys = 'apikey','token','tokendpapi','clientproof','serverproof','authorization','secret',
    'password','passwd','privatekey','accesskey','accesstoken','refreshtoken','credential',
    'credentials','cookie','cookies','setcookie','xapikey','tsmbsession','lyricscredential','sessioncookie'
$uidNames = 'serveruid','serveruniqueidentifier','virtualserveruniqueidentifier','uniqueidentifier'
function Get-FieldPattern([string[]]$Names) {
    $variants = foreach ($name in $Names) { ($name.ToCharArray() -join '[-_]*') }
    "(?i)(?<![\w-])(?:$($variants -join '|'))(?:\\?[""'])?\s*[:=]\s*"
}
$uidField = Get-FieldPattern $uidNames
$secretField = Get-FieldPattern $keys
# Parse the value separately so quoting cannot backtrack around a redaction marker.
$valuePattern = '(?<quoted>\\?["''])(?<qvalue>.*?)(?:\\?["''])|(?<plain>[^\s,;}]+)'
function Test-UnmaskedField([string]$Body, [string]$Pattern) {
    foreach ($field in [regex]::Matches($Body, $Pattern)) {
        $tail = $Body.Substring($field.Index + $field.Length)
        $value = [regex]::Match($tail, "\A(?:$valuePattern)")
        if (!$value.Success) { continue }
        $raw = if ($value.Groups['quoted'].Success) { $value.Groups['qvalue'].Value } else { $value.Groups['plain'].Value }
        if ($raw -and $raw -notmatch '\A(?:<redacted>|\[redacted\]|\*{3,}|null)\z') { return $true }
    }
    return $false
}
if ($SelfTest) {
    foreach ($key in $keys) {
        foreach ($sample in @("$key=FAKE", ('"{0}":"FAKE"' -f $key), ('\"{0}\":\"FAKE\"' -f $key))) {
            if (!(Test-UnmaskedField $sample $secretField)) { throw "合成样本漏报，字段 $key" }
        }
    }
    foreach ($sample in @('apiKey="[REDACTED]"','\"token\":\"<redacted>\"','cookie=null','clientProof=***','password=""','"access_token":"[REDACTED]"','other_token_suffix=FAKE')) {
        if (Test-UnmaskedField $sample $secretField) { throw '合成遮蔽样本误报' }
    }
    if (!(Test-UnmaskedField '"server_uid":"TEST"' $uidField)) { throw '合成 UID 样本漏报' }
    'CHK-02 合成正反例通过'
    return
}

$config = Get-Item -LiteralPath (Join-Path $ProfileDirectory 'config.json')
$ini = Get-Item -LiteralPath (Join-Path $ProfileDirectory 'ts3_bridge.ini')
$logs = @(Get-ChildItem -LiteralPath (Join-Path $ProfileDirectory 'logs') -Recurse -File)
if (!$logs.Count) { throw '没有诊断日志' }
$known = [Collections.Generic.List[Security.SecureString]]::new()
try {
    do {
        $entry = Read-Host '输入测试对照值，空输入结束' -AsSecureString
        if ($entry.Length) { $known.Add($entry) } else { $entry.Dispose(); break }
    } while ($true)
    $structuralHits = $knownValueHits = 0
    foreach ($file in @($config) + $logs + @($ini)) {
        $inputFile = [IO.File]::Open($file.FullName, 'Open', 'Read', ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            $reader = [IO.StreamReader]::new($inputFile)
            try { $body = $reader.ReadToEnd() } finally { $reader.Dispose() }
        } finally { $inputFile.Dispose() }
        if (Test-UnmaskedField $body $uidField) { $structuralHits++ }
        if ($file -eq $config -and $body -match $secretField) { $structuralHits++ }
        if ($file -in $logs -and (Test-UnmaskedField $body $secretField)) { $structuralHits++ }
        if ($file -eq $ini -and $body -notmatch '\A\[bridge\]\r?\nport=\d+\r?\ntokenDpapi=[A-Za-z0-9+/]+={0,2}\r?\n\z') { $structuralHits++ }
        foreach ($secret in $known) {
            $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
            try {
                $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
                $json = ConvertTo-Json -InputObject $plain -Compress
                $escaped = $json.Substring(1, $json.Length - 2)
                if ($body.Contains($plain) -or $body.Contains($escaped)) { $knownValueHits++ }
            } finally {
                [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr)
                $plain = $json = $escaped = $null
            }
        }
        $body = $null
    }
    [pscustomobject]@{
        ConfigFiles = 1; IniFiles = 1; LogFiles = $logs.Count; KnownValues = $known.Count
        StructuralHits = $structuralHits; KnownValueHits = $knownValueHits
        Structure = if ($structuralHits) { 'FAIL' } else { 'PASS' }
        KnownValueCoverage = if (!$known.Count) { 'incomplete' } elseif ($knownValueHits) { 'FAIL' } else { 'PASS-for-supplied-values' }
        RotationCoverage = $RotationCoverage
    }
    if ($structuralHits -or $knownValueHits) { throw '发现疑似隐私边界异常，请在本机脱敏确认' }
} finally { foreach ($secret in $known) { $secret.Dispose() } }
