[CmdletBinding()]
param(
    [switch]$DryRun,
    [string]$ConfigPath,
    [string]$StateDirectory
)

. (Join-Path $PSScriptRoot 'common.ps1')
$DocsRole = 'ドキュメント担当'
$DocsSignature = '— ドキュメント担当 (Gemini 4 Hydrogen)'
$DocsWithdrawal = '手を引きました'

function Write-DocsLog([string]$StateDirectory, [string]$Status, [int[]]$Numbers, [int]$ChildExit) {
    $now = [DateTimeOffset]::UtcNow
    $logDirectory = Join-Path $StateDirectory 'logs'
    [void][IO.Directory]::CreateDirectory($logDirectory)
    $path = Join-Path $logDirectory ($now.ToString('yyyyMMdd') + '.log')
    $message = '{0} {1}' -f $now.ToString('o'), $Status
    if ($Numbers) { $message += ' numbers=' + ($Numbers -join ',') }
    if ($PSBoundParameters.ContainsKey('ChildExit')) { $message += ' exit=' + $ChildExit }
    [IO.File]::AppendAllText($path, $message + [Environment]::NewLine, [Text.Encoding]::ASCII)
    Write-Host $message
}

function Get-DocsGitHubPages([string]$Path, [string]$Token) {
    $separator = '?'
    if ($Path.Contains('?')) { $separator = '&' }
    for ($page = 1; ; $page++) {
        # Invoke-RestMethod can return a single array object in Windows PowerShell.
        $response = Invoke-DocsGitHub -Path ('{0}{1}per_page=100&page={2}' -f $Path, $separator, $page) -Token $Token
        $items = [array]$response
        foreach ($item in $items) { if ($null -ne $item) { $item } }
        if ($items.Count -lt 100) { break }
    }
}

function Test-DocsAppComment($Comment, [long]$AppId) {
    return ((Test-DocsOwner $Comment.user) -and $Comment.performed_via_github_app.id -eq $AppId)
}

function Test-DocsClaim($Comments, [long]$AppId, [DateTimeOffset]$Now) {
    $cutoff = $Now.AddHours(-3)
    $claimed = $false
    foreach ($comment in $Comments) {
        if (-not (Test-DocsAppComment $comment $AppId)) { continue }
        $lines = ([string]$comment.body).TrimEnd() -split '\r?\n'
        if ($lines[0] -match ('^着手:[ \t]*' + $DocsRole + '([ \t]|$)')) {
            if ($lines[-1] -ne $DocsWithdrawal -and [DateTimeOffset]$comment.created_at -ge $cutoff) {
                $claimed = $true
            }
        } elseif ($lines[-1] -ceq $DocsSignature) {
            $claimed = $false
        }
    }
    return $claimed
}

function Read-DocsAttempts([string]$Path, [DateTimeOffset]$Now) {
    $state = @{}
    if (-not [IO.File]::Exists($Path)) { return $state }
    $entries = [IO.File]::ReadAllText($Path) | ConvertFrom-Json
    if ($entries -isnot [pscustomobject]) { throw 'Invalid attempts record.' }
    $cutoff = $Now.AddHours(-24)
    foreach ($property in $entries.PSObject.Properties) {
        if ($property.Name -cnotmatch '^[1-9][0-9]*$' -or $property.Value -isnot [array]) {
            throw 'Invalid attempts entry.'
        }
        $recent = @(foreach ($stamp in $property.Value) {
            if ($null -eq $stamp) { throw 'Invalid attempt time.' }
            $time = [DateTimeOffset]$stamp
            if ($time -gt $cutoff) { $time.ToUniversalTime().ToString('o') }
        })
        if ($recent.Count -gt 0) { $state[$property.Name] = $recent }
    }
    return $state
}

function Get-DocsChildEnvironment([string]$Directory, [string]$Token) {
    # Keep ordinary Windows paths and the Antigravity profile. Do not inherit
    # Git or GitHub overrides, secrets, tracing, or shell startup variables.
    $environment = @{}
    foreach ($name in @('ALLUSERSPROFILE', 'APPDATA', 'ComSpec', 'HOMEDRIVE', 'HOMEPATH', 'LANG', 'LC_ALL',
        'LOCALAPPDATA', 'OS', 'Path', 'PATHEXT', 'PROCESSOR_ARCHITECTURE', 'ProgramData', 'ProgramFiles',
        'ProgramFiles(x86)', 'ProgramW6432', 'SystemDrive', 'SystemRoot', 'TEMP', 'TMP', 'USERPROFILE', 'windir')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($null -ne $value) { $environment[$name] = $value }
    }
    $blankConfig = Join-Path $Directory 'empty.gitconfig'
    [IO.File]::WriteAllText($blankConfig, '')
    $emptyDirectory = Join-Path $Directory 'empty-git'
    [void][IO.Directory]::CreateDirectory($emptyDirectory)
    $ghDirectory = Join-Path $Directory 'gh'
    [void][IO.Directory]::CreateDirectory($ghDirectory)

    $environment.GH_CONFIG_DIR = $ghDirectory
    $environment.GH_HOST = 'github.com'
    $environment.GH_REPO = $DocsRepo
    $environment.GH_TOKEN = $Token
    $environment.GH_PROMPT_DISABLED = '1'
    $environment.GIT_CONFIG_NOSYSTEM = '1'
    $environment.GIT_CONFIG_SYSTEM = $blankConfig
    $environment.GIT_CONFIG_GLOBAL = $blankConfig
    $environment.GIT_TERMINAL_PROMPT = '0'
    $environment.GIT_PROTOCOL_FROM_USER = '0'
    $basic = [Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes('x-access-token:' + $Token))
    $gitConfig = [ordered]@{
        'credential.helper' = ''
        'core.hooksPath' = $emptyDirectory
        'init.templateDir' = $emptyDirectory
        'http.followRedirects' = 'false'
        ('http.https://github.com/{0}.git.extraHeader' -f $DocsRepo) = 'Authorization: Basic ' + $basic
        'protocol.allow' = 'never'
        'protocol.https.allow' = 'always'
        'user.name' = $DocsOwner
        'user.email' = ('{0}+{1}@users.noreply.github.com' -f $DocsOwnerId, $DocsOwner)
    }
    $index = 0
    foreach ($key in $gitConfig.Keys) {
        $environment['GIT_CONFIG_KEY_' + $index] = $key
        $environment['GIT_CONFIG_VALUE_' + $index] = $gitConfig[$key]
        $index++
    }
    $environment.GIT_CONFIG_COUNT = [string]$index
    return $environment
}

function Resolve-DocsExecutable([string]$Name, [string]$Default) {
    if (-not $Name) { $Name = $Default }
    if ($env:OS -eq 'Windows_NT' -and [IO.Path]::GetExtension($Name) -ne '.exe') {
        throw 'Configure a native Windows .exe executable.'
    }
    if ([IO.Path]::IsPathRooted($Name)) {
        # A missing absolute executable is reported by the spawn stage.
        return [IO.Path]::GetFullPath($Name)
    }
    if ($Name -notmatch '^[A-Za-z0-9_-]+(?:\.exe)?$') { throw 'Invalid executable name.' }
    return (Get-Command -Name $Name -CommandType Application -ErrorAction Stop | Select-Object -First 1).Path
}

function ConvertTo-DocsCommandLine([string[]]$Arguments) {
    # ProcessStartInfo.ArgumentList is unavailable on Windows PowerShell 5.1.
    $quoted = foreach ($argument in $Arguments) {
        '"' + ($argument -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
    }
    return ($quoted -join ' ')
}

function Stop-DocsChild([Diagnostics.Process]$Child) {
    if ($env:OS -eq 'Windows_NT' -and -not $Child.HasExited) {
        # Find taskkill without PATH and do not pass the GitHub credentials.
        try {
            $taskkill = New-Object Diagnostics.ProcessStartInfo
            $taskkill.FileName = Join-Path ([Environment]::SystemDirectory) 'taskkill.exe'
            $taskkill.Arguments = '/PID {0} /T /F' -f $Child.Id
            $taskkill.UseShellExecute = $false
            $taskkill.CreateNoWindow = $true
            $taskkill.RedirectStandardOutput = $true
            $taskkill.RedirectStandardError = $true
            $taskkill.EnvironmentVariables.Clear()
            $taskkill.EnvironmentVariables['SystemRoot'] = $env:SystemRoot
            $killer = [Diagnostics.Process]::Start($taskkill)
            try {
                $null = $killer.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
                $null = $killer.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
                if (-not $killer.WaitForExit(15000)) {
                    $killer.Kill()
                    $killer.WaitForExit()
                }
            } finally {
                $killer.Dispose()
            }
        } catch {
            # Fall back to terminating the known child if taskkill is unavailable.
        }
    }
    if (-not $Child.HasExited) {
        $Child.Kill()
        $Child.WaitForExit()
    }
}

function Invoke-DocsChild([string]$Path, [string[]]$Arguments, [string]$WorkingDirectory, [hashtable]$Environment,
    [int]$TimeoutSeconds = 120) {
    $startInfo = New-Object Diagnostics.ProcessStartInfo
    $startInfo.FileName = $Path
    $startInfo.Arguments = ConvertTo-DocsCommandLine $Arguments
    $startInfo.WorkingDirectory = $WorkingDirectory
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardInput = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.EnvironmentVariables.Clear()
    foreach ($key in $Environment.Keys) { $startInfo.EnvironmentVariables[$key] = $Environment[$key] }

    $child = New-Object Diagnostics.Process
    $started = $false
    try {
        $child.StartInfo = $startInfo
        $started = $child.Start()
        if (-not $started) { throw 'Cannot start process.' }
        $child.StandardInput.Close()
        # Drain both streams without materializing their contents in memory or logs.
        $null = $child.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
        $null = $child.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        if (-not $child.WaitForExit($TimeoutSeconds * 1000)) { return 124 }
        return $child.ExitCode
    } finally {
        try {
            if ($started -and -not $child.HasExited) { Stop-DocsChild $child }
        } finally {
            $child.Dispose()
        }
    }
}

function Invoke-DocsRunner([switch]$DryRun, [string]$ConfigPath, [string]$StateDirectory) {
    $ErrorActionPreference = 'Stop'
    $lock = $null
    $runDirectory = $null
    $selected = @()
    $failure = 'state-unavailable'
    $exitCode = 1
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $StateDirectory = Get-DocsStateDirectory $StateDirectory
        [void][IO.Directory]::CreateDirectory($StateDirectory)
        try {
            $lock = Open-DocsLock $StateDirectory
        } catch [IO.IOException] {
            # An open lock file stays on disk. Only the live handle excludes a run.
            return 0
        }

        $failure = 'config-invalid'
        $config = Read-DocsConfig -ConfigPath $ConfigPath -StateDirectory $StateDirectory
        if ([string]$config.model -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$') { throw 'Invalid model ID.' }
        $appId = [long]$config.appId

        $exitCode = 2
        $failure = 'token-unavailable'
        $token = Read-DocsToken -StateDirectory $StateDirectory -AppId $appId -DryRun:$DryRun
        if (-not $token) { throw 'No token.' }
        $failure = 'authentication-failed'
        Confirm-DocsGitHubApp -Token $token -AppId $appId

        $exitCode = 3
        $failure = 'github-read-failed'
        $pause = Invoke-DocsGitHub -Path ($DocsApi + '/contents/docs/project/PAUSED?ref=main') -Token $token -AllowNotFound
        if ($null -ne $pause) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'paused'
            return 0
        }
        $items = @(Get-DocsGitHubPages -Path ($DocsApi + '/issues?state=open&labels=role%3Adocs&sort=created&direction=asc') -Token $token)
        $now = [DateTimeOffset]::UtcNow
        $attemptsPath = Join-Path $StateDirectory 'attempts.json'
        $exitCode = 1
        $failure = 'attempts-invalid'
        $attempts = Read-DocsAttempts -Path $attemptsPath -Now $now

        $exitCode = 3
        $failure = 'github-read-failed'
        $existing = @{}
        foreach ($item in ($items | Sort-Object -Property @{ Expression = { [DateTimeOffset]$_.created_at } }, number)) {
            if ($item.state -ne 'open' -or -not (Test-DocsOwner $item.user) -or $item.labels.name -cnotcontains 'role:docs' -or
                [string]$item.number -cnotmatch '^[1-9][0-9]{0,8}$' -or $item.number -eq 1) { continue }
            $key = [string]$item.number
            if ($attempts.ContainsKey($key) -and $attempts[$key].Count -ge 3) { continue }
            $comments = @(Get-DocsGitHubPages -Path ($DocsApi + '/issues/' + $key + '/comments') -Token $token)
            if (Test-DocsClaim -Comments $comments -AppId $appId -Now $now) { continue }
            $selected += [int]$item.number
            $existing[$key] = @(foreach ($comment in $comments) { [long]$comment.id })
            if ($selected.Count -eq 2) { break }
        }
        if ($selected.Count -eq 0) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'no-work'
            return 0
        }
        if ($DryRun) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'dry-run' -Numbers $selected
            return 0
        }

        $exitCode = 4
        $failure = 'prepare-failed'
        $copyRoot = Join-Path $StateDirectory 'work'
        $runDirectory = Join-Path $copyRoot ([Guid]::NewGuid().ToString('N'))
        [void][IO.Directory]::CreateDirectory($runDirectory)
        $workingDirectory = Join-Path $runDirectory 'OpenUT'
        $environment = Get-DocsChildEnvironment -Directory $runDirectory -Token $token
        $nativeSuffix = if ($env:OS -eq 'Windows_NT') { '.exe' } else { '' }
        $gitPath = Resolve-DocsExecutable -Name $config.gitPath -Default ('git' + $nativeSuffix)
        $clone = @('clone', '--branch', 'main', '--no-tags', '--', ('https://github.com/{0}.git' -f $DocsRepo), $workingDirectory)
        $gitExit = Invoke-DocsChild -Path $gitPath -Arguments $clone -WorkingDirectory $runDirectory -Environment $environment
        if ($gitExit -ne 0) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'git-exit-failed' -Numbers $selected -ChildExit $gitExit
            return 4
        }
        # Main may have changed since the API read.
        if (Test-Path -LiteralPath (Join-Path $workingDirectory 'docs/project/PAUSED')) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'paused'
            return 0
        }

        $exitCode = 5
        $failure = 'agy-start-failed'
        $agyPath = Resolve-DocsExecutable -Name $config.agyPath -Default ('agy' + $nativeSuffix)
        $prompt = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'prompt.txt')).Trim()
        $issues = ($selected | ForEach-Object { '#' + $_ }) -join ', '
        $prompt += ' Selected numbers: ' + $issues + '.'
        $arguments = @('-p', $prompt, '--model', [string]$config.model, '--effort', 'high',
            '--mode', 'accept-edits', '--print-timeout', '40m')

        $exitCode = 1
        $failure = 'attempts-save-failed'
        $stamp = [DateTimeOffset]::UtcNow.ToString('o')
        foreach ($number in $selected) {
            $key = [string]$number
            $prior = @()
            if ($attempts.ContainsKey($key)) { $prior = $attempts[$key] }
            $attempts[$key] = $prior + $stamp
        }
        Write-DocsFile -Path $attemptsPath -Value ($attempts | ConvertTo-Json -Compress)
        Write-DocsLog -StateDirectory $StateDirectory -Status 'starting' -Numbers $selected

        $exitCode = 5
        $failure = 'agy-start-failed'
        $childExit = Invoke-DocsChild -Path $agyPath -Arguments $arguments -WorkingDirectory $workingDirectory -Environment $environment -TimeoutSeconds 2460
        if ($childExit -ne 0) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'agy-exit-failed' -Numbers $selected -ChildExit $childExit
            return 5
        }

        $exitCode = 3
        $failure = 'github-verification-failed'
        $unverified = @()
        foreach ($number in $selected) {
            $before = $existing[[string]$number]
            $comments = @(Get-DocsGitHubPages -Path ($DocsApi + '/issues/' + $number + '/comments') -Token $token)
            $new = @($comments | Where-Object {
                [long]$_.id -gt 0 -and [long]$_.id -notin $before -and (Test-DocsAppComment $_ $appId)
            })
            if ($new.Count -eq 0) { $unverified += $number }
        }
        if ($unverified.Count -gt 0) {
            Write-DocsLog -StateDirectory $StateDirectory -Status 'unverified' -Numbers $unverified -ChildExit $childExit
            return 5
        }
        Write-DocsLog -StateDirectory $StateDirectory -Status 'verified' -Numbers $selected -ChildExit $childExit
        return 0
    } catch {
        try {
            Write-DocsLog -StateDirectory $StateDirectory -Status $failure -Numbers $selected
        } catch {
            Write-Host $failure
        }
        return $exitCode
    } finally {
        if ($runDirectory -and [IO.Directory]::Exists($runDirectory)) {
            try { [IO.Directory]::Delete($runDirectory, $true) } catch { Write-Host 'work-cleanup-failed' }
        }
        if ($lock) { $lock.Dispose() }
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    exit (Invoke-DocsRunner -DryRun:$DryRun -ConfigPath $ConfigPath -StateDirectory $StateDirectory)
}
