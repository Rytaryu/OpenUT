param(
    [string]$OpenUT = '.\openut.exe',
    [ValidateSet('SteamVR', 'Desktop', 'Disabled')]
    [string]$Case = 'SteamVR'
)

$ErrorActionPreference = 'Stop'

# Run the three cases separately with the same OpenUT binary. The shared replay
# writes temporary synthetic logs and cleans them up after each case.
Write-Host 'Expect the tracking startup notice on the desktop and no notification for the disconnect.'
switch ($Case) {
    'SteamVR' {
        Write-Host 'Start SteamVR first. Put on the headset before the first tracker reaches 19%.'
        Write-Host 'Look just below the center of view for the 19% battery notice. It should hide after about 10 seconds.'
        Write-Host 'Expect 19% in VR only. After it hides, exit SteamVR while OpenUT keeps running.'
        Write-Host 'Expect a 19% battery notice for the second tracker on the desktop only, then press Enter.'
    }
    'Desktop' {
        Write-Host 'Run with SteamVR closed, or exit SteamVR when the startup notice appears.'
        Write-Host 'The 19% battery notice should appear on the desktop only.'
    }
    'Disabled' {
        Write-Host 'Keep SteamVR running. This case turns off VR notifications in OpenUT.'
        Write-Host 'The 19% battery notice should appear only in the console.'
    }
}

& (Join-Path $PSScriptRoot 'windows-toast.ps1') -OpenUT $OpenUT -BatteryDelivery $Case
