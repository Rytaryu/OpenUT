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
const fields = line => Object.fromEntries([...line.matchAll(/(?:^|;)\s*(\w+):\s*(?:"([^"]*)"|([^;]*))/g)]
  .map(([, name, quoted, plain]) => [name, quoted ?? plain.trim()]));
const constant = name => {
  const match = rust.match(new RegExp(`pub const ${name}: &str = (r)?"([^"\\n]*)";`));
  assert.ok(match, name);
  return match[1] ? match[2] : JSON.parse(`"${match[2]}"`);
};
const code = name => sections.get('Code').match(new RegExp(
  `^(?:function|procedure) ${name}\\b[\\s\\S]*?(?=^(?:function|procedure) |$(?![\\s\\S]))`, 'm'))?.[0];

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
});

test('installation remains per-user and never closes applications automatically', () => {
  for (const [key, value] of Object.entries({
    PrivilegesRequired: 'lowest', DefaultDirName: '{autopf}\\OpenUT',
    DisableDirPage: 'yes', CloseApplications: 'no', SetupArchitecture: 'x64', SetupMutex: 'OpenUTSetup',
  })) assert.equal(setup[key], value, key);
  assert.equal(setup.PrivilegesRequiredOverridesAllowed, undefined);
  assert.doesNotMatch(script, /AppUserModelID\s*:/i);
});

test('the new helper is extracted first and private payload can replace newer files', () => {
  const files = lines('Files').map(fields);
  assert.equal(files[0].Source, '{#SourceDir}\\OpenUT.exe');
  assert.equal(files[0].DestName, 'openut-setup-check.exe');
  assert.equal(files[0].Flags, 'dontcopy');
  for (const entry of files.slice(1)) assert.ok(entry.Flags.split(' ').includes('ignoreversion'));
  assert.deepEqual(lines('UninstallDelete').map(fields), [{
    Type: 'filesandordirs', Name: '{localappdata}\\OpenUT\\updates',
  }]);
});

test('failed launches remain unknown and blocking uninstall codes cannot be caught', () => {
  const execute = code('ExecuteHidden');
  assert.match(execute, /Result := -1;/);
  assert.match(execute, /if Exec\([\s\S]*?ewWaitUntilTerminated, ExitCode\) then\s+Result := ExitCode;/);
  const prepare = code('PrepareToInstall');
  assert.match(prepare, /except\s+Result := '';/);
  assert.doesNotMatch(prepare, /\bAbort\s*;/);
  const uninstall = code('CurUninstallStepChanged');
  assert.match(uninstall, /CleanupResult = 10[\s\S]*?SuppressibleMsgBox[\s\S]*?Abort;/);
  assert.match(uninstall, /CleanupResult = 11[\s\S]*?SuppressibleMsgBox[\s\S]*?Abort;/);
  assert.doesNotMatch(uninstall, /\b(?:try|except)\b/);
  assert.match(uninstall, /usPostUninstall[\s\S]*?CleanupWarning/);
});

test('interactive and update launches are exclusive and ordinary silent installs do not launch', () => {
  const entries = lines('Run').map(fields);
  assert.equal(entries.length, 2);
  assert.equal(entries[0].Check, 'IsInteractiveLaunch');
  assert.equal(entries[0].Parameters, undefined);
  assert.ok(entries[0].Flags.split(' ').includes('skipifsilent'));
  assert.equal(entries[1].Check, 'HasUpdateMarker');
  assert.equal(entries[1].Parameters, '{code:UpdatedArguments}');
  assert.equal(entries[1].Flags, 'nowait');
  assert.match(code('IsInteractiveLaunch'), /Result := not HasUpdateMarker;/);
  assert.match(code('HasUpdateMarker'), /ReadOption\('OPENUTUPDATE', Value\)/);
});
