[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$ClientId,
    [string]$ConfigPath,
    [string]$StateDirectory
)

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') {
    Write-Host 'Windows DPAPI is required for GitHub App sign-in.'
    exit 1
}
. (Join-Path $PSScriptRoot 'common.ps1')
$lock = $null
$failure = 'Cannot read the GitHub App configuration.'
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $StateDirectory = Get-DocsStateDirectory $StateDirectory
    $config = Read-DocsConfig -ConfigPath $ConfigPath -StateDirectory $StateDirectory
    if ($ClientId -cnotmatch '^[A-Za-z0-9._-]+$') { throw 'Invalid client ID.' }
    [void][IO.Directory]::CreateDirectory($StateDirectory)
    $failure = 'Cannot lock the runner state. Wait for the current run to finish.'
    $lock = Open-DocsLock $StateDirectory

    $failure = 'Cannot start GitHub device sign-in. Check the client ID and enable device flow.'
    $device = Invoke-DocsOAuth -Endpoint 'device/code' -Form @{ client_id = $ClientId }
    if ($device.device_code -cnotmatch '^[A-Za-z0-9._-]+$' -or $device.user_code -cnotmatch '^[A-Z0-9]{4}-[A-Z0-9]{4}$' -or
        [string]$device.expires_in -cnotmatch '^[1-9][0-9]{0,4}$' -or
        [string]$device.interval -cnotmatch '^[1-9][0-9]{0,3}$') {
        throw 'Invalid device grant.'
    }
    Write-Host ('Open https://github.com/login/device and enter this code: {0}' -f $device.user_code)

    $failure = 'GitHub sign-in was denied, timed out, or did not issue an expiring App token. Run login.ps1 again.'
    $interval = [Math]::Max(5, [int]$device.interval)
    $deadline = [DateTimeOffset]::UtcNow.AddSeconds([int]$device.expires_in)
    $record = $null
    while ([DateTimeOffset]::UtcNow.AddSeconds($interval) -lt $deadline) {
        Start-Sleep -Seconds $interval
        $reply = Invoke-DocsOAuth -Endpoint 'oauth/access_token' -Form @{
            client_id = $ClientId
            device_code = [string]$device.device_code
            grant_type = 'urn:ietf:params:oauth:grant-type:device_code'
        }
        if ($reply.error -eq 'authorization_pending') { continue }
        if ($reply.error -eq 'slow_down') { $interval += 5; continue }
        $record = New-DocsTokenRecord -Response $reply -ClientId $ClientId -AppId $config.appId
        break
    }
    if ($null -eq $record) { throw 'Device grant expired.' }

    $failure = 'Cannot confirm the Rytaryu account and the configured GitHub App installation on OpenUT.'
    Confirm-DocsGitHubApp -Token $record.accessToken -AppId $config.appId
    $failure = 'Cannot save the encrypted token for this Windows user.'
    Save-DocsToken -StateDirectory $StateDirectory -Record $record
    Write-Host 'GitHub App sign-in complete. The encrypted token was saved for this Windows user.'
} catch {
    Write-Host $failure
    exit 1
} finally {
    if ($lock) { $lock.Dispose() }
}
