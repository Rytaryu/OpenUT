param(
    [string]$OpenUT = '.\openut.exe',
    [switch]$DesktopDisabled,
    [ValidateSet('Desktop', 'SteamVR', 'Disabled')]
    [string]$BatteryDelivery = 'Desktop'
)

$ErrorActionPreference = 'Stop'
$transition = $BatteryDelivery -eq 'SteamVR'
if ($transition -and !(Get-Process -Name vrserver -ErrorAction SilentlyContinue)) {
    throw 'Start SteamVR before running the SteamVR case.'
}
$exe = (Resolve-Path -LiteralPath $OpenUT).ProviderPath
$root = Join-Path ([IO.Path]::GetTempPath()) ("openut-toast-" + [Guid]::NewGuid())
$inputDir = Join-Path $root 'input'
$outputDir = Join-Path $root 'output'
$config = Join-Path $root 'config.toml'
$start = [DateTime]::UtcNow.AddMinutes(-1)
$log = Join-Path $inputDir ('ViveTrackerServer_{0:yyyyMMdd}.txt' -f $start)
$desktopEnabled = if ($DesktopDisabled) { 'false' } else { 'true' }
$steamVrEnabled = if ($BatteryDelivery -eq 'Disabled') { 'false' } else { 'true' }
$battery = '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::DeviceStatusToVHServer] [1] display index: {1}, device index: {2}, connected: 1, charging: 0, percentage: {3}, map status: 6, map state: 2, is host: 0, bIsConnectedOnUSB: 0'

New-Item -ItemType Directory -Path $inputDir | Out-Null
@"
[watch]
hub_process_names = ["powershell.exe", "pwsh.exe"]
poll_ms = 100
lateness_ms = 0

[notify]
desktop = $desktopEnabled
steamvr = $steamVrEnabled
"@ | Set-Content -LiteralPath $config -Encoding Ascii

@(
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO main] [1] Tracker Server Starts.' -f $start)
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (1), connection type: 1' -f $start.AddSeconds(1))
    ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (2), connection type: 1' -f $start.AddSeconds(2))
    ($battery -f $start.AddSeconds(3), 1, 2, 25)
) | Set-Content -LiteralPath $log -Encoding Ascii
if ($transition) {
    @(
        ('[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (3), connection type: 1' -f $start.AddSeconds(4))
        ($battery -f $start.AddSeconds(5), 2, 3, 25)
    ) | Add-Content -LiteralPath $log -Encoding Ascii
}

# Wait for the first summary so the synthetic failures arrive after catch-up.
$job = Start-Job -ArgumentList $log, $outputDir, $battery, $transition -ScriptBlock {
    param($log, $outputDir, $battery, $transition)
    $ErrorActionPreference = 'Stop'
    $summaries = Join-Path (Join-Path $outputDir 'summary') '*.json'
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while (!(Test-Path $summaries)) {
        if ([DateTime]::UtcNow -ge $deadline) {
            throw 'OpenUT did not finish reading the initial synthetic log.'
        }
        Start-Sleep -Milliseconds 200
    }

    # Append at real intervals so the watcher clock cannot collapse old timestamps.
    for ($n = 0; $n -lt 3; $n++) {
        if ($n -gt 0) {
            Start-Sleep -Seconds 8
        }
        '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 WARN OETServer::ProcessDeviceMsg] [1] Wifi info is not yet available.' -f [DateTime]::UtcNow |
            Add-Content -LiteralPath $log -Encoding Ascii
    }

    # Leave time for R1, the disconnect deadline, and a separate battery push.
    Start-Sleep -Seconds 12
    '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::RemoveTrackerCB] [1] Remove tracker (1), connection type: 1, power state:11' -f [DateTime]::UtcNow |
        Add-Content -LiteralPath $log -Encoding Ascii
    Start-Sleep -Seconds 8
    if ($transition -and !(Get-Process -Name vrserver -ErrorAction SilentlyContinue)) {
        throw 'SteamVR closed before the 19% battery sample.'
    }
    $battery -f [DateTime]::UtcNow, 1, 2, 19 | Add-Content -LiteralPath $log -Encoding Ascii

    if ($transition) {
        $deadline = [DateTime]::UtcNow.AddMinutes(2)
        while (Get-Process -Name vrserver -ErrorAction SilentlyContinue) {
            if ([DateTime]::UtcNow -ge $deadline) {
                throw 'SteamVR stayed open for two minutes after the 19% sample.'
            }
            Start-Sleep -Milliseconds 250
        }
        # Give the watcher time to observe even a missed OpenVR Quit event.
        Start-Sleep -Seconds 12
        $battery -f [DateTime]::UtcNow, 2, 3, 19 | Add-Content -LiteralPath $log -Encoding Ascii
    }
}

try {
    if ($BatteryDelivery -eq 'Desktop') {
        Write-Host 'SteamVR must be closed by the time the battery reaches 19%.'
    }
    Write-Host 'The console should show tracking startup and low battery (19%).'
    Write-Host 'A disconnect should be recorded in the summary without a notification.'
    Write-Host "Desktop notifications: $desktopEnabled. SteamVR notifications: $steamVrEnabled."
    if ($transition) {
        Write-Host 'After the 19% overlay hides, exit SteamVR within two minutes. Leave OpenUT running.'
        Write-Host 'Wait for the second 19% notice on the desktop about 12 seconds after SteamVR exits, then press Enter.'
    } else {
        Write-Host 'Wait for the 19% console notice (about 40 seconds) before pressing Enter.'
    }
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
    $expectedPushes = if ($transition) { 3 } else { 2 }
    if ($r1 -ne 1 -or $r4 -ne 1 -or $pushes -ne $expectedPushes) {
        throw "Expected R1=1, R4=1, and pushes=$expectedPushes. Actual: R1=$r1, R4=$r4, pushes=$pushes."
    }
    Write-Host "Summary verified: one startup fault, one disconnect, and $expectedPushes notices routed by OpenUT."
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
