<#
OpenUT documentation role: the runner (D-100).

Run by Windows Task Scheduler on the owner's PC. No AI decides whether to
start: this script asks GitHub for open Issues and PRs that the owner created
and that carry the label role:docs, and starts the Antigravity CLI (agy) only
when there is one. It sends nothing to trackers or the dongle and touches only
its own folder (%LOCALAPPDATA%\OpenUT-docs) and the working clone.

Usage:  powershell -NoProfile -ExecutionPolicy Bypass -File docs-runner.ps1 [-DryRun]
  -DryRun  list what would be started, start nothing.
Exit codes: 0 done or nothing to do, 2 no token, 3 GitHub could not be read,
            4 the working clone could not be prepared, 5 agy failed.
#>
[CmdletBinding()]
param(
  [switch]$DryRun,
  [string]$ConfigPath = (Join-Path $env:LOCALAPPDATA 'OpenUT-docs\config.json')
)
# Native commands (git, agy) write progress to stderr; that must not stop the script.
$ErrorActionPreference = 'Continue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Join-Path $env:LOCALAPPDATA 'OpenUT-docs'
$logDir = Join-Path $root 'logs'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$logFile = Join-Path $logDir ((Get-Date -Format 'yyyyMMdd') + '.log')

function Write-Log([string]$Message) {
  $line = '{0} {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Message
  Add-Content -Path $logFile -Value $line -Encoding UTF8
  Write-Host $line
}

function Read-Config {
  $cfg = @{
    repo              = 'Rytaryu/OpenUT'
    owner             = 'Rytaryu'
    workdir           = 'C:\OpenUT-docs\OpenUT'
    model             = ''
    effort            = 'high'
    timeoutMinutes    = 40
    maxAttemptsPerDay = 3
  }
  if (Test-Path $ConfigPath) {
    $file = Get-Content -Raw -Encoding UTF8 -Path $ConfigPath | ConvertFrom-Json
    foreach ($key in @($cfg.Keys)) {
      if ($file.PSObject.Properties.Name -contains $key) { $cfg[$key] = $file.$key }
    }
  }
  return $cfg
}

function Get-Json([string]$Uri, [hashtable]$Headers) {
  $response = Invoke-WebRequest -UseBasicParsing -Uri $Uri -Headers $Headers
  return ($response.Content | ConvertFrom-Json)
}

function Invoke-Runner {
  $cfg = Read-Config

  $tokenFile = Join-Path $root 'token.dpapi'
  if (-not (Test-Path $tokenFile)) { Write-Log 'no token: run login.ps1 first'; $script:ExitCode = 2; return }
  try {
    $secure = Get-Content -Path $tokenFile | ConvertTo-SecureString
    $token = (New-Object System.Net.NetworkCredential('', $secure)).Password
  } catch { Write-Log 'the saved token could not be read: run login.ps1 again'; $script:ExitCode = 2; return }

  $headers = @{
    Authorization          = ('Bearer {0}' -f $token)
    Accept                 = 'application/vnd.github+json'
    'X-GitHub-Api-Version' = '2022-11-28'
    'User-Agent'           = 'openut-docs-runner'
  }
  $api = 'https://api.github.com/repos/{0}' -f $cfg.repo

  # The whole team stops while docs/project/PAUSED exists on main.
  try {
    Invoke-WebRequest -UseBasicParsing -Uri ($api + '/contents/docs/project/PAUSED') -Headers $headers | Out-Null
    Write-Log 'PAUSED: skip'
    $script:ExitCode = 0; return
  } catch {
    $status = 0
    if ($_.Exception.Response) { $status = [int]$_.Exception.Response.StatusCode }
    if ($status -ne 404) { Write-Log ('cannot read the PAUSED state (HTTP {0})' -f $status); $script:ExitCode = 3; return }
  }

  try {
    $found = Get-Json ($api + '/issues?state=open&labels=role:docs&per_page=50') $headers
    $user = Get-Json 'https://api.github.com/user' $headers
  } catch { Write-Log ('cannot read GitHub: {0}' -f $_.Exception.Message); $script:ExitCode = 3; return }

  # Only what the owner's account created is a request (the repository is public).
  $items = @()
  foreach ($item in $found) { if ($item -and $item.user.login -eq $cfg.owner) { $items += $item } }
  if ($items.Count -eq 0) { Write-Log 'no work'; $script:ExitCode = 0; return }

  # A stop against a loop: an item that stays labelled is started at most N times a day.
  $stateFile = Join-Path $root 'attempts.json'
  $state = @{}
  if (Test-Path $stateFile) {
    try {
      $saved = Get-Content -Raw -Path $stateFile | ConvertFrom-Json
      foreach ($p in $saved.PSObject.Properties) { $state[$p.Name] = @($p.Value) }
    } catch { $state = @{} }
  }
  $cut = (Get-Date).AddHours(-24)
  $todo = @()
  foreach ($item in $items) {
    $key = [string]$item.number
    $recent = @()
    foreach ($stamp in @($state[$key])) { if ($stamp -and ([datetime]$stamp -gt $cut)) { $recent += [string]$stamp } }
    $state[$key] = $recent
    if ($recent.Count -lt [int]$cfg.maxAttemptsPerDay) { $todo += $item }
  }
  $numbers = ($items | ForEach-Object { '#' + $_.number }) -join ' '
  if ($todo.Count -eq 0) { Write-Log ('work exists ({0}) but every item reached the daily limit of starts: skip' -f $numbers); $script:ExitCode = 0; return }
  $todoNumbers = ($todo | ForEach-Object { '#' + $_.number }) -join ' '

  if ($DryRun) { Write-Log ('dry run: would start agy for {0}' -f $todoNumbers); $script:ExitCode = 0; return }

  # The working clone. Git authenticates with the role's token through a header
  # that exists only in this process and its children, so no credential helper
  # of this PC (the owner's own sign-in) is ever asked.
  $workdir = [string]$cfg.workdir
  if (-not (Test-Path (Join-Path $workdir '.git'))) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $workdir) | Out-Null
    & git clone ('https://github.com/{0}.git' -f $cfg.repo) $workdir | Out-Host
    if ($LASTEXITCODE -ne 0) { Write-Log 'git clone failed'; $script:ExitCode = 4; return }
  }
  $basic = [Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes(('x-access-token:{0}' -f $token)))
  $env:GIT_CONFIG_COUNT = '1'
  $env:GIT_CONFIG_KEY_0 = 'http.https://github.com/.extraheader'
  $env:GIT_CONFIG_VALUE_0 = ('AUTHORIZATION: basic {0}' -f $basic)
  $env:GIT_TERMINAL_PROMPT = '0'
  $env:GH_TOKEN = $token
  $env:GH_PROMPT_DISABLED = '1'

  & git -C $workdir config user.name $user.login | Out-Host
  & git -C $workdir config user.email ('{0}+{1}@users.noreply.github.com' -f $user.id, $user.login) | Out-Host
  # Work left uncommitted by an earlier run is kept in the stash, not discarded.
  & git -C $workdir stash push --include-untracked --message ('runner ' + (Get-Date -Format 'yyyyMMdd-HHmmss')) | Out-Null
  & git -C $workdir fetch origin main | Out-Host
  if ($LASTEXITCODE -ne 0) { Write-Log 'git fetch failed'; $script:ExitCode = 4; return }
  & git -C $workdir checkout main | Out-Host
  if ($LASTEXITCODE -ne 0) { Write-Log 'git checkout main failed'; $script:ExitCode = 4; return }
  & git -C $workdir merge --ff-only origin/main | Out-Host
  if ($LASTEXITCODE -ne 0) { Write-Log 'main of the working clone could not be fast-forwarded'; $script:ExitCode = 4; return }

  $promptFile = Join-Path $PSScriptRoot 'prompt.txt'
  $prompt = ((Get-Content -Raw -Encoding UTF8 -Path $promptFile) -replace '\s+', ' ').Trim()
  $agyArgs = @('-p', $prompt, '--effort', [string]$cfg.effort, '--mode', 'auto',
               '--print-timeout', ('{0}m' -f [int]$cfg.timeoutMinutes), '--output-format', 'text')
  if ($cfg.model) { $agyArgs += @('--model', [string]$cfg.model) }

  $now = (Get-Date).ToString('o')
  foreach ($item in $todo) { $key = [string]$item.number; $state[$key] = @($state[$key]) + $now }
  ($state | ConvertTo-Json -Depth 4) | Set-Content -Path $stateFile -Encoding UTF8

  $runLog = Join-Path $logDir ((Get-Date -Format 'yyyyMMdd-HHmmss') + '-agy.log')
  Write-Log ('start agy for {0} (log: {1})' -f $todoNumbers, (Split-Path -Leaf $runLog))
  Push-Location $workdir
  try {
    & agy @agyArgs 2>&1 | Out-File -FilePath $runLog -Encoding UTF8
    $code = $LASTEXITCODE
  } finally { Pop-Location }
  Write-Log ('agy ended with exit code {0}' -f $code)
  if ($code -ne 0) { $script:ExitCode = 5; return }
  $script:ExitCode = 0; return
}

# One run at a time. A lock older than the time limit plus a margin is stale.
$lock = Join-Path $root 'runner.lock'
$limit = [int](Read-Config).timeoutMinutes + 10
if ((Test-Path $lock) -and (((Get-Date) - (Get-Item $lock).LastWriteTime).TotalMinutes -lt $limit)) {
  Write-Log 'another run is in progress: skip'
  exit 0
}
Set-Content -Path $lock -Value $PID
$script:ExitCode = 1
try { Invoke-Runner | Out-Host } catch { Write-Log ('runner error: {0}' -f $_.Exception.Message) } finally { Remove-Item -Force -Path $lock -ErrorAction SilentlyContinue }
exit $script:ExitCode
