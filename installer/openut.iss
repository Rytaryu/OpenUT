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
LanguageDetectionMethod=uilanguage
UsePreviousLanguage=yes
SetupArchitecture=x64
CloseApplications=no
SetupMutex=OpenUTSetup
UninstallDisplayIcon={app}\OpenUT.exe
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
SetupIconFile={#SourcePath}\..\docs\design\ui\icons\openut.ico
WizardSmallImageFile={#SourcePath}\..\docs\design\ui\icons\setup-small-58.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-77.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-97.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-116.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-124.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-143.png,{#SourcePath}\..\docs\design\ui\icons\setup-small-159.png

[Languages]
; Add only released languages. List English first for fallback.
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "chinesetraditional"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[Messages]
english.SelectTasksLabel2=Select the additional tasks you would like Setup to perform while installing [name], then click Install.
japanese.SelectTasksLabel2=[name] インストール時に実行する追加タスクを選択して、「インストール」をクリックしてください。
chinesesimplified.SelectTasksLabel2=选择您想要安装程序在安装 [name] 时执行的附加任务，然后点击“安装”。
chinesetraditional.SelectTasksLabel2=請選擇安裝 [name] 時要執行的附加工作，然後按 「安裝」 繼續。
korean.SelectTasksLabel2=[name] 설치 중에 진행할 추가 작업을 선택한 후 설치를 클릭하세요.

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
english.PrepareOpenUtRunning=Please close OpenUT, then try again.
english.PrepareSteamVrRunning=Please close SteamVR, then try again.
english.UninstallOpenUtRunning=Please close OpenUT, then try uninstalling again.
english.UninstallSteamVrRunning=Please close SteamVR, then try uninstalling again.
english.UninstallUnknown=Please close OpenUT and SteamVR, then try uninstalling again. If this message keeps appearing, see the page below.
english.UnregisterFailed=Please follow the steps on the page below to remove the OpenUT registration left in SteamVR.
english.RestoreHubFailed=Please follow the steps on the page below to turn the VIVE Hub driver for SteamVR back on.
english.CleanupUnknown=Please follow the steps on the page below to check the OpenUT registration in SteamVR and the VIVE Hub driver for SteamVR.
english.LaunchOpenUt=Launch OpenUT
japanese.PrepareOpenUtRunning=OpenUT を終了してから、やり直してください。
japanese.PrepareSteamVrRunning=SteamVR を終了してから、やり直してください。
japanese.UninstallOpenUtRunning=OpenUT を終了してから、もう一度アンインストールしてください。
japanese.UninstallSteamVrRunning=SteamVR を終了してから、もう一度アンインストールしてください。
japanese.UninstallUnknown=OpenUT と SteamVR を終了してから、もう一度アンインストールしてください。くり返し出るときは、次のページを見てください。
japanese.UnregisterFailed=SteamVR に残った OpenUT の登録を、次のページの手順で外してください。
japanese.RestoreHubFailed=VIVE Hub の SteamVR ドライバーを、次のページの手順で有効に戻してください。
japanese.CleanupUnknown=SteamVR への OpenUT の登録と、VIVE Hub の SteamVR ドライバーを、次のページの手順で確認してください。
japanese.LaunchOpenUt=OpenUT を起動する
chinesesimplified.PrepareOpenUtRunning=请退出 OpenUT，然后重试。
chinesesimplified.PrepareSteamVrRunning=请退出 SteamVR，然后重试。
chinesesimplified.UninstallOpenUtRunning=请退出 OpenUT，然后重新卸载。
chinesesimplified.UninstallSteamVrRunning=请退出 SteamVR，然后重新卸载。
chinesesimplified.UninstallUnknown=请退出 OpenUT 和 SteamVR，然后重新卸载。如果此消息反复出现，请查看以下页面。
chinesesimplified.UnregisterFailed=请按照以下页面中的步骤，移除残留在 SteamVR 中的 OpenUT 注册。
chinesesimplified.RestoreHubFailed=请按照以下页面中的步骤，重新启用 VIVE Hub 的 SteamVR 驱动程序。
chinesesimplified.CleanupUnknown=请按照以下页面中的步骤，检查 SteamVR 中的 OpenUT 注册和 VIVE Hub 的 SteamVR 驱动程序。
chinesesimplified.LaunchOpenUt=启动 OpenUT
chinesetraditional.PrepareOpenUtRunning=請關閉 OpenUT，然後再試一次。
chinesetraditional.PrepareSteamVrRunning=請關閉 SteamVR，然後再試一次。
chinesetraditional.UninstallOpenUtRunning=請關閉 OpenUT，然後再次解除安裝。
chinesetraditional.UninstallSteamVrRunning=請關閉 SteamVR，然後再次解除安裝。
chinesetraditional.UninstallUnknown=請關閉 OpenUT 和 SteamVR，然後再次解除安裝。如果此訊息重複出現，請查看以下頁面。
chinesetraditional.UnregisterFailed=請依照以下頁面的步驟，移除殘留在 SteamVR 中的 OpenUT 註冊。
chinesetraditional.RestoreHubFailed=請依照以下頁面的步驟，重新啟用 VIVE Hub 的 SteamVR 驅動程式。
chinesetraditional.CleanupUnknown=請依照以下頁面的步驟，檢查 SteamVR 中的 OpenUT 註冊和 VIVE Hub 的 SteamVR 驅動程式。
chinesetraditional.LaunchOpenUt=啟動 OpenUT
korean.PrepareOpenUtRunning=OpenUT를 종료한 후 다시 시도하세요.
korean.PrepareSteamVrRunning=SteamVR을 종료한 후 다시 시도하세요.
korean.UninstallOpenUtRunning=OpenUT를 종료한 후 다시 제거하세요.
korean.UninstallSteamVrRunning=SteamVR을 종료한 후 다시 제거하세요.
korean.UninstallUnknown=OpenUT와 SteamVR을 종료한 후 다시 제거하세요. 이 메시지가 계속 표시되면 다음 페이지를 확인하세요.
korean.UnregisterFailed=SteamVR에 남아 있는 OpenUT 등록을 다음 페이지의 방법에 따라 해제하세요.
korean.RestoreHubFailed=다음 페이지의 방법에 따라 VIVE Hub의 SteamVR 드라이버를 다시 켜세요.
korean.CleanupUnknown=다음 페이지의 방법에 따라 SteamVR의 OpenUT 등록과 VIVE Hub의 SteamVR 드라이버를 확인하세요.
korean.LaunchOpenUt=OpenUT 실행
; The guide directory comes from languages.toml, separately from translated text.
english.UpdateGuideDir=docs/guide/en
japanese.UpdateGuideDir=docs/guide
chinesesimplified.UpdateGuideDir=docs/guide/en
chinesetraditional.UpdateGuideDir=docs/guide/en
korean.UpdateGuideDir=docs/guide/en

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
  Log('OpenUT active language: ' + ActiveLanguage);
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

function UpdateAndUninstallGuideUrl: String;
begin
  Result := 'https://github.com/Rytaryu/OpenUT/blob/v{#AppVersion}/' +
    CustomMessage('UpdateGuideDir') + '/update-and-uninstall.md';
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
      UpdateAndUninstallGuideUrl;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Warning: String;
  Launched: Boolean;
begin
  if CurUninstallStep = usUninstall then
  begin
    Log('OpenUT active language: ' + ActiveLanguage);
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
        UpdateAndUninstallGuideUrl,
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
