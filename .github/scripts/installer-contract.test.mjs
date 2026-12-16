import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const script = readFileSync(new URL('../../installer/openut.iss', import.meta.url), 'utf8');
const rust = readFileSync(new URL('../../src/installer.rs', import.meta.url), 'utf8');
const sections = new Map([...script.matchAll(/^\[([^\]]+)\]\r?\n([\s\S]*?)(?=^\[|$(?![\s\S]))/gm)]
  .map(([, name, body]) => [name, body]));
const lines = name => sections.get(name).split(/\r?\n/)
  .map(line => line.trim()).filter(line => line && !line.startsWith(';'));
const setup = Object.fromEntries(lines('Setup').map(line => {
  const equal = line.indexOf('=');
  return [line.slice(0, equal), line.slice(equal + 1)];
}));

test('installer uses the approved symbol and all seven native-DPI wizard images', () => {
  assert.equal(setup.SetupIconFile, '{#SourcePath}\\..\\docs\\design\\ui\\icons\\openut.ico');
  assert.deepEqual(setup.WizardSmallImageFile.split(','), [58, 77, 97, 116, 124, 143, 159]
    .map(size => `{#SourcePath}\\..\\docs\\design\\ui\\icons\\setup-small-${size}.png`));
  // SourcePath belongs to the root .iss, not the staged payload SourceDir.
  // The same paths must work in build.yml and release.yml's private staging.
  for (const file of [setup.SetupIconFile, ...setup.WizardSmallImageFile.split(',')]) {
    const relative = file.replace('{#SourcePath}\\..\\', '../../').replaceAll('\\', '/');
    const bytes = readFileSync(new URL(relative, import.meta.url));
    assert.ok(bytes.length > 0);
  }
});
const fields = line => Object.fromEntries([...line.matchAll(/(?:^|;)\s*(\w+):\s*(?:"([^"]*)"|([^;]*))/g)]
  .map(([, name, quoted, plain]) => [name, quoted ?? plain.trim()]));
const constant = name => {
  const match = rust.match(new RegExp(`pub const ${name}: &str = (r)?"([^"\\n]*)";`));
  assert.ok(match, name);
  return match[1] ? match[2] : JSON.parse(`"${match[2]}"`);
};
const code = name => sections.get('Code').match(new RegExp(
  `^(?:function|procedure) ${name}\\b[\\s\\S]*?(?=^(?:function|procedure) |$(?![\\s\\S]))`, 'm'))?.[0];

test('installer and uninstaller copy matches the approved Japanese messages exactly', () => {
  const messages = Object.fromEntries(sections.get('CustomMessages').split(/\r?\n/)
    .filter(line => line && !line.startsWith(';')).map(line => {
      const equal = line.indexOf('=');
      return [line.slice(0, equal), line.slice(equal + 1)];
    }));
  assert.deepEqual(messages, {
    PrepareOpenUtRunning: 'OpenUT を終了してから、やり直してください。',
    PrepareSteamVrRunning: 'SteamVR を終了してから、やり直してください。',
    UninstallOpenUtRunning: 'OpenUT を終了してから、もう一度アンインストールしてください。',
    UninstallSteamVrRunning: 'SteamVR を終了してから、もう一度アンインストールしてください。',
    UninstallUnknown: 'OpenUT と SteamVR を終了してから、もう一度アンインストールしてください。くり返し出るときは、次のページを見てください。',
    UnregisterFailed: 'SteamVR に残った OpenUT の登録を、次のページの手順で外してください。',
    RestoreHubFailed: 'VIVE Hub の SteamVR ドライバーを、次のページの手順で有効に戻してください。',
    CleanupUnknown: 'SteamVR への OpenUT の登録と、VIVE Hub の SteamVR ドライバーを、次のページの手順で確認してください。',
    LaunchOpenUt: 'OpenUT を起動する',
  });
  assert.deepEqual(lines('Messages'), [
    'SelectTasksLabel2=[name] インストール時に実行する追加タスクを選択して、「インストール」をクリックしてください。',
  ], 'only the task explanation is overridden; standard button translations remain available');
  assert.deepEqual(lines('Tasks').map(fields), [{
    Name: 'desktopicon', Description: '{cm:CreateDesktopIcon}',
    GroupDescription: '{cm:AdditionalIcons}', Flags: 'unchecked',
  }]);
});

test('the last task page says Install and other pages restore their standard captions', () => {
  assert.equal(setup.DisableReadyPage, 'yes');
  const pageChanged = code('CurPageChanged');
  assert.ok(pageChanged, 'the wizard page-change callback is present');
  assert.match(pageChanged, /if CurPageID in \[wpSelectTasks, wpReady\] then\s+WizardForm\.NextButton\.Caption := SetupMessage\(msgButtonInstall\)\s+else if CurPageID = wpFinished then\s+WizardForm\.NextButton\.Caption := SetupMessage\(msgButtonFinish\)\s+else\s+WizardForm\.NextButton\.Caption := SetupMessage\(msgButtonNext\);/);
  assert.equal([...pageChanged.matchAll(/NextButton\.Caption\s*:=/g)].length, 3);
});

test('installer identity and InstallDir registration match the application constants', () => {
  assert.equal(setup.AppId, `{${constant('APP_ID')}`);
  const registrations = lines('Registry').map(fields);
  assert.equal(registrations.length, 1);
  const registration = registrations[0];
  assert.equal(registration.Root, 'HKCU');
  assert.equal(registration.Subkey, constant('INSTALL_REGISTRY_KEY'));
  assert.equal(registration.ValueName, constant('INSTALL_DIR_VALUE'));
  assert.equal(registration.ValueData, '{app}');
  assert.ok(registration.Flags.includes('uninsdeletevalue'));
  assert.ok(registration.Flags.includes('uninsdeletekeyifempty'));
  const shortcuts = lines('Icons').map(fields);
  assert.deepEqual(shortcuts, [
    { Name: '{autoprograms}\\OpenUT', Filename: '{app}\\OpenUT.exe', WorkingDir: '{app}',
      AppUserModelID: constant('APP_USER_MODEL_ID') },
    { Name: '{autodesktop}\\OpenUT', Filename: '{app}\\OpenUT.exe', WorkingDir: '{app}',
      Tasks: 'desktopicon', AppUserModelID: constant('APP_USER_MODEL_ID') },
  ]);
});

test('installer branches and continuation codes match the Rust exit-code mappings', () => {
  const check = rust.match(/impl CheckResult \{([\s\S]*?)\n    pub fn line\b/)?.[1];
  assert.ok(check, 'the actual CheckResult exit-code implementation is present');
  const checks = Object.fromEntries(['OpenUtRunning', 'SteamVrRunning', 'Unknown'].map(name => {
    const arm = check.match(new RegExp(`Self::${name}\\s*=>\\s*(-?\\d+)`));
    assert.ok(arm, name);
    return [name, Number(arm[1])];
  }));
  assert.deepEqual(checks, { OpenUtRunning: 10, SteamVrRunning: 11, Unknown: 12 });
  const prepare = code('PrepareToInstall');
  const uninstall = code('CurUninstallStepChanged');
  for (const name of ['OpenUtRunning', 'SteamVrRunning']) {
    assert.match(prepare, new RegExp(`\\b${checks[name]}: Result := CustomMessage\\('Prepare${name}'\\)`));
    assert.match(uninstall, new RegExp(`CleanupResult = ${checks[name]} then\\s+begin\\s+SuppressibleMsgBox\\(CustomMessage\\('Uninstall${name}'\\)`));
  }
  const cleanup = rust.match(/impl Cleanup \{([\s\S]*?)\n    pub fn line\b/)?.[1];
  assert.ok(cleanup, 'the actual Cleanup exit-code implementation is present');
  const tuples = new Map([...cleanup.matchAll(/\((true|false),\s*(true|false)\)\s*=>\s*(-?\d+)/g)]
    .map(([, driver, hub, value]) => [`${driver},${hub}`, Number(value)]));
  const cleanupCodes = ['false,false', 'true,false', 'false,true', 'true,true'].map(tuple => tuples.get(tuple));
  assert.deepEqual(cleanupCodes, [0, 20, 21, 22]);
  const condition = uninstall.match(/if Launched and ([\s\S]*?) then/)?.[1];
  assert.ok(condition, 'the launched-application continuation guard is present');
  const allowed = [...condition.matchAll(/CleanupResult <> (-?\d+)/g)]
    .map(([, value]) => Number(value));
  assert.deepEqual(allowed, cleanupCodes);
  assert.ok(!allowed.includes(checks.Unknown), 'Rust unknown exits must stop uninstall');
});

test('installation remains per-user and never closes applications automatically', () => {
  for (const [key, value] of Object.entries({
    PrivilegesRequired: 'lowest', DefaultDirName: '{autopf}\\OpenUT',
    DisableDirPage: 'yes', CloseApplications: 'no', SetupArchitecture: 'x64', SetupMutex: 'OpenUTSetup',
  })) assert.equal(setup[key], value, key);
  assert.equal(setup.PrivilegesRequiredOverridesAllowed, undefined);
  assert.doesNotMatch(script, /AppUserModelToastActivatorCLSID\s*:/i);
});

test('the new helper is extracted first and private payload can replace newer files', () => {
  const files = lines('Files').map(fields);
  assert.equal(files[0].Source, '{#SourceDir}\\OpenUT.exe');
  assert.equal(files[0].DestName, 'openut-setup-check.exe');
  assert.equal(files[0].Flags, 'dontcopy');
  for (const entry of files.slice(1)) assert.ok(entry.Flags.split(' ').includes('ignoreversion'));
  assert.deepEqual(lines('UninstallDelete').map(fields), [
    { Type: 'filesandordirs', Name: '{localappdata}\\OpenUT\\updates' },
    { Type: 'filesandordirs', Name: '{localappdata}\\OpenUT\\dongle\\sessions' },
    { Type: 'filesandordirs', Name: '{localappdata}\\OpenUT\\motion' },
  ], 'only updates, automatic dongle sessions and motion records are deleted; other data stay');
});

test('failed launches are distinguished from every actual application exit code', () => {
  const execute = code('ExecuteHidden');
  assert.match(execute, /Result := -1;/);
  assert.match(execute, /var Launched: Boolean\): Integer;/);
  assert.match(execute, /Launched := False;\s+try/);
  assert.match(execute, /Launched := Exec\([\s\S]*?ewWaitUntilTerminated, ExitCode\);\s+if Launched then\s+Result := ExitCode;/);
  const prepare = code('PrepareToInstall');
  assert.match(prepare, /except\s+Result := '';/);
  assert.doesNotMatch(prepare, /\bAbort\s*;/);
  const assignments = [...prepare.matchAll(/(\d+): Result := CustomMessage\(/g)]
    .map(([, value]) => Number(value));
  assert.deepEqual(assignments, [10, 11], 'prepare code 12 and unexpected values continue');
});

test('launched unknown uninstall codes always abort outside exception and silent-message handling', () => {
  const uninstall = code('CurUninstallStepChanged');
  assert.match(uninstall, /CleanupResult := ExecuteHidden\([\s\S]*?Launched\);/);
  assert.match(uninstall, /CleanupResult = 10[\s\S]*?SuppressibleMsgBox[\s\S]*?Abort;/);
  assert.match(uninstall, /CleanupResult = 11[\s\S]*?SuppressibleMsgBox[\s\S]*?Abort;/);
  const unknown = uninstall.match(/if Launched and ([\s\S]*?) then\s+begin\s+SuppressibleMsgBox\(CustomMessage\('UninstallUnknown'\)([\s\S]*?)\n    end;/);
  assert.ok(unknown, 'only an actual application exit reaches the unknown-code blocker');
  const allowed = [...unknown[1].matchAll(/CleanupResult <> (-?\d+)/g)]
    .map(([, value]) => Number(value));
  assert.deepEqual(allowed, [0, 20, 21, 22]);
  for (const value of [12, -1, 1, 99, -1073741819]) {
    assert.ok(!allowed.includes(value), `application exit ${value} blocks removal`);
  }
  assert.match(unknown[2], /docs\/guide\/update-and-uninstall\.md'[\s\S]*?mbError, MB_OK, IDOK\);\s+Abort;/);
  assert.doesNotMatch(uninstall, /\b(?:WizardSilent|UninstallSilent)\b/);
  assert.doesNotMatch(uninstall, /\b(?:try|except)\b/);
  assert.match(uninstall, /usPostUninstall[\s\S]*?CleanupWarning/);
});

test('interactive and update launches are exclusive and ordinary silent installs do not launch', () => {
  const entries = lines('Run').map(fields);
  assert.equal(entries.length, 2);
  assert.equal(entries[0].Description, '{cm:LaunchOpenUt}');
  assert.equal(entries[0].Check, 'IsInteractiveLaunch');
  assert.equal(entries[0].Parameters, undefined);
  assert.equal(entries[0].Flags, 'postinstall nowait skipifsilent');
  assert.equal(entries[1].Check, 'HasUpdateMarker');
  assert.equal(entries[1].Parameters, '{code:UpdatedArguments}');
  assert.equal(entries[1].Flags, 'nowait');
  assert.match(code('IsInteractiveLaunch'), /Result := not HasUpdateMarker;/);
  assert.match(code('HasUpdateMarker'), /ReadOption\('OPENUTUPDATE', Value\)/);
});
