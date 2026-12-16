; Inno Setup 7.1.1. Both workflows supply these five definitions.
#ifndef AppVersion
  #error AppVersion is required
#endif
#ifndef VersionInfoVersion
  #error VersionInfoVersion is required
#endif
#ifndef SourceDir
  #error SourceDir is required
#endif
#ifndef OutputDir
  #error OutputDir is required
#endif
#ifndef OutputBaseName
  #error OutputBaseName is required
#endif

[Setup]
AppId={{85D42131-E667-4ED4-A17F-1886E05D6D74}
AppName=OpenUT
AppVersion={#AppVersion}
AppPublisher=OpenUT
AppSupportURL=https://github.com/Rytaryu/OpenUT
VersionInfoVersion={#VersionInfoVersion}
VersionInfoTextVersion={#AppVersion}
DefaultDirName={autopf}\OpenUT
PrivilegesRequired=lowest
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyPage=yes
ShowLanguageDialog=no
SetupArchitecture=x64
CloseApplications=no
SetupMutex=OpenUTSetup
UninstallDisplayIcon={app}\OpenUT.exe
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
SetupIconFile={#SourcePath}\..\docs\design\ui\icons\openut.ico
WizardSmallImageFile={#SourcePath}\..\docs\design\ui\icons\setup-small-58.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-77.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-97.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-116.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-124.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-143.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-159.png

[Languages]
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[Messages]
SelectTasksLabel2=[name] インストール時に実行する追加タスクを選択して、「インストール」をクリックしてください。

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Extract the new version's check before touching the installed application.
Source: "{#SourceDir}\OpenUT.exe"; DestDir: "{tmp}"; DestName: "openut-setup-check.exe"; Flags: dontcopy
Source: "{#SourceDir}\OpenUT.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\openut\*"; DestDir: "{app}\openut"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\OpenUT"; Filename: "{app}\OpenUT.exe"; WorkingDir: "{app}"; AppUserModelID: "Rytaryu.OpenUT"
Name: "{autodesktop}\OpenUT"; Filename: "{app}\OpenUT.exe"; WorkingDir: "{app}"; Tasks: desktopicon; AppUserModelID: "Rytaryu.OpenUT"

[Registry]
Root: HKCU; Subkey: "Software\OpenUT"; ValueType: string; ValueName: "InstallDir"; ValueData: "{app}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\OpenUT\updates"
Type: filesandordirs; Name: "{localappdata}\OpenUT\dongle\sessions"
Type: filesandordirs; Name: "{localappdata}\OpenUT\motion"

[Run]
Filename: "{app}\OpenUT.exe"; WorkingDir: "{app}"; Description: "{cm:LaunchOpenUt}"; Flags: postinstall nowait skipifsilent; Check: IsInteractiveLaunch
Filename: "{app}\OpenUT.exe"; Parameters: "{code:UpdatedArguments}"; WorkingDir: "{app}"; Flags: nowait; Check: HasUpdateMarker

[CustomMessages]
PrepareOpenUtRunning=OpenUT を終了してから、やり直してください。
PrepareSteamVrRunning=SteamVR を終了してから、やり直してください。
UninstallOpenUtRunning=OpenUT を終了してから、もう一度アンインストールしてください。
UninstallSteamVrRunning=SteamVR を終了してから、もう一度アンインストールしてください。
UninstallUnknown=OpenUT と SteamVR を終了してから、もう一度アンインストールしてください。くり返し出るときは、次のページを見てください。
UnregisterFailed=SteamVR に残った OpenUT の登録を、次のページの手順で外してください。
RestoreHubFailed=VIVE Hub の SteamVR ドライバーを、次のページの手順で有効に戻してください。
CleanupUnknown=SteamVR への OpenUT の登録と、VIVE Hub の SteamVR ドライバーを、次のページの手順で確認してください。
LaunchOpenUt=OpenUT を起動する

[Code]
var
  CleanupResult: Integer;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID in [wpSelectTasks, wpReady] then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall)
  else if CurPageID = wpFinished then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonFinish)
  else
    WizardForm.NextButton.Caption := SetupMessage(msgButtonNext);
end;

{ Preserve one Windows argv value, including quotes and trailing backslashes.
  AddQuotes alone does not escape either before the closing quote. }
function QuoteArgument(const Value: String): String;
var
  I, J, Slashes: Integer;
begin
  Result := '"';
  Slashes := 0;
  for I := 1 to Length(Value) do
  begin
    if Value[I] = '\' then
      Slashes := Slashes + 1
    else
    begin
      if Value[I] = '"' then
        Slashes := Slashes * 2 + 1;
      for J := 1 to Slashes do
        Result := Result + '\';
      Result := Result + Value[I];
      Slashes := 0;
    end;
  end;
  for J := 1 to Slashes * 2 do
    Result := Result + '\';
  Result := Result + '"';
end;

{ First occurrence wins. Do not reinterpret or append the original command tail. }
function ReadOption(const Name: String; var Value: String): Boolean;
var
  I: Integer;
  Prefix, Argument: String;
begin
  Result := False;
  Value := '';
  Prefix := '/' + Name + '=';
  for I := 1 to ParamCount do
  begin
    Argument := ParamStr(I);
    if CompareText(Copy(Argument, 1, Length(Prefix)), Prefix) = 0 then
    begin
      Value := Copy(Argument, Length(Prefix) + 1, Length(Argument));
      Result := True;
      Exit;
    end;
  end;
end;

function HasUpdateMarker: Boolean;
var
  Value: String;
begin
  Result := ReadOption('OPENUTUPDATE', Value);
end;

function IsInteractiveLaunch: Boolean;
begin
  Result := not HasUpdateMarker;
end;

function UpdatedArguments(Param: String): String;
var
  Value: String;
begin
  ReadOption('OPENUTUPDATE', Value);
  Result := '--updated-from ' + QuoteArgument(Value);
  if ReadOption('OPENUTAUTOSTART', Value) and (Value = '1') then
    Result := Result + ' --autostart';
  if ReadOption('OPENUTRECORD', Value) and (Value = '1') then
    Result := Result + ' --record';
  if ReadOption('OPENUTCONFIG', Value) then
    Result := Result + ' --config ' + QuoteArgument(Value);
end;

{ Exec false returns a Windows error, not an application exit code. }
function ExecuteHidden(const Filename, Parameters, WorkingDirectory: String;
  var Launched: Boolean): Integer;
var
  ExitCode: Integer;
begin
  Result := -1;
  Launched := False;
  try
    Launched := Exec(Filename, Parameters, WorkingDirectory, SW_HIDE,
      ewWaitUntilTerminated, ExitCode);
    if Launched then
      Result := ExitCode;
  except
    Log('OpenUT installer helper could not run.');
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ExitCode: Integer;
  Launched: Boolean;
begin
  Result := '';
  try
    ExtractTemporaryFile('openut-setup-check.exe');
    ExitCode := ExecuteHidden(ExpandConstant('{tmp}\openut-setup-check.exe'),
      'installer prepare ' + QuoteArgument(ExpandConstant('{app}')),
      ExpandConstant('{tmp}'), Launched);
    case ExitCode of
      0: Log('OpenUT installer preparation succeeded.');
      10: Result := CustomMessage('PrepareOpenUtRunning');
      11: Result := CustomMessage('PrepareSteamVrRunning');
    else
      Log('OpenUT installer preparation could not be checked; continuing.');
    end;
  except
    Result := '';
    Log('OpenUT installer preparation helper could not be extracted; continuing.');
  end;
end;

function CleanupWarning: String;
begin
  case CleanupResult of
    0: Result := '';
    20: Result := CustomMessage('UnregisterFailed');
    21: Result := CustomMessage('RestoreHubFailed');
    22: Result := CustomMessage('UnregisterFailed') + #13#10#13#10 +
      CustomMessage('RestoreHubFailed');
  else
    Result := CustomMessage('CleanupUnknown');
  end;
  if Result <> '' then
    Result := Result + #13#10#13#10 +
      'https://github.com/Rytaryu/OpenUT/blob/v{#AppVersion}/docs/guide/update-and-uninstall.md';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Warning: String;
  Launched: Boolean;
begin
  if CurUninstallStep = usUninstall then
  begin
    CleanupResult := ExecuteHidden(ExpandConstant('{app}\OpenUT.exe'),
      'installer uninstall', ExpandConstant('{app}'), Launched);
    { Keep Abort outside ExecuteHidden's exception handler: no files are removed. }
    if CleanupResult = 10 then
    begin
      SuppressibleMsgBox(CustomMessage('UninstallOpenUtRunning'), mbError, MB_OK, IDOK);
      Abort;
    end;
    if CleanupResult = 11 then
    begin
      SuppressibleMsgBox(CustomMessage('UninstallSteamVrRunning'), mbError, MB_OK, IDOK);
      Abort;
    end;
    { An unexpected application exit cannot prove that the process check finished. }
    if Launched and (CleanupResult <> 0) and (CleanupResult <> 20) and
      (CleanupResult <> 21) and (CleanupResult <> 22) then
    begin
      SuppressibleMsgBox(CustomMessage('UninstallUnknown') + #13#10#13#10 +
        'https://github.com/Rytaryu/OpenUT/blob/v{#AppVersion}/docs/guide/update-and-uninstall.md',
        mbError, MB_OK, IDOK);
      Abort;
    end;
    if CleanupResult <> 0 then
      Log('OpenUT uninstall cleanup did not finish successfully; continuing.');
  end
  else if CurUninstallStep = usPostUninstall then
  begin
    Warning := CleanupWarning;
    if Warning <> '' then
      SuppressibleMsgBox(Warning, mbError, MB_OK, IDOK);
  end;
end;
