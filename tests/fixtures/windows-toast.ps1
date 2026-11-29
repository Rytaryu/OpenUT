param(
    [string]$OpenUT = '.\openut.exe',
    [switch]$DesktopDisabled
)

$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $OpenUT).ProviderPath
$root = Join-Path ([IO.Path]::GetTempPath()) ("openut-toast-" + [Guid]::NewGuid())
$inputDir = Join-Path $root 'input'
$outputDir = Join-Path $root 'output'
$config = Join-Path $root 'config.toml'
$start = [DateTime]::UtcNow.AddMinutes(-1)
$log = Join-Path $inputDir ('ViveTrackerServer_{0:yyyyMMdd}.txt' -f $start)
$enabled = if ($DesktopDisabled) { 'false' } else { 'true' }
$battery = '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::DeviceStatusToVHServer] [1] display index: 1, device index: 2, connected: 1, charging: 0, percentage: {1}, map status: 6, map state: 2, is host: 0, bIsConnectedOnUSB: 0'

New-Item -ItemType Directory -Path $inputDir | Out-Null
@"
[watch]
hub_process_names = ["powershell.exe", "pwsh.exe"]
poll_ms = 100
lateness_ms = 0

[notify]
desktop = $enabled
"@ | Set-Content -LiteralPath $config -Encoding Ascii

@(
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO main] [1] Tracker Server Starts.' -f $start)
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (1), connection type: 1' -f $start.AddSeconds(1))
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (2), connection type: 1' -f $start.AddSeconds(2))
    ($battery -f $start.AddSeconds(3), 25)
) | Set-Content -LiteralPath $log -Encoding Ascii

# Wait for the first summary so the synthetic failures arrive after catch-up.
$job = Start-Job -ArgumentList $log, $outputDir, $battery -ScriptBlock {
    param($log, $outputDir, $battery)
    $ErrorActionPreference = 'Stop'
    $summaries = Join-Path (Join-Path $outputDir 'summary') '*.json'
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while (!(Test-Path $summaries)) {
        if ([DateTime]::UtcNow -ge $deadline) {
            throw 'OpenUT did not finish reading the initial synthetic log.'
        }
        Start-Sleep -Milliseconds 200
    }

    $at = [DateTime]::UtcNow
    @(-16, -8, 0) | ForEach-Object {
        '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 WARN OETServer::ProcessDeviceMsg] [1] Wifi info is not yet available.' -f $at.AddSeconds($_)
    } | Add-Content -LiteralPath $log -Encoding Ascii

    # Leave time for R1, the disconnect deadline, and a separate battery push.
    Start-Sleep -Seconds 12
    '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::RemoveTrackerCB] [1] Remove tracker (1), connection type: 1, power state:11' -f [DateTime]::UtcNow |
        Add-Content -LiteralPath $log -Encoding Ascii
    Start-Sleep -Seconds 8
    $battery -f [DateTime]::UtcNow, 19 | Add-Content -LiteralPath $log -Encoding Ascii
}

try {
    Write-Host 'Expect two pushes: tracking startup, then low battery (19%).'
    Write-Host 'A disconnect should be recorded in the summary without a push.'
    Write-Host "Desktop notifications enabled: $enabled. Wait 25 seconds before pressing Enter."
    & $exe watch --log-dir $inputDir --config $config --data-dir $outputDir
    if ($LASTEXITCODE -ne 0) {
        throw "OpenUT exited with status $LASTEXITCODE."
    }
    $r1 = 0
    $r4 = 0
    $pushes = 0
    Get-ChildItem -LiteralPath (Join-Path $outputDir 'summary') -Filter '*.json' | ForEach-Object {
        $day = Get-Content -LiteralPath $_.FullName -Raw | ConvertFrom-Json
        $r1 += $day.detections.R1
        $r4 += $day.detections.R4
        $pushes += $day.pushes
    }
    if ($r1 -ne 1 -or $r4 -ne 1 -or $pushes -ne 2) {
        throw "Expected R1=1, R4=1, and pushes=2. Actual: R1=$r1, R4=$r4, pushes=$pushes."
    }
    Write-Host 'Verified one recorded disconnect and two pushes.'
}
finally {
    Stop-Job -Job $job
    try {
        Receive-Job -Job $job
    }
    finally {
        Remove-Job -Job $job
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
