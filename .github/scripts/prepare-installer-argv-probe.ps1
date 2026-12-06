# Compile only the production argument functions; never install an application.
. (Join-Path $PSScriptRoot 'build-installer.ps1')

function New-InnoArgumentProbeSource([string]$Production, [string]$Output) {
    $functions = foreach ($name in @('QuoteArgument', 'ReadOption', 'UpdatedArguments')) {
        $matches = [regex]::Matches($Production, "(?ms)^function $name\b.*?^end;")
        if ($matches.Count -ne 1) { throw "Expected one production function: $name." }
        $matches[0].Value
    }
    return @"
[Setup]
AppId=OpenUT.ArgumentProbe
AppName=OpenUT argument probe
AppVersion=0.1.0-beta.2
VersionInfoVersion=0.1.0.0
SetupArchitecture=x64
CreateAppDir=no
Uninstallable=no
PrivilegesRequired=lowest
OutputDir=$Output
OutputBaseFilename=OpenUT-0.1.0-beta.2-windows-x64-setup
[Code]
$($functions -join "`n`n")
function JsonString(const Value: String): String;
var I: Integer;
begin
  Result := '"';
  for I := 1 to Length(Value) do
    case Value[I] of
      '"': Result := Result + '\"';
      '\': Result := Result + '\\';
      #8: Result := Result + '\b';
      #9: Result := Result + '\t';
      #10: Result := Result + '\n';
      #12: Result := Result + '\f';
      #13: Result := Result + '\r';
    else
      Result := Result + Value[I];
    end;
  Result := Result + '"';
end;

function InitializeSetup: Boolean;
var I: Integer; Text, Value: String; Lines: TArrayOfString;
begin
  Result := False;
  Text := '{"arguments":[';
  for I := 1 to ParamCount do
  begin
    if I > 1 then Text := Text + ',';
    Text := Text + JsonString(ParamStr(I));
  end;
  Text := Text + '],"updated_arguments":' + JsonString(UpdatedArguments(''));
  ReadOption('OPENUTCONFIG', Value);
  Text := Text + ',"options":{"config":' + JsonString(Value);
  ReadOption('LOG', Value);
  Text := Text + ',"log":' + JsonString(Value);
  ReadOption('OPENUTAUTOSTART', Value);
  Text := Text + ',"autostart":' + JsonString(Value);
  ReadOption('OPENUTUPDATE', Value);
  Text := Text + ',"update":' + JsonString(Value) + '}}';
  SetArrayLength(Lines, 1);
  Lines[0] := Text;
  SaveStringsToUTF8File(GetEnv('OPENUT_ARGV_PROBE_RESULT'), Lines, False);
end;
"@
}

function Invoke-InnoArgumentProbePreparation {
    Assert-CiContext $IsWindows $env:GITHUB_ACTIONS $env:RUNNER_OS
    & (Join-Path $PSScriptRoot 'build-installer.test.ps1')
    if ([string]::IsNullOrWhiteSpace($env:RUNNER_TEMP) -or
        ![IO.Path]::IsPathFullyQualified($env:RUNNER_TEMP) -or
        !(Test-Path -LiteralPath $env:RUNNER_TEMP -PathType Container) -or
        [string]::IsNullOrWhiteSpace($env:GITHUB_ENV)) { throw 'Private Windows runner paths are required.' }
    $scratch = Join-Path $env:RUNNER_TEMP ("openut argv 日本語 " + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $scratch | Out-Null
    $iscc = Install-InnoCompiler $scratch
    $production = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\..\installer\openut.iss'))
    $source = Join-Path $scratch 'argv-probe.iss'
    [IO.File]::WriteAllText($source, (New-InnoArgumentProbeSource $production $scratch), [Text.UTF8Encoding]::new($false))
    & $iscc $source
    if ($LASTEXITCODE -ne 0) { throw 'Inno argument probe compilation failed.' }
    $probe = Join-Path $scratch 'OpenUT-0.1.0-beta.2-windows-x64-setup.exe'
    if (!(Test-Path -LiteralPath $probe -PathType Leaf)) { throw 'Compiled Inno argument probe is missing.' }
    Add-Content -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Value "OPENUT_INNO_ARGV_PROBE=$probe"
    Add-Content -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Value "OPENUT_ARGV_PROBE_RESULT=$(Join-Path $scratch 'result.json')"
}

if ($MyInvocation.InvocationName -ne '.') { Invoke-InnoArgumentProbePreparation }
