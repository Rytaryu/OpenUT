# No Windows IO or installer execution: import functions without invoking main.
. (Join-Path $PSScriptRoot 'build-installer.ps1')
$script:Passed = 0

function Assert-Equal($Actual, $Expected, [string]$Name) {
    if ($Actual -cne $Expected) { throw "Assertion failed: $Name." }
    $script:Passed++
}

function Assert-Throws([scriptblock]$Action, [string]$Name) {
    $threw = $false
    try { & $Action } catch { $threw = $true }
    if (!$threw) { throw "Expected failure: $Name." }
    $script:Passed++
}

function Assert-Succeeds([scriptblock]$Action, [string]$Name) {
    try { & $Action } catch { throw "Unexpected failure: $Name. $_" }
    $script:Passed++
}

foreach ($file in @('build-installer.ps1', 'build-installer.test.ps1')) {
    $tokens = $null
    $syntaxErrors = $null
    $null = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $file), [ref]$tokens, [ref]$syntaxErrors)
    Assert-Equal $syntaxErrors.Count 0 "Parser: $file"
}

Assert-Succeeds { Assert-CiContext $true 'true' 'Windows' } 'Windows GitHub Actions'
foreach ($context in @(
    @($false, 'true', 'Windows'), @($true, 'false', 'Windows'), @($true, 'true', 'Linux')
)) {
    Assert-Throws { Assert-CiContext @context } 'Non-CI/native Windows refusal'
}

$source = Join-Path ([IO.Path]::GetTempPath()) 'openut source stage'
$output = Join-Path ([IO.Path]::GetTempPath()) 'openut output'
$inputs = @{
    Version = '0.1.0-beta.1'; VersionInfoVersion = '0.1.0.0'; SourceDir = $source
    OutputDir = $output; OutputBaseName = 'OpenUT-0.1.0-beta.1-windows-x64-setup'
}
Assert-Succeeds { Assert-BuildInputs @inputs } 'Five build inputs with spaces'
foreach ($name in @('Version', 'VersionInfoVersion', 'SourceDir', 'OutputDir', 'OutputBaseName')) {
    $missing = $inputs.Clone()
    $missing[$name] = ''
    Assert-Throws { Assert-BuildInputs @missing } "Missing input $name"
}
$bad = $inputs.Clone(); $bad.OutputBaseName = '../setup'
Assert-Throws { Assert-BuildInputs @bad } 'No basename traversal'
$bad = $inputs.Clone(); $bad.VersionInfoVersion = '65536.1.2.0'
Assert-Throws { Assert-BuildInputs @bad } 'No oversized fixed version component'
$bad = $inputs.Clone(); $bad.OutputDir = Join-Path $source 'generated'
Assert-Throws { Assert-BuildInputs @bad } 'No installer inside source stage'
$bad = $inputs.Clone(); $bad.SourceDir = '.'
Assert-Throws { Assert-BuildInputs @bad } 'No relative source stage'

foreach ($case in @(
    @{ Input = ''; Expected = '""' },
    @{ Input = '/VERYSILENT'; Expected = '"/VERYSILENT"' },
    @{ Input = 'C:\folder with spaces\'; Expected = '"C:\folder with spaces\\"' },
    @{ Input = '/DIR=C:\folder with spaces\'; Expected = '"/DIR=C:\folder with spaces\\"' },
    @{ Input = 'a"b'; Expected = '"a\"b"' },
    @{ Input = 'a\"b'; Expected = '"a\\\"b"' },
    @{ Input = '日本語の場所'; Expected = '"日本語の場所"' }
)) {
    Assert-Equal (ConvertTo-WindowsArgument $case.Input) $case.Expected 'Windows argv quoting'
}
Assert-Throws { ConvertTo-WindowsArgument ("line" + [char]10 + 'break') } 'No control characters'

$lf = [string][char]10
$crlf = [string][char]13 + [char]10
$release = @('OpenUT 1.2.3', 'コミット 1234567', '種類 リリース', '使える機能 電源の操作') -join $lf
$development = @('OpenUT 0.1.0-beta.1', 'コミット 1234567', '種類 開発版', '使える機能 電源の操作') -join $lf
Assert-Succeeds { Assert-StagedVersion ($release + $lf) '1.2.3' } 'Four release lines'
Assert-Succeeds { Assert-StagedVersion ($development + $lf) '0.1.0-beta.1' } 'Four development lines'
foreach ($case in @(
    @{ Text = $release; Version = '1.2.3' },
    @{ Text = $development; Version = '0.1.0-beta.1' }
)) {
    $text = $case.Text
    $version = $case.Version
    Assert-Succeeds { Assert-StagedVersion $text $version } 'Version without a final newline'
    Assert-Succeeds { Assert-StagedVersion ($text.Replace($lf, $crlf) + $crlf) $version } 'Four CRLF version lines'
    Assert-Throws { Assert-StagedVersion ($text + $lf + '確かめる前 トラッキング' + $lf) $version } 'No legacy fifth version line'
    Assert-Throws { Assert-StagedVersion ($text + $lf + $lf) $version } 'No extra version lines'
    Assert-Throws { Assert-StagedVersion $text '9.9.9' } 'Version identity must match'
    Assert-Throws { Assert-StagedVersion (($text.Split([char]10)[0..2]) -join $lf) $version } 'No missing feature line'
    Assert-Throws { Assert-StagedVersion $text.Replace('コミット 1234567', '') $version } 'No blank commit line'
    Assert-Throws { Assert-StagedVersion $text.Replace('使える機能 電源の操作', '') $version } 'No blank feature line'
    Assert-Throws { Assert-StagedVersion $text.Replace($lf, [string][char]13) $version } 'No lone carriage return'
}
Assert-Equal (Normalize-VersionText ($release.Replace($lf, $crlf) + $crlf)) $release 'CRLF/LF comparison'
Assert-Throws { Assert-StagedVersion $release.Replace('種類 リリース', '種類 不明') '1.2.3' } 'No unknown build kind'
Assert-Throws { Assert-StagedVersion $release.Replace('種類 リリース', '種類 release') '1.2.3' } 'No mistyped build kind'
Assert-Throws { Assert-StagedVersion '' '1.2.3' } 'No empty version output'
Assert-Equal ((Normalize-VersionText $release) -ceq (Normalize-VersionText $release.Replace('1234567', '7654321'))) $false 'Full output comparison preserves commit'
Assert-Equal ((Normalize-VersionText $release) -ceq (Normalize-VersionText $release.Replace('電源の操作', 'トラッキング'))) $false 'Full output comparison preserves features'
Assert-Equal ((Normalize-VersionText $release) -ceq (Normalize-VersionText $release.Replace('種類 リリース', '種類 開発版'))) $false 'Full output comparison preserves build kind'

$valid = @{ Hash = $script:InnoSha256; Status = 'Valid'; Publisher = 'Pyrsys B.V.' }
foreach ($change in @(
    @{ Field = 'Hash'; Value = ('0' * 64) },
    @{ Field = 'Status'; Value = 'NotSigned' },
    @{ Field = 'Status'; Value = 'UnknownError' },
    @{ Field = 'Publisher'; Value = 'Fake Pyrsys B.V.' },
    @{ Field = 'Publisher'; Value = '' }
)) {
    $metadata = $valid.Clone()
    $metadata[$change.Field] = $change.Value
    $called = [pscustomobject]@{ Count = 0 }
    Assert-Throws { Invoke-VerifiedInno $metadata { $called.Count++ } } "Invalid Inno $($change.Field)"
    Assert-Equal $called.Count 0 'Rejected metadata cannot launch the installer'
}
$called = [pscustomobject]@{ Count = 0 }
$metadata = $valid.Clone(); $metadata.Hash = $metadata.Hash.ToUpperInvariant()
Invoke-VerifiedInno $metadata { $called.Count++ }
Assert-Equal $called.Count 1 'Only verified metadata reaches installation'

$empty = @{ Folder = $false; UninstallKey = $false; InstallDir = $false; Shortcut = $false }
Assert-Succeeds { Assert-CleanInstall $empty } 'Clean initial installation state'
foreach ($name in @('Folder', 'UninstallKey', 'InstallDir', 'Shortcut')) {
    $old = $empty.Clone(); $old[$name] = $true
    Assert-Throws { Assert-CleanInstall $old } "Refuse existing $name"
    Assert-Equal (Test-RemovalComplete $old) $false "Removal still requires $name"
    $clock = [pscustomobject]@{ Seconds = 0 }
    Assert-Throws {
        Wait-Uninstalled -Observe { $old } -Elapsed { $clock.Seconds } -Pause { $clock.Seconds += 10 }
    } "Timeout when $name remains"
    Assert-Equal $clock.Seconds 60 'Every remaining-state condition has the same 60-second bound'
}

$clock = [pscustomobject]@{ Seconds = 0 }
$parent = [pscustomobject]@{ HasExited = $true; ExitCode = 0 }
Wait-Uninstalled -Observe {
    @{ Folder = ($clock.Seconds -lt 20); UninstallKey = $false; InstallDir = $false; Shortcut = $false }
} -Elapsed { $clock.Seconds } -Pause { $clock.Seconds += 5 } -Process $parent
Assert-Equal $clock.Seconds 20 'Parent exit is not proof of removal'
Assert-Succeeds {
    Wait-Uninstalled -Observe { $empty } -Elapsed { 60 } -Pause { throw 'must not sleep' }
} 'Removal observed at exactly 60 seconds is in time'
Assert-Throws {
    Wait-Uninstalled -Observe { $empty } -Elapsed { 61 } -Pause { throw 'must not sleep' }
} 'A late complete state must not pass the deadline'
$parent = [pscustomobject]@{ HasExited = $true; ExitCode = 7 }
Assert-Throws {
    Wait-Uninstalled -Observe { $empty } -Elapsed { 0 } -Pause { throw 'must not sleep' } -Process $parent
} 'Nonzero uninstaller exit is rejected'

Write-Host "PowerShell installer policy tests passed: $script:Passed"
