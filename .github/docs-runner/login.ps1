<#
OpenUT documentation role: sign in once (D-100).

Gets a user access token of the owner's account through the GitHub App of the
documentation role (device flow) and stores it for the runner, encrypted for
the current Windows user (DPAPI). Writing through the app keeps the owner's
own comments distinguishable from the role's comments.

Usage:  powershell -ExecutionPolicy Bypass -File login.ps1 -ClientId <client id of the GitHub App>
The token is never printed.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$ClientId,
  [string]$ExpectedLogin = 'Rytaryu'
)
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Join-Path $env:LOCALAPPDATA 'OpenUT-docs'
New-Item -ItemType Directory -Force -Path $root | Out-Null
$json = @{ Accept = 'application/json'; 'User-Agent' = 'openut-docs-runner' }

$device = Invoke-RestMethod -Method Post -Uri 'https://github.com/login/device/code' -Headers $json -Body @{ client_id = $ClientId }
if (-not $device.device_code) { throw 'GitHub did not return a device code. Check the client id and that device flow is enabled for the app.' }
Write-Host ''
Write-Host ('Open {0} in the browser and enter this code: {1}' -f $device.verification_uri, $device.user_code)
Write-Host ''
try { Start-Process $device.verification_uri } catch { }

$interval = [int]$device.interval
if ($interval -lt 5) { $interval = 5 }
$deadline = (Get-Date).AddSeconds([int]$device.expires_in)
$token = $null
while ((Get-Date) -lt $deadline) {
  Start-Sleep -Seconds $interval
  $reply = Invoke-RestMethod -Method Post -Uri 'https://github.com/login/oauth/access_token' -Headers $json -Body @{
    client_id   = $ClientId
    device_code = $device.device_code
    grant_type  = 'urn:ietf:params:oauth:grant-type:device_code'
  }
  if ($reply.access_token) { $token = $reply; break }
  if ($reply.error -eq 'authorization_pending') { continue }
  if ($reply.error -eq 'slow_down') { $interval += 5; continue }
  throw ('Sign-in failed: {0}' -f $reply.error)
}
if (-not $token) { throw 'The code expired before the sign-in was finished. Run this script again.' }

$api = @{ Authorization = ('Bearer {0}' -f $token.access_token); Accept = 'application/vnd.github+json'; 'User-Agent' = 'openut-docs-runner' }
$user = Invoke-RestMethod -Uri 'https://api.github.com/user' -Headers $api
if ($user.login -ne $ExpectedLogin) { throw ('Signed in as {0}, expected {1}. Nothing was saved.' -f $user.login, $ExpectedLogin) }

$secure = ConvertTo-SecureString $token.access_token -AsPlainText -Force
$secure | ConvertFrom-SecureString | Set-Content -Path (Join-Path $root 'token.dpapi') -Encoding ASCII
Write-Host ('Signed in as {0}. The token was saved for this Windows user.' -f $user.login)
if ($token.expires_in) {
  Write-Host ('WARNING: this token expires in {0} hours. Opt out of "User-to-server token expiration" in the optional features of the GitHub App, then run this script again.' -f [math]::Round([int]$token.expires_in / 3600, 1))
}
