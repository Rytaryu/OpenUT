param(
    [string]$Version, [string]$VersionInfoVersion, [string]$SourceDir,
    [string]$OutputDir, [string]$OutputBaseName
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:InnoSha256 = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'
$script:InnoUrl = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
$script:UninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{85D42131-E667-4ED4-A17F-1886E05D6D74}_is1'
$script:InstallKey = 'HKCU:\Software\OpenUT'

function Assert-CiContext([bool]$Windows, [string]$Actions, [string]$RunnerOs) {
    if (!$Windows -or $Actions -cne 'true' -or $RunnerOs -cne 'Windows') {
        throw 'Installer smoke is restricted to Windows GitHub Actions runners.'
    }
}

function Assert-BuildInputs {
    param($Version, $VersionInfoVersion, $SourceDir, $OutputDir, $OutputBaseName)
    foreach ($value in @($Version, $VersionInfoVersion, $SourceDir, $OutputDir, $OutputBaseName)) {
        if ([string]::IsNullOrWhiteSpace($value)) { throw 'All five build inputs are required.' }
    }
    if ($OutputBaseName -cne "OpenUT-$Version-windows-x64-setup" -or
        $OutputBaseName -match '[/\\:\x00-\x1f"]') { throw 'Invalid installer basename.' }
    if ($VersionInfoVersion -cnotmatch '^\d+\.\d+\.\d+\.\d+$' -or
        @($VersionInfoVersion.Split('.') | Where-Object { [long]$_ -gt 65535 }).Count) {
        throw 'Invalid numeric VersionInfoVersion.'
    }
    foreach ($path in @($SourceDir, $OutputDir)) {
        if (![IO.Path]::IsPathFullyQualified($path)) { throw 'Build paths must be absolute.' }
    }
    $source = [IO.Path]::GetFullPath($SourceDir).TrimEnd([IO.Path]::DirectorySeparatorChar)
    $output = [IO.Path]::GetFullPath($OutputDir).TrimEnd([IO.Path]::DirectorySeparatorChar)
    if ($output.Equals($source, [StringComparison]::OrdinalIgnoreCase) -or
        $output.StartsWith($source + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Installer output must remain outside the source stage.'
    }
}

function Normalize-VersionText([string]$Text) {
    $text = $Text.Replace(([string][char]13 + [char]10), [string][char]10)
    if ($text.Contains([char]13)) { throw 'Unexpected version line ending.' }
    if ($text.EndsWith([string][char]10)) { $text = $text.Substring(0, $text.Length - 1) }
    return $text
}

function Assert-StagedVersion([string]$Text, [string]$Version) {
    $lines = (Normalize-VersionText $Text).Split([char]10)
    if ($lines.Count -lt 4 -or $lines[0] -cne "OpenUT $Version") { throw 'Stage version identity differs.' }
    $count = switch -CaseSensitive ($lines[2]) {
        '種類 リリース' { 4 }
        '種類 開発版' { 4 }
        default { throw 'Unknown stage build kind.' }
    }
    if ($lines.Count -ne $count -or @($lines | Where-Object { $_ -eq '' }).Count) {
        throw 'Stage VERSION.txt has an unexpected line count.'
    }
}

# Start-Process joins its argument array; quote each Windows argv value first.
function ConvertTo-WindowsArgument([AllowEmptyString()][string]$Value) {
    if ($Value -match '[\x00-\x1f]') { throw 'Control characters are not valid build arguments.' }
    $escaped = [regex]::Replace($Value, '(\\*)"', {
        param($match)
        return ('\' * (2 * $match.Groups[1].Length + 1)) + '"'
    })
    $escaped = [regex]::Replace($escaped, '\\+$', {
        param($match)
        return '\' * (2 * $match.Length)
    })
    return '"' + $escaped + '"'
}

function Start-Native([string]$File, [string[]]$Arguments) {
    $commandLine = (@($Arguments | ForEach-Object { ConvertTo-WindowsArgument $_ }) -join ' ')
    return Start-Process -FilePath $File -ArgumentList $commandLine -PassThru
}

function Invoke-Native([string]$File, [string[]]$Arguments) {
    $process = Start-Native $File $Arguments
    try {
        if (!$process.WaitForExit(120000)) { throw 'Native installer process timed out.' }
        if ($process.ExitCode -ne 0) { throw "Native installer failed: exit $($process.ExitCode)." }
    } finally { $process.Dispose() }
}

function Get-AppVersion([string]$File) {
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
    $start.ArgumentList.Add('--version')
    $process = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(30000)) { throw 'OpenUT --version timed out.' }
        if ($process.ExitCode -ne 0 -or $stderr.GetAwaiter().GetResult() -ne '') {
            throw 'OpenUT --version failed.'
        }
        return Normalize-VersionText ($stdout.GetAwaiter().GetResult())
    } finally { $process.Dispose() }
}

function Invoke-VerifiedInno([hashtable]$Metadata, [scriptblock]$Install) {
    if ($Metadata.Hash -ine $script:InnoSha256) { throw 'Inno Setup SHA-256 differs.' }
    if ($Metadata.Status -cne 'Valid') { throw 'Inno Setup Authenticode signature is not valid.' }
    if ($Metadata.Publisher -cne 'Pyrsys B.V.') { throw 'Inno Setup publisher differs.' }
    & $Install
}

# Returns $null, without an error, when the key does not exist.
function Open-InstallKey {
    return [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($script:InstallKey.Substring('HKCU:\'.Length))
}

function Get-InstallState([string]$Folder, [string]$Shortcut) {
    # The running uninstaller may delete the key at any moment, so open it once
    # instead of checking for it first (#1150). A key deleted after it was opened
    # reads as $null or throws IOException; any other error still stops the job.
    $hasValue = $false
    $key = Open-InstallKey
    if ($null -ne $key) {
        try { $hasValue = $null -ne $key.GetValue('InstallDir') }
        catch [IO.IOException] { $hasValue = $false }
        finally { $key.Dispose() }
    }
    return @{
        Folder = Test-Path -LiteralPath $Folder
        UninstallKey = Test-Path -LiteralPath $script:UninstallKey
        InstallDir = $hasValue
        Shortcut = Test-Path -LiteralPath $Shortcut
    }
}

function Test-RemovalComplete([hashtable]$State) {
    return !$State.Folder -and !$State.UninstallKey -and !$State.InstallDir -and !$State.Shortcut
}

function Assert-CleanInstall([hashtable]$State) {
    if (!(Test-RemovalComplete $State)) { throw 'Installer smoke refuses existing OpenUT installation state.' }
}

function Wait-Uninstalled {
    param([scriptblock]$Observe, [scriptblock]$Elapsed, [scriptblock]$Pause, $Process = $null)
    while ($true) {
        $state = & $Observe
        $exited = $null -eq $Process -or $Process.HasExited
        if ($exited -and $null -ne $Process -and $Process.ExitCode -ne 0) {
            throw "Uninstaller failed: exit $($Process.ExitCode)."
        }
        $seconds = & $Elapsed
        if ($seconds -gt 60) { throw 'Uninstall state did not disappear within 60 seconds.' }
        if ((Test-RemovalComplete $state) -and $exited) { return }
        if ($seconds -ge 60) { throw 'Uninstall state did not disappear within 60 seconds.' }
        & $Pause
    }
}

function Assert-Installed([string]$Folder, [string]$Shortcut, [string]$ExpectedVersion, [string]$Version) {
    foreach ($item in @('OpenUT.exe', 'openut\driver.vrdrivermanifest')) {
        if (!(Test-Path -LiteralPath (Join-Path $Folder $item) -PathType Leaf)) { throw "Installed payload is missing: $item." }
    }
    if (!(Test-Path -LiteralPath (Join-Path $Folder 'licenses') -PathType Container)) { throw 'Installed licenses directory is missing.' }
    if (!(Test-Path -LiteralPath $Shortcut)) { throw 'Start menu shortcut is missing.' }
    if ((Get-ItemPropertyValue -LiteralPath $script:UninstallKey -Name DisplayVersion) -cne $Version) {
        throw 'Installed DisplayVersion differs.'
    }
    $registered = Get-ItemPropertyValue -LiteralPath $script:InstallKey -Name InstallDir
    if (![IO.Path]::GetFullPath($registered).TrimEnd('\').Equals(
        [IO.Path]::GetFullPath($Folder).TrimEnd('\'), [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Registered installation folder differs.'
    }
    if ((Get-AppVersion (Join-Path $Folder 'OpenUT.exe')) -cne $ExpectedVersion) {
        throw 'The complete installed --version output differs from VERSION.txt.'
    }
}

function Invoke-SmokeUninstall([string]$Folder, [string]$Shortcut, [string]$Log) {
    $process = Start-Native (Join-Path $Folder 'unins000.exe') @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$Log"
    )
    $timer = [Diagnostics.Stopwatch]::StartNew()
    try {
        Wait-Uninstalled -Observe { Get-InstallState $Folder $Shortcut } -Elapsed { $timer.Elapsed.TotalSeconds } -Pause { Start-Sleep -Milliseconds 250 } -Process $process
    } finally { $process.Dispose() }
}

function Invoke-SmokeCase {
    param($Setup, $Folder, $Shortcut, $ExpectedVersion, $Version, $Scratch, $Name, [bool]$Override)
    Assert-CleanInstall (Get-InstallState $Folder $Shortcut)
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', "/LOG=$Scratch\$Name-install.log")
    if ($Override) { $arguments += "/DIR=$Folder" }
    $complete = $false
    try {
        Invoke-Native $Setup $arguments
        Assert-Installed $Folder $Shortcut $ExpectedVersion $Version
        Copy-Item -LiteralPath "$Scratch\$Name-install.log" -Destination "$Scratch\$Name-first-install.log"
        Invoke-Native $Setup $arguments
        Assert-Installed $Folder $Shortcut $ExpectedVersion $Version
        Invoke-SmokeUninstall $Folder $Shortcut "$Scratch\$Name-uninstall.log"
        $complete = $true
        Write-Host "Installer smoke passed ($Name): $Folder"
    } finally {
        # Only this clean CI case may own the installed uninstaller; never remove old state.
        if (!$complete -and (Test-Path -LiteralPath (Join-Path $Folder 'unins000.exe'))) {
            try { Invoke-SmokeUninstall $Folder $Shortcut "$Scratch\$Name-cleanup.log" }
            catch { Write-Warning "CI smoke cleanup failed: $_" -WarningAction Continue }
        }
    }
}

function Install-InnoCompiler([string]$Scratch) {
    $tool = Join-Path $scratch 'inno'
    $download = Join-Path $scratch 'innosetup-7.1.1-x64.exe'
    Invoke-WebRequest -Uri $script:InnoUrl -OutFile $download
    $signature = Get-AuthenticodeSignature -LiteralPath $download
    $publisher = if ($null -ne $signature.SignerCertificate) {
        $signature.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
    } else { '' }
    Invoke-VerifiedInno @{ Hash = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash; Status = [string]$signature.Status; Publisher = $publisher } {
        Invoke-Native $download @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', "/DIR=$tool")
    }
    $iscc = Join-Path $tool 'ISCC.exe'
    $compilerVersion = @(& $iscc --version)
    if ($LASTEXITCODE -ne 0 -or $compilerVersion.Count -ne 1 -or $compilerVersion[0] -cne '7.1.1') {
        throw 'The private Inno compiler is not exactly 7.1.1.'
    }
    return $iscc
}

function Invoke-InstallerBuild {
    Assert-CiContext $IsWindows $env:GITHUB_ACTIONS $env:RUNNER_OS
    Assert-BuildInputs $Version $VersionInfoVersion $SourceDir $OutputDir $OutputBaseName
    if ([string]::IsNullOrWhiteSpace($env:RUNNER_TEMP) -or !(Test-Path -LiteralPath $env:RUNNER_TEMP)) {
        throw 'RUNNER_TEMP is required.'
    }
    $defaultFolder = Join-Path $env:LOCALAPPDATA 'Programs\OpenUT'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'OpenUT.lnk'
    Assert-CleanInstall (Get-InstallState $defaultFolder $shortcut)
    $versionFile = [IO.File]::ReadAllText((Join-Path $SourceDir 'VERSION.txt'))
    Assert-StagedVersion $versionFile $Version
    $expected = Normalize-VersionText $versionFile
    if ((Get-AppVersion (Join-Path $SourceDir 'OpenUT.exe')) -cne $expected) { throw 'Staged executable version differs.' }
    New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
    $scratch = Join-Path $env:RUNNER_TEMP ("openut-inno-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $scratch | Out-Null
    $iscc = Install-InnoCompiler $scratch
    $compilerArguments = @("/DAppVersion=$Version", "/DVersionInfoVersion=$VersionInfoVersion", "/DSourceDir=$SourceDir",
        "/DOutputDir=$OutputDir", "/DOutputBaseName=$OutputBaseName", (Join-Path $PSScriptRoot '..\..\installer\openut.iss'))
    & $iscc @compilerArguments
    if ($LASTEXITCODE -ne 0) { throw "Inno compilation failed: exit $LASTEXITCODE." }
    $setup = Join-Path $OutputDir "$OutputBaseName.exe"
    if (!(Test-Path -LiteralPath $setup)) { throw 'Expected installer output is missing.' }
    Invoke-SmokeCase $setup $defaultFolder $shortcut $expected $Version $scratch 'default' $false
    $overrideFolder = Join-Path $scratch 'install path with spaces\OpenUT'
    Invoke-SmokeCase $setup $overrideFolder $shortcut $expected $Version $scratch 'dir-override' $true
    Write-Host "Installer and smoke logs: $scratch"
}

# Import policy functions without starting downloads, installers, registry IO, or smoke.
if ($MyInvocation.InvocationName -ne '.') {
    & (Join-Path $PSScriptRoot 'build-installer.test.ps1')
    Invoke-InstallerBuild
}
