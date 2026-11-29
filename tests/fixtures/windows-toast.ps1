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
) | Set-Content -LiteralPath $log -Encoding Ascii

# Wait for the first summary so the synthetic failures arrive after catch-up.
$job = Start-Job -ArgumentList $log, $outputDir -ScriptBlock {
    param($log, $outputDir)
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

    # Keep the pushes separate by exceeding the normal ten-second interval.
    Start-Sleep -Seconds 12
    '[{0:yyyy-MM-dd HH:mm:ss.fff} +0 0x1 INFO OETServer::RemoveTrackerCB] [1] Remove tracker (1), connection type: 1, power state:11' -f [DateTime]::UtcNow |
        Add-Content -LiteralPath $log -Encoding Ascii
}

try {
    Write-Host 'Watch for the tracking startup and disconnect messages, about 20 seconds apart.'
    Write-Host "Desktop notifications enabled: $enabled. Press Enter to stop OpenUT."
    & $exe watch --log-dir $inputDir --config $config --data-dir $outputDir
    if ($LASTEXITCODE -ne 0) {
        throw "OpenUT exited with status $LASTEXITCODE."
    }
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
