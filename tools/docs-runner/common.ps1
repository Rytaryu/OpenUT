# Shared by the runner and the interactive GitHub App sign-in.
$DocsRepo = 'Rytaryu/OpenUT'
$DocsApi = '/repos/' + $DocsRepo
$DocsOwner = 'Rytaryu'
$DocsOwnerId = 53173674

function Get-DocsStateDirectory([string]$StateDirectory) {
    if (-not $StateDirectory) { $StateDirectory = Join-Path $env:LOCALAPPDATA 'OpenUT-docs' }
    return [IO.Path]::GetFullPath($StateDirectory)
}

function Read-DocsConfig([string]$ConfigPath, [string]$StateDirectory) {
    if (-not $ConfigPath) { $ConfigPath = Join-Path $StateDirectory 'config.json' }
    $config = Get-Content -Raw -LiteralPath $ConfigPath -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json
    if ($config -isnot [pscustomobject] -or [string]$config.appId -cnotmatch '^[1-9][0-9]{0,14}$') {
        throw 'Invalid GitHub App ID.'
    }
    return $config
}

function Open-DocsLock([string]$StateDirectory) {
    return [IO.File]::Open((Join-Path $StateDirectory 'runner.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
}

function Write-DocsFile([string]$Path, [string]$Value) {
    $temporaryPath = $Path + '.' + [Guid]::NewGuid().ToString('N') + '.tmp'
    try {
        [IO.File]::WriteAllText($temporaryPath, $Value, [Text.Encoding]::ASCII)
        if ([IO.File]::Exists($Path)) {
            [IO.File]::Replace($temporaryPath, $Path, [NullString]::Value)
        } else {
            [IO.File]::Move($temporaryPath, $Path)
        }
    } finally {
        [IO.File]::Delete($temporaryPath)
    }
}

function Invoke-DocsGitHub([string]$Path, [string]$Token, [switch]$AllowNotFound) {
    if (-not $Path.StartsWith('/') -or $Path.StartsWith('//') -or $Path.Contains('\')) {
        throw 'Invalid GitHub API path.'
    }
    $headers = @{
        Authorization = 'Bearer ' + $Token
        Accept = 'application/vnd.github+json'
        'X-GitHub-Api-Version' = '2022-11-28'
    }
    try {
        $response = Invoke-RestMethod -UseBasicParsing -Method Get -Uri ('https://api.github.com' + $Path) -Headers $headers -UserAgent 'openut-docs-runner' -MaximumRedirection 0 -TimeoutSec 30 -ErrorAction Stop
        return $response
    } catch {
        if ($AllowNotFound -and $_.Exception.Response -and [int]$_.Exception.Response.StatusCode -eq 404) { return $null }
        throw
    }
}

function Test-DocsOwner($User) {
    return ($null -ne $User -and $User.id -eq $DocsOwnerId -and $User.login -eq $DocsOwner)
}

function Confirm-DocsGitHubApp([string]$Token, [long]$AppId) {
    if ($Token -cnotmatch '^ghu_[A-Za-z0-9]+$') { throw 'Invalid token type.' }
    $user = Invoke-DocsGitHub -Path '/user' -Token $Token
    if (-not (Test-DocsOwner $user)) { throw 'Wrong GitHub account.' }

    # These endpoints accept app user tokens and only return installations of that app.
    for ($page = 1; ; $page++) {
        $result = Invoke-DocsGitHub -Path ('/user/installations?per_page=100&page={0}' -f $page) -Token $Token
        $installs = @($result.installations)
        foreach ($install in $installs) {
            if ($null -eq $install -or $install.app_id -ne $AppId -or
                $install.suspended_at -or [string]$install.id -cnotmatch '^[1-9][0-9]*$') { continue }
            for ($repoPage = 1; ; $repoPage++) {
                $path = '/user/installations/{0}/repositories?per_page=100&page={1}' -f $install.id, $repoPage
                $access = Invoke-DocsGitHub -Path $path -Token $Token
                $repos = @($access.repositories)
                if ($repos.full_name -contains $DocsRepo) { return }
                if ($repos.Count -lt 100) { break }
            }
        }
        if ($installs.Count -lt 100) { break }
    }
    throw 'Expected GitHub App is not installed on OpenUT.'
}

function Invoke-DocsOAuth([string]$Endpoint, [hashtable]$Form) {
    $uri = 'https://github.com/login/' + $Endpoint
    return Invoke-RestMethod -UseBasicParsing -Method Post -Uri $uri -Headers @{ Accept = 'application/json' } -UserAgent 'openut-docs-runner' -Body $Form -MaximumRedirection 0 -TimeoutSec 30 -ErrorAction Stop
}

function New-DocsTokenRecord($Response, [string]$ClientId, [long]$AppId) {
    if ($Response.access_token -cnotmatch '^ghu_[A-Za-z0-9]+$' -or
        $Response.refresh_token -cnotmatch '^ghr_[A-Za-z0-9]+$' -or
        [string]$Response.expires_in -cnotmatch '^[1-9][0-9]{0,8}$' -or
        [string]$Response.refresh_token_expires_in -cnotmatch '^[1-9][0-9]{0,8}$') {
        throw 'GitHub did not issue expiring App tokens.'
    }
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    return @{
        appId = $AppId
        clientId = $ClientId
        accessToken = [string]$Response.access_token
        refreshToken = [string]$Response.refresh_token
        accessExpiresAt = $now + [long]$Response.expires_in
        refreshExpiresAt = $now + [long]$Response.refresh_token_expires_in
    }
}

function Save-DocsToken([string]$StateDirectory, [hashtable]$Record) {
    if ($env:OS -ne 'Windows_NT') { throw 'Windows DPAPI is required.' }
    $secure = ConvertTo-SecureString ($Record | ConvertTo-Json -Compress) -AsPlainText -Force
    $encrypted = ConvertFrom-SecureString $secure
    Write-DocsFile -Path (Join-Path $StateDirectory 'token.dpapi') -Value $encrypted
}

function Read-DocsToken([string]$StateDirectory, [long]$AppId, [switch]$DryRun) {
    if ($env:OS -ne 'Windows_NT') { throw 'Windows DPAPI is required.' }
    $encrypted = [IO.File]::ReadAllText((Join-Path $StateDirectory 'token.dpapi')).Trim()
    $secure = ConvertTo-SecureString $encrypted
    $json = (New-Object System.Net.NetworkCredential('', $secure)).Password
    $record = $json | ConvertFrom-Json
    if ($record.appId -ne $AppId -or $record.accessToken -cnotmatch '^ghu_[A-Za-z0-9]+$') {
        throw 'Saved GitHub App does not match the configured app.'
    }
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    if ($record.accessExpiresAt -gt ($now + 2700) -or ($DryRun -and $record.accessExpiresAt -gt $now)) {
        return [string]$record.accessToken
    }
    if ($DryRun -or $record.refreshExpiresAt -le $now -or $record.refreshToken -cnotmatch '^ghr_[A-Za-z0-9]+$' -or
        $record.clientId -cnotmatch '^[A-Za-z0-9._-]+$') {
        throw 'Saved token expired.'
    }

    $reply = Invoke-DocsOAuth -Endpoint 'oauth/access_token' -Form @{
        client_id = [string]$record.clientId
        grant_type = 'refresh_token'
        refresh_token = [string]$record.refreshToken
    }
    $renewed = New-DocsTokenRecord -Response $reply -ClientId $record.clientId -AppId $AppId
    # Refresh rotates the old credential. Persist its replacement before any further API call.
    Save-DocsToken -StateDirectory $StateDirectory -Record $renewed
    return $renewed.accessToken
}
