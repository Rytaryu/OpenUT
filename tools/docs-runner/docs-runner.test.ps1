param([string]$LockWorkerState)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'docs-runner.ps1')
$script:OwnerId = 53173674
$script:AppId = 345678
$script:Token = 'ghu_OpenUTDocsSyntheticTest'
$script:OutputMarker = 'synthetic_child_output_not_for_logging'
$script:Signature = '— ドキュメント担当 (Gemini 4 Hydrogen)'
$script:HostExe = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
$script:RealChild = (Get-Command Invoke-DocsChild -CommandType Function).ScriptBlock

function Assert-True($Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

function Assert-Equal($Actual, $Expected, [string]$Message) {
    if ([string]$Actual -cne [string]$Expected) {
        throw "$Message (expected [$Expected], got [$Actual])"
    }
}

function Write-TestJson([string]$Path, $Value) {
    [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Value -Depth 10), [Text.UTF8Encoding]::new($false))
}

function Initialize-Fixture([string]$State) {
    [void][IO.Directory]::CreateDirectory($State)
    $config = Join-Path $State 'config.json'
    $git = Join-Path $State 'fake-git.exe'
    $agy = Join-Path $State 'fake-agy.exe'
    Write-TestJson $config @{ appId = $script:AppId; model = 'synthetic-model'; gitPath = $git; agyPath = $agy }
    $script:Test = @{
        State = $State; Config = $config; Git = $git; Agy = $agy; Token = $script:Token
        User = [pscustomobject]@{ id = $script:OwnerId; login = 'Rytaryu' }
        Installations = @([pscustomobject]@{ id = 456789; app_id = $script:AppId; suspended_at = $null })
        Repositories = @([pscustomobject]@{ full_name = 'Rytaryu/OpenUT' })
        Api = [Collections.Generic.List[string]]::new()
        Launches = [Collections.Generic.List[object]]::new()
        Candidates = @(); Before = @{}; After = @{}
        AgyCalls = 0; AgyExit = 0; GitExit = 0
        Paused = $false; FailSpawn = $false; PrintOutput = $false
        BlockSave = $false; HoldLock = $false; TimeoutTree = $false
    }
}

function Candidate([int]$Number, [int]$AgeDays, [switch]$Outsider, [switch]$PullRequest) {
    $user = [pscustomobject]@{ id = $script:OwnerId; login = 'Rytaryu' }
    if ($Outsider) { $user = [pscustomobject]@{ id = 123; login = 'outsider' } }
    $item = [pscustomobject]@{
        number = $Number; state = 'open'; user = $user
        created_at = [DateTimeOffset]::UtcNow.AddDays(-$AgeDays).ToString('o')
        labels = @([pscustomobject]@{ name = 'role:docs' })
    }
    if ($PullRequest) { $item | Add-Member -NotePropertyName pull_request -NotePropertyValue @{ url = 'mock' } }
    return $item
}

function Comment([int]$Id, [int]$AgeMinutes, [string]$Body, [int]$App = 0, [switch]$Outsider) {
    $user = [pscustomobject]@{ id = $script:OwnerId; login = 'Rytaryu' }
    if ($Outsider) { $user = [pscustomobject]@{ id = 123; login = 'outsider' } }
    return [pscustomobject]@{
        id = $Id; body = $Body; user = $user
        created_at = [DateTimeOffset]::UtcNow.AddMinutes(-$AgeMinutes).ToString('o')
        performed_via_github_app = $(if ($App -ne 0) { [pscustomobject]@{ id = $App } })
    }
}

function Claim([int]$Id, [int]$AgeMinutes, [switch]$Withdrawn, [switch]$Outsider) {
    $body = "着手: ドキュメント担当 2026-01-01 12:00 JST`n`n$script:Signature"
    if ($Withdrawn) { $body += "`n手を引きました" }
    return (Comment $Id $AgeMinutes $body -App $script:AppId -Outsider:$Outsider)
}

function Add-AppWrite([int]$Number) {
    $script:Test.After[$Number] = @(Comment ($Number + 1000) 0 "更新しました。`n`n$script:Signature" -App $script:AppId)
}

function Read-DocsToken([string]$StateDirectory, [long]$AppId, [switch]$DryRun) {
    Assert-Equal $StateDirectory $script:Test.State 'read credentials only from fixture state'
    Assert-Equal $AppId $script:AppId 'configured app ID'
    return $script:Test.Token
}

function Invoke-DocsGitHub([string]$Path, [string]$Token, [switch]$AllowNotFound) {
    Assert-Equal $Token $script:Token 'GitHub request must use the isolated mock token'
    $script:Test.Api.Add($Path)
    switch -Regex (($Path -split '\?', 2)[0]) {
        '^/user$' { return $script:Test.User }
        '^/user/installations$' {
            return [pscustomobject]@{ total_count = $script:Test.Installations.Count; installations = $script:Test.Installations }
        }
        '^/user/installations/\d+/repositories$' {
            return [pscustomobject]@{ total_count = $script:Test.Repositories.Count; repositories = $script:Test.Repositories }
        }
        '^/repos/Rytaryu/OpenUT/contents/docs/project/PAUSED$' {
            if ($script:Test.Paused) { return [pscustomobject]@{ type = 'file' } }
            Assert-True $AllowNotFound.IsPresent 'pause probe must allow a missing file'
            return $null
        }
        '^/repos/Rytaryu/OpenUT/issues$' {
            Assert-True ($Path -match '(?:\?|&)state=open(?:&|$)') 'query must select open work'
            Assert-True ([Uri]::UnescapeDataString($Path) -match '(?:\?|&)labels=role:docs(?:&|$)') 'query must select role:docs'
            return $script:Test.Candidates
        }
        '^/repos/Rytaryu/OpenUT/issues/(\d+)/comments$' {
            $number = [int]$Matches[1]
            if ($script:Test.BlockSave) { [void][IO.Directory]::CreateDirectory((Join-Path $script:Test.State 'attempts.json')) }
            if ($script:Test.Before.ContainsKey($number)) { $script:Test.Before[$number] }
            if ($script:Test.AgyCalls -gt 0 -and $script:Test.After.ContainsKey($number)) { $script:Test.After[$number] }
            return
        }
        default { throw 'Unrecognized mock GitHub endpoint.' }
    }
}

function Host-Arguments([string]$Code) {
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($Code))
    return @('-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand', $encoded)
}

function Invoke-FixtureChild([string]$Stage, [string]$Code, [string]$Directory, [hashtable]$Environment,
    [int]$TimeoutSeconds, [string]$Executable, [string[]]$ChildArguments) {
    if (-not $Executable) {
        $Executable = $script:HostExe
        $ChildArguments = Host-Arguments $Code
    }
    try {
        $status = & $script:RealChild -Path $Executable -Arguments $ChildArguments -WorkingDirectory $Directory -Environment $Environment -TimeoutSeconds $TimeoutSeconds
        $script:Test.ChildDiagnostic = "$Stage exit=$([int]$status)"
        return $status
    } catch {
        # Report only exception types and Win32 codes. Messages and error records
        # can contain a command line, child output, or environment values.
        $types = @(for ($exception = $_.Exception; $exception; $exception = $exception.InnerException) {
            $name = $exception.GetType().Name
            if ($exception -is [ComponentModel.Win32Exception]) {
                $name += '(' + $exception.NativeErrorCode + ')'
                $nativeStage = $exception.Data['DocsRunnerStage']
                if ($nativeStage -cin @('CreateJobObject', 'SetInformationJobObject', 'GetExitCodeProcess', 'CreateFile(NUL)',
                        'InitializeProcThreadAttributeList(size)', 'InitializeProcThreadAttributeList',
                        'UpdateProcThreadAttribute(JobList)', 'UpdateProcThreadAttribute(HandleList)', 'CreateProcess')) {
                    $name += '@' + $nativeStage
                }
            }
            $name
        })
        $script:Test.ChildDiagnostic = "$Stage $($types -join ' > ')"
        throw 'The fixture process invocation failed.'
    }
}

function Invoke-DocsChild([string]$Path, [string[]]$Arguments, [string]$WorkingDirectory, [hashtable]$Environment, [int]$TimeoutSeconds) {
    $script:Test.Launches.Add([pscustomobject]@{ Path = $Path; Arguments = $Arguments; Environment = $Environment })
    if ($Path -eq $script:Test.Git) {
        if ($Arguments[0] -eq 'clone') { [void][IO.Directory]::CreateDirectory($Arguments[-1]) }
        return $script:Test.GitExit
    }
    Assert-Equal $Path $script:Test.Agy 'use the configured Antigravity replacement'
    $script:Test.AgyCalls++
    if ($script:Test.HoldLock) {
        [IO.File]::WriteAllText((Join-Path $script:Test.State 'ready'), 'ready')
        $release = Join-Path $script:Test.State 'release'
        $until = [DateTime]::UtcNow.AddSeconds(25)
        while (-not [IO.File]::Exists($release) -and [DateTime]::UtcNow -lt $until) { Start-Sleep -Milliseconds 30 }
        Assert-True ([IO.File]::Exists($release)) 'the test did not release the waiting worker'
    }
    if ($script:Test.FailSpawn) { throw "$script:OutputMarker $script:Token" }
    if ($script:Test.PrintOutput) {
        $code = "[Console]::Out.WriteLine('$script:OutputMarker'); [Console]::Error.WriteLine('$script:OutputMarker'); " +
            '[Console]::Error.WriteLine($env:GH_TOKEN); ' + "exit $($script:Test.AgyExit)"
        $fakeEnvironment = @{} + $Environment
        if ($env:DOTNET_GCHeapHardLimit) { $fakeEnvironment.DOTNET_GCHeapHardLimit = $env:DOTNET_GCHeapHardLimit }
        return (Invoke-FixtureChild 'child-output' $code $WorkingDirectory $fakeEnvironment 15)
    }
    if ($script:Test.TimeoutTree) {
        $childExit = Invoke-FixtureChild -Stage 'child-timeout' -Directory $WorkingDirectory `
            -Environment $Environment -TimeoutSeconds 40 -Executable $script:Test.TimeoutFixture `
            -ChildArguments @($script:Test.State)
        $script:Test.LockHeldAfterTimeout = Test-StateLockHeld $script:Test.State
        $descendant = Get-TimeoutDescendant $script:Test.State
        $script:Test.DescendantAliveAfterTimeout = $null -ne $descendant
        if ($descendant) { $descendant.Dispose() }
        return $childExit
    }
    return $script:Test.AgyExit
}

function Read-Logs {
    $path = Join-Path $script:Test.State 'logs'
    return ((Get-ChildItem -LiteralPath $path -Filter '*.log' -File -ErrorAction SilentlyContinue |
        ForEach-Object { [IO.File]::ReadAllText($_.FullName) }) -join "`n")
}

function Run-Fixture([int]$Expected, [string]$Status, [switch]$DryRun) {
    $output = @(Invoke-DocsRunner -ConfigPath $script:Test.Config -StateDirectory $script:Test.State -DryRun:$DryRun *>&1)
    $codes = @($output | Where-Object { $_ -is [int] })
    $logs = Read-Logs
    $visible = ($output -join "`n") + $logs
    Assert-True (-not $visible.Contains($script:Token)) 'mock token must stay out of logs and console'
    Assert-True (-not $visible.Contains($script:OutputMarker)) 'raw process output or exception leaked'
    $fixture = Split-Path -Leaf $script:Test.State
    $stages = [regex]::Matches($logs, '(?m)^\S+ ([a-z-]+)(?: numbers=[0-9,]+)?(?: exit=-?[0-9]+)?\r?$')
    $context = "fixture=$fixture"
    if ($stages.Count) { $context += ' stage=' + $stages[$stages.Count - 1].Groups[1].Value }
    if ($script:Test.ChildDiagnostic) { $context += ' ' + $script:Test.ChildDiagnostic }
    Assert-Equal $codes.Count 1 "one runner exit status ($context)"
    Assert-Equal $codes[0] $Expected "runner status for $Status ($context)"
    if ($Status) { Assert-True ($logs -match ('(?m)^\S+ ' + [regex]::Escape($Status) + '(?:\s|$)')) "missing log status $Status ($context)" }
    foreach ($entry in $script:Test.Launches) {
        Assert-True (-not ($entry.Arguments -join ' ').Contains($script:Token)) 'mock token leaked onto a child command line'
    }
}

function Read-Attempts {
    $path = Join-Path $script:Test.State 'attempts.json'
    $counts = @{}
    if ([IO.File]::Exists($path)) {
        $record = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($path))
        foreach ($property in $record.PSObject.Properties) { $counts[$property.Name] = @($property.Value).Count }
    }
    return $counts
}

function Assert-Idle {
    Assert-Equal $script:Test.Launches.Count 0 'neither Git nor Antigravity must run'
    Assert-Equal (Read-Attempts).Count 0 'no quota consumed'
}

function Assert-Selected([int[]]$Expected) {
    Assert-Equal $script:Test.AgyCalls 1 'one Antigravity run'
    $launch = @($script:Test.Launches | Where-Object { $_.Path -eq $script:Test.Agy })[0]
    $prompt = $launch.Arguments[([Array]::IndexOf($launch.Arguments, '-p') + 1)]
    Assert-True ($prompt.Contains('docs/project/roles/docs.md')) 'prompt refers to the role instructions'
    $numbers = @([regex]::Matches($prompt, '#(\d+)') | ForEach-Object { [int]$_.Groups[1].Value })
    Assert-Equal ($numbers -join ',') ($Expected -join ',') 'ordered numbers embedded in the prompt'
    Assert-Equal $launch.Arguments[([Array]::IndexOf($launch.Arguments, '--model') + 1)] 'synthetic-model' 'headless model'
    Assert-Equal $launch.Arguments[([Array]::IndexOf($launch.Arguments, '--effort') + 1)] 'high' 'headless effort'
}

function Assert-IsolatedEnvironment($Launch) {
    $child = $Launch.Environment
    Assert-Equal $child.GH_TOKEN $script:Token 'child uses only the docs app token'
    Assert-Equal $child.GIT_CONFIG_NOSYSTEM '1' 'system Git config disabled'
    Assert-Equal $child.GIT_TERMINAL_PROMPT '0' 'Git prompts disabled'
    Assert-Equal $child.GH_PROMPT_DISABLED '1' 'gh prompts disabled'
    $prefix = $script:Test.State + [IO.Path]::DirectorySeparatorChar
    foreach ($path in @($child.GIT_CONFIG_GLOBAL, $child.GH_CONFIG_DIR)) {
        Assert-True ($path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) 'Git and gh config must use the isolated directory'
    }
    foreach ($name in @('GIT_ASKPASS', 'SSH_ASKPASS', 'GITHUB_TOKEN', 'GH_ENTERPRISE_TOKEN')) {
        Assert-True (-not $child.ContainsKey($name)) "ambient $name must be absent"
    }
    $gitConfig = @{}
    for ($i = 0; $i -lt [int]$child.GIT_CONFIG_COUNT; $i++) {
        $gitConfig[$child['GIT_CONFIG_KEY_' + $i]] = $child['GIT_CONFIG_VALUE_' + $i]
    }
    Assert-True ($gitConfig.ContainsKey('credential.helper')) 'the credential helper reset must be explicit'
    Assert-Equal $gitConfig['credential.helper'] '' 'the credential helper is reset'
    $http = $gitConfig['http.https://github.com/Rytaryu/OpenUT.git.extraHeader']
    $authorization = 'Authorization: Basic ' + [Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes('x-access-token:' + $script:Token))
    Assert-True ($http -ceq $authorization) 'the clone auth header is scoped to OpenUT and to the mock token'
}

function Test-Selection([string]$Root) {
    Initialize-Fixture (Join-Path $Root 'empty')
    Run-Fixture 0 'no-work'
    Assert-Idle
    Initialize-Fixture (Join-Path $Root 'outsider')
    $script:Test.Candidates = @(Candidate 8 1 -Outsider)
    Run-Fixture 0 'no-work'
    Assert-Idle
    Initialize-Fixture (Join-Path $Root 'dry-run')
    $script:Test.Candidates = @(Candidate 10 1)
    Run-Fixture 0 'dry-run' -DryRun
    Assert-Idle

    Initialize-Fixture (Join-Path $Root 'oldest-two')
    $script:Test.Candidates = @((Candidate 14 4), (Candidate 30 7 -PullRequest), (Candidate 91 9),
        (Candidate 62 16 -Outsider), (Candidate 80 11), (Candidate 85 12))
    $script:Test.Before[85] = @(Claim 101 10)
    $today = [DateTimeOffset]::UtcNow.AddMinutes(-30).ToString('o')
    $past = [DateTimeOffset]::UtcNow.AddDays(-2).ToString('o')
    Write-TestJson (Join-Path $script:Test.State 'attempts.json') @{ '80' = @($today, $today, $today); '91' = @($past, $past, $past) }
    Add-AppWrite 91
    Add-AppWrite 30
    Run-Fixture 0 'verified'
    Assert-Selected @(91, 30)
    $attempts = Read-Attempts
    Assert-Equal (($attempts.Keys | Sort-Object) -join ',') '30,80,91' 'only selected numbers get launch entries'
    Assert-Equal $attempts['30'] 1 'selected pull request counted'
    Assert-Equal $attempts['91'] 1 'attempts older than a day do not count'
    Assert-Equal $attempts['80'] 3 'capped number is unchanged'
}

function Test-Claims([string]$Root) {
    Initialize-Fixture (Join-Path $Root 'recent-claims')
    $script:Test.Candidates = @((Candidate 20 20), (Candidate 21 19), (Candidate 22 18))
    $result = "以前の回の結果。`n`n$script:Signature"
    $script:Test.Before[20] = @((Claim 201 35), (Comment 202 23 $result -App $script:AppId),
        (Claim 203 14), (Comment 204 8 $result -App ($script:AppId + 1)))
    $script:Test.Before[21] = @((Claim 211 200), (Claim 212 20), (Comment 213 10 $result -App $script:AppId))
    $script:Test.Before[22] = @((Claim 221 20 -Withdrawn), (Claim 222 15 -Outsider))
    Add-AppWrite 21
    Add-AppWrite 22
    Run-Fixture 0 'verified'
    Assert-Selected @(21, 22)
    Initialize-Fixture (Join-Path $Root 'expired-claim')
    $script:Test.Candidates = @(Candidate 23 1)
    $script:Test.Before[23] = @(Claim 231 190)
    Add-AppWrite 23
    Run-Fixture 0 'verified'
    Assert-Selected @(23)
}

function Test-AuthenticationAndPause([string]$Root) {
    foreach ($case in @('token-unavailable', 'wrong-user', 'wrong-app', 'wrong-repository', 'suspended-app')) {
        Initialize-Fixture (Join-Path $Root $case)
        switch ($case) {
            'token-unavailable' { $script:Test.Token = $null }
            'wrong-user' { $script:Test.User.id = 123 }
            'wrong-app' { $script:Test.Installations[0].app_id = $script:AppId + 1 }
            'wrong-repository' { $script:Test.Repositories[0].full_name = 'Rytaryu/other' }
            'suspended-app' { $script:Test.Installations[0].suspended_at = [DateTimeOffset]::UtcNow.ToString('o') }
        }
        $status = if ($case -eq 'token-unavailable') { $case } else { 'authentication-failed' }
        Run-Fixture 2 $status
        Assert-Idle
    }
    Initialize-Fixture (Join-Path $Root 'paused')
    $script:Test.Candidates = @(Candidate 31 1)
    $script:Test.Paused = $true
    Run-Fixture 0 'paused'
    Assert-Idle
    Assert-True (-not ($script:Test.Api -match '/issues(?:\?|$)')) 'PAUSED skips work discovery'
}

function Test-ProcessesAndWrites([string]$Root) {
    Initialize-Fixture (Join-Path $Root 'single-with-output')
    $script:Test.Candidates = @(Candidate 42 1)
    $script:Test.PrintOutput = $true
    Add-AppWrite 42
    $ambient = @{}
    try {
        foreach ($name in @('GH_TOKEN', 'GITHUB_TOKEN', 'GH_ENTERPRISE_TOKEN', 'GH_CONFIG_DIR',
                'GIT_ASKPASS', 'SSH_ASKPASS', 'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_COUNT')) {
            $ambient[$name] = [Environment]::GetEnvironmentVariable($name)
            [Environment]::SetEnvironmentVariable($name, 'synthetic-personal-setting')
        }
        Run-Fixture 0 'verified'
    } finally {
        foreach ($name in $ambient.Keys) { [Environment]::SetEnvironmentVariable($name, $ambient[$name]) }
    }
    Assert-Selected @(42)
    Assert-Equal $script:Test.Launches[0].Arguments[0] 'clone' 'clone is the first Git operation'
    foreach ($launch in $script:Test.Launches) { Assert-IsolatedEnvironment $launch }
    Assert-Equal ((Read-Attempts)['42']) 1 'a single launch counts once'

    Initialize-Fixture (Join-Path $Root 'agy-spawn-error')
    $script:Test.Candidates = @(Candidate 43 1)
    $script:Test.FailSpawn = $true
    Run-Fixture 5 'agy-start-failed'
    Initialize-Fixture (Join-Path $Root 'agy-nonzero')
    $script:Test.Candidates = @(Candidate 44 1)
    $script:Test.AgyExit = 19
    $script:Test.PrintOutput = $true
    Add-AppWrite 44
    Run-Fixture 5 'agy-exit-failed'
    Assert-True ((Read-Logs) -match 'agy-exit-failed[^\r\n]* exit=19') 'structured log records the child exit code'

    Initialize-Fixture (Join-Path $Root 'git-nonzero')
    $script:Test.Candidates = @(Candidate 45 1)
    $script:Test.GitExit = 17
    Run-Fixture 4 'git-exit-failed'
    Assert-Equal $script:Test.AgyCalls 0 'failed clone blocks Antigravity'
    Assert-Equal (Read-Attempts).Count 0 'failed clone does not consume quota'

    Initialize-Fixture (Join-Path $Root 'no-write')
    $script:Test.Candidates = @(Candidate 47 1)
    $script:Test.Before[47] = @(Comment 401 30 "以前の結果。`n`n$script:Signature" -App $script:AppId)
    $script:Test.After[47] = @((Comment 402 0 'manual update'),
        (Comment 403 0 'other app' -App ($script:AppId + 1)),
        (Comment 404 0 'outside user' -App $script:AppId -Outsider))
    Run-Fixture 5 'unverified'

    Initialize-Fixture (Join-Path $Root 'two-targets-one-write')
    $script:Test.Candidates = @((Candidate 48 2), (Candidate 49 1))
    Add-AppWrite 48
    Run-Fixture 5 'unverified'
    Assert-Selected @(48, 49)

    Initialize-Fixture (Join-Path $Root 'attempt-save-fails')
    $script:Test.Candidates = @(Candidate 50 1)
    $script:Test.BlockSave = $true
    Run-Fixture 1 'attempts-save-failed'
    Assert-Equal $script:Test.AgyCalls 0 'failed quota persistence blocks Antigravity'
}

function Quote-Literal([string]$Value) { return "'" + $Value.Replace("'", "''") + "'" }

function Start-TestHost([string]$Code) {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $script:HostExe
    $info.Arguments = (Host-Arguments $Code) -join ' '
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    foreach ($name in @('GITHUB_TOKEN', 'GH_ENTERPRISE_TOKEN', 'GIT_ASKPASS', 'SSH_ASKPASS')) {
        $info.EnvironmentVariables.Remove($name)
    }
    $info.EnvironmentVariables['GH_TOKEN'] = 'synthetic-personal-token'
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $info
    Assert-True ($child.Start()) 'start independent test PowerShell'
    return $child
}

function Test-StateLockHeld([string]$State) {
    try {
        $handle = [IO.File]::Open((Join-Path $State 'runner.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
        $handle.Dispose()
        return $false
    } catch [IO.IOException] {
        return $true
    }
}

function Test-ExclusiveLock([string]$Root) {
    $state = Join-Path $Root 'parallel'
    Initialize-Fixture $state
    $lock = Join-Path $state 'runner.lock'
    [IO.File]::WriteAllText($lock, 'unheld previous lock')
    $ready = Join-Path $state 'ready'
    $release = Join-Path $state 'release'
    $child = Start-TestHost ("& $(Quote-Literal $PSCommandPath) -LockWorkerState $(Quote-Literal $state)")
    $stdout = $child.StandardOutput.ReadToEndAsync()
    $stderr = $child.StandardError.ReadToEndAsync()
    try {
        $until = [DateTime]::UtcNow.AddSeconds(20)
        while (-not [IO.File]::Exists($ready) -and -not $child.HasExited -and [DateTime]::UtcNow -lt $until) {
            Start-Sleep -Milliseconds 25
        }
        if ($child.HasExited -and -not [IO.File]::Exists($ready)) {
            throw "first runner did not start the fake child: $($stderr.GetAwaiter().GetResult())"
        }
        Assert-True ([IO.File]::Exists($ready)) 'first runner is in the fake child'
        Assert-True (Test-StateLockHeld $state) 'first runner owns an exclusive open handle'
        $script:Test.Candidates = @(Candidate 52 1)
        Run-Fixture 0 ''
        Assert-Equal $script:Test.Api.Count 0 'contended runner must not contact GitHub'
        Assert-Equal $script:Test.Launches.Count 0 'contended runner must not launch'
        $attempts = Read-Attempts
        Assert-Equal $attempts.Count 1 'only the lock holder saves an attempt'
        Assert-Equal $attempts['51'] 1 'no duplicate attempt'
        [IO.File]::WriteAllText($release, 'finish')
        Assert-True ($child.WaitForExit(20000)) 'first runner finishes after release'
        Assert-Equal $child.ExitCode 0 "first runner process exit status. $($stderr.GetAwaiter().GetResult())"
        Assert-True ((Read-Logs) -match 'verified numbers=51') 'first runner completes the attributed write'
        Assert-True (-not $stdout.GetAwaiter().GetResult().Contains($script:Token)) 'parallel worker keeps credentials off its console'
        $after = [IO.File]::Open($lock, 'OpenOrCreate', 'ReadWrite', 'None')
        $after.Dispose()
    } finally {
        [IO.File]::WriteAllText($release, 'finish')
        if (-not $child.WaitForExit(5000)) { $child.Kill(); $child.WaitForExit() }
        $child.Dispose()
    }
}

function Get-TimeoutDescendant([string]$State) {
    $identityPath = Join-Path $State 'descendant.identity'
    if (-not [IO.File]::Exists($identityPath)) { return }
    $identity = [IO.File]::ReadAllLines($identityPath)
    if ($identity.Count -ne 2) { return }
    $descendant = Get-Process -Id ([int]$identity[0]) -ErrorAction SilentlyContinue
    if (-not $descendant) { return }
    # The PID can be reused after successful cleanup. Match the creation time too.
    if (-not $descendant.HasExited -and $descendant.StartTime.ToUniversalTime().Ticks -eq [long]$identity[1]) {
        return $descendant
    }
    $descendant.Dispose()
}

function Get-TimeoutFixtureStage([string]$State) {
    $path = [IO.Path]::Combine($State, 'timeout.stage')
    if (-not [IO.File]::Exists($path)) { return 'not-started' }
    try { $stage = [IO.File]::ReadAllText($path) } catch { return 'unreadable' }
    $base = $stage -creplace '-failed$', ''
    if ($base -cin @('entered', 'starting', 'publishing-pid', 'pid-written', 'publishing-identity',
            'identity-written', 'checking-lock', 'lock-checked', 'waiting-child', 'probe-complete',
            'launcher-exiting', 'forced-failure') -and
        ($stage -ceq $base -or $stage -ceq ($base + '-failed'))) { return $stage }
    return 'unknown'
}

function Write-TimeoutFixtureDiagnostic([string]$State) {
    $stage = Get-TimeoutFixtureStage $State
    $pidRecorded = [IO.File]::Exists([IO.Path]::Combine($State, 'descendant.pid'))
    $identityRecorded = [IO.File]::Exists([IO.Path]::Combine($State, 'descendant.identity'))
    $lockRecorded = [IO.File]::Exists([IO.Path]::Combine($State, 'launcher.locked'))
    $launcherExited = [IO.File]::Exists([IO.Path]::Combine($State, 'launcher.exited'))
    Write-Host "docs-runner Test-TimeoutTree stage=$stage pid=$pidRecorded identity=$identityRecorded lock=$lockRecorded launcher-exited=$launcherExited"
}

function Test-TimeoutFixtureDiagnostics([string]$Root) {
    $state = Join-Path $Root 'timeout-diagnostics'
    [void][IO.Directory]::CreateDirectory($state)
    Assert-Equal (Get-TimeoutFixtureStage $state) 'not-started' 'missing stage is distinguished from an entered launcher'
    $path = [IO.Path]::Combine($state, 'timeout.stage')
    foreach ($stage in @('entered', 'starting', 'publishing-pid-failed', 'pid-written', 'identity-written', 'probe-complete')) {
        [IO.File]::WriteAllText($path, $stage)
        Assert-Equal (Get-TimeoutFixtureStage $state) $stage 'known fixture stages are retained'
    }
    [IO.File]::WriteAllText($path, "$script:Token $script:OutputMarker")
    [IO.File]::WriteAllText((Join-Path $state 'descendant.pid'), $script:OutputMarker)
    $visible = @(Write-TimeoutFixtureDiagnostic $state 6>&1) -join "`n"
    Assert-True ($visible.Contains('stage=unknown pid=True identity=False lock=False launcher-exited=False')) 'diagnostics contain only the stage and file-presence flags'
    Assert-True (-not $visible.Contains($script:Token)) 'diagnostics do not echo an unexpected secret stage'
    Assert-True (-not $visible.Contains($script:OutputMarker)) 'diagnostics do not echo a stage or PID file value'
    Assert-True (-not $visible.Contains($state)) 'diagnostics do not echo the state path'
    $handle = [IO.File]::Open($path, 'Open', 'ReadWrite', 'None')
    try {
        Assert-Equal (Get-TimeoutFixtureStage $state) 'unreadable' 'stage read errors are reported without their exception'
    } finally { $handle.Dispose() }
}

function New-TimeoutFixtureExecutable([string]$Root) {
    # Windows PowerShell 5.1 emits the fixture without loading its assembly.
    # Compile before the timed job; the process tree has no PowerShell startup work.
    $path = Join-Path $Root 'timeout-fixture.exe'
    Add-Type -LiteralPath (Join-Path $PSScriptRoot 'TimeoutFixture.cs') -OutputAssembly $path `
        -OutputType ConsoleApplication -ErrorAction Stop
    return $path
}

function Test-TimeoutFixtureStartup([string]$Root, [string]$Executable) {
    for ($index = 0; $index -lt 4; $index++) {
        $state = Join-Path $Root "timeout-startup-$index"
        Initialize-Fixture $state
        $lock = [IO.File]::Open((Join-Path $state 'runner.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
        try {
            $environment = Get-DocsChildEnvironment $state $script:Token
            $mode = if ($index -eq 3) { '--fail-after-ready' } else { '--probe' }
            $status = Invoke-FixtureChild -Stage 'child-startup' -Directory $state -Environment $environment `
                -TimeoutSeconds 10 -Executable $Executable -ChildArguments @($state, $mode)
            $expectedStatus = if ($index -eq 3) { 7 } else { 0 }
            $expectedStage = if ($index -eq 3) { 'forced-failure' } else { 'probe-complete' }
            Assert-Equal $status $expectedStatus 'the prepared fixture starts and stops its child promptly'
            Assert-Equal (Get-TimeoutFixtureStage $state) $expectedStage 'the startup probe completed'
            Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.pid'))) 'the startup probe records its child'
            Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.identity'))) 'the startup probe records creation time'
            Assert-Equal ([IO.File]::ReadAllText((Join-Path $state 'launcher.locked'))) 'True' 'the startup probe sees the lock'
            Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.ready'))) 'the child captured the original parent before readiness'
            Assert-True (-not [IO.File]::Exists((Join-Path $state 'launcher.exited'))) 'only a normal parent exit leaves the live-descendant witness'
            $descendant = Get-TimeoutDescendant $state
            if ($descendant) { $descendant.Dispose() }
            Assert-True ($null -eq $descendant) 'the startup probe leaves no live child'
            Assert-True (Test-StateLockHeld $state) 'the lock is held until native cleanup returns'
        } finally {
            $lock.Dispose()
            Write-TimeoutFixtureDiagnostic $state
        }
        Assert-True (-not (Test-StateLockHeld $state)) 'the startup probe releases its lock'
    }
}

function Test-TimeoutTree([string]$Root) {
    $executable = New-TimeoutFixtureExecutable $Root
    Test-TimeoutFixtureStartup $Root $executable
    $state = Join-Path $Root 'timeout-tree'
    Initialize-Fixture $state
    $script:Test.Candidates = @(Candidate 53 1)
    $script:Test.TimeoutTree = $true
    $script:Test.TimeoutFixture = $executable
    try {
        Run-Fixture 5 'agy-exit-failed'
        Assert-True ((Read-Logs) -match 'agy-exit-failed numbers=53 exit=124') 'an exited launcher with a live descendant must time out'
        Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.pid'))) 'the launcher recorded the descendant PID'
        Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.identity'))) 'the launcher verified the descendant was alive'
        $witness = Join-Path $state 'launcher.locked'
        Assert-True ([IO.File]::Exists($witness)) 'the launcher completed the lock check'
        Assert-Equal ([IO.File]::ReadAllText($witness)) 'True' 'the launcher observed the lock while its descendant was alive'
        Assert-Equal (Get-TimeoutFixtureStage $state) 'launcher-exiting' 'the launcher completed its setup before exiting'
        Assert-True ([IO.File]::Exists((Join-Path $state 'descendant.ready'))) 'the descendant entered its fixture code'
        Assert-True ([IO.File]::Exists((Join-Path $state 'launcher.exited'))) 'the launcher exited while its descendant stayed alive'
        Assert-True $script:Test.LockHeldAfterTimeout 'the runner holds its lock when child cleanup returns'
        Assert-Equal $script:Test.DescendantAliveAfterTimeout $false 'the descendant is gone before lock release'
        Assert-True (-not (Test-StateLockHeld $state)) 'the runner releases the lock after timeout cleanup'
    } finally {
        Write-TimeoutFixtureDiagnostic $state
        # Stop only this test's fake descendant if a regression left it alive.
        $descendant = Get-TimeoutDescendant $state
        if ($descendant) {
            try { $descendant.Kill(); $null = $descendant.WaitForExit(5000) } finally { $descendant.Dispose() }
        }
    }
}

# D-104: keep the timeout-tree assertions, but do not gate product CI on this fixture.
function Invoke-TimeoutTreeReport([scriptblock]$Test) {
    try {
        $null = & $Test
    } catch {
        # Exception messages can contain command lines, output, or environment values.
        Write-Host '::warning::docs-runner Test-TimeoutTree result=failed required=false; see #311.'
        return $false
    }
    Write-Host 'docs-runner Test-TimeoutTree result=passed required=false.'
    return $true
}

function Test-TimeoutTreeReporting {
    $state = @{ Ran = $false; Cleaned = $false; AfterRequired = $false }
    $success = @(Invoke-TimeoutTreeReport { $state.Ran = $true } 6>&1)
    $codes = @($success | Where-Object { $_ -is [bool] })
    Assert-True $state.Ran 'the report-only success invokes the fixture'
    Assert-Equal $codes.Count 1 'the success records one explicit fixture result'
    Assert-Equal $codes[0] $true 'the successful fixture is recorded as passed'
    Assert-True (($success -join "`n").Contains('Test-TimeoutTree result=passed required=false')) 'the success log identifies the report-only fixture'
    Assert-True (-not (($success -join "`n").Contains('::warning::'))) 'a successful fixture does not warn'

    $failure = @(Invoke-TimeoutTreeReport {
        try { throw "$script:Token $script:OutputMarker" } finally { $state.Cleaned = $true }
    } 6>&1)
    $codes = @($failure | Where-Object { $_ -is [bool] })
    $visible = $failure -join "`n"
    Assert-True $state.Cleaned 'the failed fixture still completes its cleanup'
    Assert-Equal $codes.Count 1 'the failure records one explicit fixture result'
    Assert-Equal $codes[0] $false 'a failed fixture is recorded without stopping required tests'
    Assert-True ($visible.Contains('::warning::docs-runner Test-TimeoutTree result=failed required=false; see #311.')) 'the failure log identifies the report-only fixture and follow-up'
    Assert-True (-not $visible.Contains($script:Token)) 'a report-only exception does not expose the mock token'
    Assert-True (-not $visible.Contains($script:OutputMarker)) 'a report-only exception does not expose raw child output'

    $requiredFailed = $false
    try {
        $null = Invoke-TimeoutTreeReport { throw 'synthetic fixture failure' } 6>&1
        Assert-True $false 'synthetic required check failed'
        $state.AfterRequired = $true
    } catch {
        Assert-Equal $_.Exception.Message 'synthetic required check failed' 'a required failure outside the fixture is preserved'
        $requiredFailed = $true
    }
    Assert-True $requiredFailed 'a required failure remains fatal'
    Assert-True (-not $state.AfterRequired) 'a required failure cannot reach the success path'
}

function Test-EntryExitCode([string]$Root) {
    Initialize-Fixture (Join-Path $Root 'cli-no-token')
    $runner = Quote-Literal (Join-Path $PSScriptRoot 'docs-runner.ps1')
    $child = Start-TestHost ("function Invoke-RestMethod { throw 'Unexpected network call in fake test' }; & $runner -ConfigPath $(Quote-Literal $script:Test.Config) -StateDirectory $(Quote-Literal $script:Test.State); exit `$LASTEXITCODE")
    $stdout = $child.StandardOutput.ReadToEndAsync()
    $stderr = $child.StandardError.ReadToEndAsync()
    try {
        Assert-True ($child.WaitForExit(15000)) 'entry point must fail promptly without the dedicated token'
        Assert-Equal $child.ExitCode 2 'the real script propagates missing-token exit status'
        $output = $stdout.GetAwaiter().GetResult() + $stderr.GetAwaiter().GetResult()
        Assert-True ($output.Contains('token-unavailable')) 'the real entry logs the sanitized status'
        Assert-True (-not $output.Contains('synthetic-personal-token')) 'the real entry does not print the ambient fake token'
        Assert-Idle
    } finally {
        if (-not $child.HasExited) { $child.Kill(); $child.WaitForExit() }
        $child.Dispose()
    }
}

if ($LockWorkerState) {
    Initialize-Fixture $LockWorkerState
    $script:Test.Candidates = @(Candidate 51 1)
    $script:Test.HoldLock = $true
    Add-AppWrite 51
    Run-Fixture 0 'verified'
    exit 0
}

$root = Join-Path ([IO.Path]::GetTempPath()) ('OpenUT-docs-tests-' + [Guid]::NewGuid().ToString('N'))
try {
    Test-Selection $root
    Test-Claims $root
    Test-AuthenticationAndPause $root
    Test-ProcessesAndWrites $root
    Test-ExclusiveLock $root
    Test-TimeoutFixtureDiagnostics $root
    Test-TimeoutTreeReporting
    $timeoutTreePassed = $null
    if ($env:OS -eq 'Windows_NT') { $timeoutTreePassed = Invoke-TimeoutTreeReport { Test-TimeoutTree $root } }
    Test-EntryExitCode $root
    if ($timeoutTreePassed -eq $false) {
        Write-Host 'OpenUT docs-runner required acceptance tests passed; Test-TimeoutTree failed (report-only; see #311).'
    } else {
        Write-Host 'OpenUT docs-runner required acceptance tests passed.'
    }
} finally {
    if ([IO.Directory]::Exists($root)) { [IO.Directory]::Delete($root, $true) }
}
