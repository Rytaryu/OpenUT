import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  changelogSection, draftArguments, installerMetadata, isPrerelease, isReleaseVersion, main, parseVerifiedFile,
  prepareRelease, releaseNotes, validateChecksum, validateVersionOutput,
} from './release-check.mjs';

const version = '0.1.0';
const checked = {
  firmware: ['synthetic-firmware'],
  tested: { vive_hub: 'synthetic-runtime', steamvr: 'synthetic-steamvr', headset: 'example headset' },
};
const changelog = '# Changelog\n\n## 0.1.1\nNext.\n\n## 0.1.0\nCurrent.\n\n## 0.0.0\nOld.\n';
const inputs = () => ({ tag: `v${version}`, version, mainAncestor: true, changelog, verified: checked });
const plan = () => prepareRelease(inputs());
const output = `OpenUT ${version}\nコミット abc1234\n種類 リリース\n使える機能 なし（読むだけ）\n`;
const digest = 'a'.repeat(64);
const checksum = `${digest}  OpenUT-${version}-windows-x64-setup.exe\n`;

test('release version syntax accepts SemVer prereleases without build metadata', () => {
  for (const good of ['0.0.0', version, '0.1.0-beta.1', '1.2.3-beta.10', '2.0.0-rc.0', '1.0.0-a-1']) {
    assert.equal(isReleaseVersion(good), true, good);
  }
  for (const bad of ['v0.1.0', '1.2', '01.2.3', '1.02.3', '1.2.03', '1.2.3-01',
    '1.2.3-beta..1', '1.2.3-', '1.2.3+metadata', '1.2.3-beta.1+dev', '1.2.3\n', null]) {
    assert.equal(isReleaseVersion(bad), false, String(bad));
  }
});

test('installer metadata derives one basename and four numeric version components for release and development', () => {
  for (const [value, numeric, prerelease] of [[version, '0.1.0.0', true], ['0.1.1', '0.1.1.0', true],
    ['0.2.0', '0.2.0.0', true], ['0.1.0-beta.1', '0.1.0.0', true], ['0.0.0', '0.0.0.0', true],
    ['1.0.0', '1.0.0.0', false], ['1.2.3', '1.2.3.0', false], ['10.0.0', '10.0.0.0', false],
    ['65535.65535.65535-rc.1', '65535.65535.65535.0', true]]) {
    assert.equal(isPrerelease(value), prerelease, value);
    assert.deepEqual(installerMetadata(value), {
      version: value, prerelease, folder: `OpenUT-${value}`,
      installer: `OpenUT-${value}-windows-x64-setup.exe`,
      output_base_name: `OpenUT-${value}-windows-x64-setup`, version_info_version: numeric,
    });
  }
  for (const value of ['65536.0.0', '0.65536.0', '0.0.65536-beta.1', '99999999999999999999.0.0',
    '01.2.3', '1.2.3-01', '1.2.3+build', '1.2.3/../4', '1.2.3\n', null]) {
    assert.throws(() => installerMetadata(value), undefined, String(value));
  }
});

test('untagged metadata CLI does not invoke release preflight or external tools and writes agreed outputs', () => {
  const directory = mkdtempSync(join(tmpdir(), 'openut-installer-metadata-'));
  try {
    const file = join(directory, 'stage', 'metadata.json');
    const outputs = join(directory, 'github-output');
    const script = fileURLToPath(new URL('./release-check.mjs', import.meta.url));
    const invoke = value => spawnSync(process.execPath, [script, 'metadata', value, file], {
      encoding: 'utf8', cwd: directory,
      env: { ...process.env, PATH: directory, GITHUB_OUTPUT: outputs },
    });
    const invalid = invoke('65536.0.0');
    assert.notEqual(invalid.status, 0);
    assert.equal(existsSync(file), false);
    assert.equal(existsSync(outputs), false);
    const result = invoke('0.0.0');
    assert.equal(result.status, 0, result.stderr);
    const metadata = JSON.parse(readFileSync(file, 'utf8'));
    assert.deepEqual(metadata, installerMetadata('0.0.0'));
    assert.equal(Object.hasOwn(metadata, 'tag'), false);
    assert.equal(Object.hasOwn(metadata, 'firmware'), false);
    assert.equal(readFileSync(outputs, 'utf8'), Object.entries(metadata)
      .map(([key, value]) => `${key}=${value}\n`).join(''));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('all five pre-build requirements independently stop a candidate', () => {
  const invalid = [
    { tag: 'v0.1.1' },
    { tag: 'v0.1.0-beta.1' },
    { version: '0.1.0+build', tag: 'v0.1.0+build' },
    { version: '65536.0.0', tag: 'v65536.0.0' },
    { mainAncestor: false },
    { changelog: '# Changelog\n\n## 0.0.0\nOld only.\n' },
    { verified: { firmware: [], tested: {} } },
  ];
  for (const changes of invalid) {
    assert.throws(() => prepareRelease({ ...inputs(), ...changes }), undefined, JSON.stringify(changes));
  }
  assert.deepEqual(plan(), {
    tag: `v${version}`, version, prerelease: true,
    folder: `OpenUT-${version}`, installer: `OpenUT-${version}-windows-x64-setup.exe`,
    output_base_name: `OpenUT-${version}-windows-x64-setup`, version_info_version: '0.1.0.0',
    changelog: `## ${version}\nCurrent.\n`, ...checked,
  });
});

test('release changelog sections end before the next heading and support the last section', () => {
  assert.equal(changelogSection(changelog, version), `## ${version}\nCurrent.\n`);
  assert.equal(changelogSection(changelog, '0.0.0'), '## 0.0.0\nOld.\n');
  assert.equal(changelogSection(changelog.replaceAll('\n', '\r\n'), version), `## ${version}\nCurrent.\n`);
  assert.throws(() => changelogSection(`## ${version}\nA.\n## ${version}\nB.`, version));
  assert.throws(() => changelogSection(`## ${version}0\nWrong release.`, version));
});

test('reviewed firmware data rejects wrong types and empty evidence', () => {
  for (const verified of [null, [], {}, { firmware: false }, { firmware: [1] },
    { firmware: [''] }, { firmware: ['bad\nversion'] },
    { firmware: ['checked'], tested: [] }, { firmware: ['checked'], tested: { headset: 1 } }]) {
    assert.throws(() => prepareRelease({ ...inputs(), verified }), undefined, JSON.stringify(verified));
  }
});

test('the complete verified file is parsed as TOML before release validation', () => {
  const directory = mkdtempSync(join(tmpdir(), 'openut-release-data-'));
  try {
    const file = join(directory, 'verified.toml');
    writeFileSync(file, `# Reviewed synthetic test data\nfirmware = [\n ' synthetic-firmware ', # note\n]\n[tested]\nheadset = 'example headset'\n`);
    const verified = parseVerifiedFile(file);
    assert.deepEqual(verified.firmware, [' synthetic-firmware ']);
    assert.deepEqual(prepareRelease({ ...inputs(), verified }).firmware, ['synthetic-firmware']);
    writeFileSync(file, "firmware = ['checked']\n[tested\nheadset = 'broken'\n");
    assert.throws(() => parseVerifiedFile(file), /not readable TOML/);
    writeFileSync(file, 'firmware = []\n');
    assert.throws(() => prepareRelease({ ...inputs(), verified: parseVerifiedFile(file) }), /at least one/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('only matching four-line release version output becomes VERSION.txt', () => {
  assert.equal(validateVersionOutput(output, version), output);
  assert.equal(validateVersionOutput(output.replaceAll('\n', '\r\n'), version), output);
  assert.equal(validateVersionOutput(output.trimEnd(), version), output);
  for (const invalid of [output.replace(version, '0.0.0'), output.replace('種類 リリース', '種類 開発版'),
    output + '確かめる前 トラッキング（設定で入れたときだけ）\n', output + '\n',
    output.split('\n').slice(0, 3).join('\n')]) {
    assert.throws(() => validateVersionOutput(invalid, version));
  }
});

test('checksums contain only the installer basename and a standard GNU mode marker', () => {
  assert.equal(validateChecksum(checksum, plan().installer), checksum);
  assert.equal(validateChecksum(checksum.toUpperCase().replace(plan().installer.toUpperCase(), plan().installer), plan().installer), checksum);
  assert.equal(validateChecksum(checksum.replace('\n', '\r\n'), plan().installer), checksum);
  const binary = checksum.replace('  ', ' *');
  assert.equal(validateChecksum(binary, plan().installer), binary);
  assert.equal(validateChecksum(binary.replaceAll('\n', '\r\n'), plan().installer), binary);
  for (const invalid of [checksum.replace(digest, 'b'.repeat(63)), checksum.replace('  ', ' '),
    checksum.replace('  ', '   '), checksum.replace('OpenUT-', 'dist/OpenUT-'),
    checksum.replace('OpenUT-', 'C:\\OpenUT-'), checksum + 'extra\n',
    checksum.replace('-setup.exe', '.zip'), checksum.replace('-setup.exe', '.exe'),
    checksum.replace(version, '1.2.3'), checksum + '\n', binary + '\n',
    checksum.replace('  ', ' x'), checksum.replace('  ', '\t '),
    checksum.replace(digest, 'g'.repeat(64))]) {
    assert.throws(() => validateChecksum(invalid, plan().installer));
  }
  for (const filename of [`dist/${plan().installer}`, `C:\\${plan().installer}`,
    `OpenUT-${version}-windows-x64.zip`, 'OpenUT-1..2-windows-x64-setup.exe',
    'OpenUT-65536.0.0-windows-x64-setup.exe']) {
    assert.throws(() => validateChecksum(checksum, filename));
  }
});

test('notes preserve the beta notice, this release, checked combinations and verification command', () => {
  const notes = releaseNotes(plan(), 'Invited testers only. OpenUT {version}.\n', output, checksum);
  assert.ok(notes.startsWith(`Invited testers only. OpenUT ${version}.\n`));
  assert.ok(notes.includes(`## ${version}\nCurrent.`));
  assert.ok(!notes.includes('Next.'));
  assert.ok(!notes.includes('Old.'));
  for (const value of [...checked.firmware, ...Object.values(checked.tested), output, checksum,
    `gh attestation verify ${plan().installer} --repo Rytaryu/OpenUT --signer-workflow Rytaryu/OpenUT/.github/workflows/release.yml`]) {
    assert.ok(notes.includes(value), value);
  }
  assert.ok(notes.includes('インストーラーを開く前に'));
  assert.ok(!notes.includes('.zip'));
  assert.throws(() => releaseNotes(plan(), ' ', output, checksum));
  assert.throws(() => releaseNotes({ ...plan(), installer: 'OpenUT-1.2.3-windows-x64-setup.exe' }, 'Notice', output, checksum));
});

test('draft creation never creates a tag or publishes and prerelease follows the version', () => {
  const beta = draftArguments({ ...plan(), prerelease: false }, 'notes.md');
  assert.deepEqual(beta, ['release', 'create', `v${version}`, '--draft', '--verify-tag',
    '--title', `OpenUT ${version}`, '--notes-file', 'notes.md', plan().installer, `${plan().installer}.sha256`, '--prerelease']);
  assert.deepEqual(beta.slice(beta.indexOf('--notes-file') + 2).filter(value => value !== '--prerelease'),
    [plan().installer, `${plan().installer}.sha256`]);
  const stable = prepareRelease({ ...inputs(), tag: 'v1.0.0', version: '1.0.0', changelog: '## 1.0.0\nStable.' });
  assert.equal(stable.prerelease, false);
  assert.ok(!draftArguments(stable, 'notes.md').includes('--prerelease'));
  for (const next of ['0.1.1', '0.2.0', '1.1.0-rc.1']) {
    const candidate = prepareRelease({ ...inputs(), tag: `v${next}`, version: next, changelog: `## ${next}\nNext.` });
    assert.equal(candidate.prerelease, true, next);
    assert.ok(draftArguments(candidate, 'notes.md').includes('--prerelease'), next);
  }
  assert.throws(() => isPrerelease('0.1.0+build'));
  for (const installer of ['../unexpected.exe', `OpenUT-${version}-windows-x64.zip`, 'OpenUT-1.2.3-windows-x64-setup.exe']) {
    assert.throws(() => draftArguments({ ...plan(), installer }, 'notes.md'));
  }
  assert.throws(() => draftArguments({ ...plan(), tag: 'v1.2.3' }, 'notes.md'));
});

test('the obsolete readme CLI is rejected before reading a plan or writing a file', () => {
  assert.throws(() => main(['readme', 'missing-plan.json', 'template.txt', 'output.txt']), /usage:/);
});

test('the workflow checks before building and verifies the attestation before creating a draft', () => {
  const workflow = readFileSync(new URL('../workflows/release.yml', import.meta.url), 'utf8');
  const ordered = ['release-check.mjs preflight', 'cargo build --release', 'release-check.mjs version',
    'Build and smoke-test the installer', 'Calculate the installer checksum', 'release-checksum.sh',
    'Attest the installer build provenance', 'actions/attest@v4',
    'Verify provenance before creating a draft', 'gh attestation verify', 'release-check.mjs draft'];
  let position = -1;
  for (const text of ordered) {
    const next = workflow.indexOf(text, position + 1);
    assert.ok(next > position, text);
    position = next;
  }
  assert.match(workflow, /tags: \['v\*'\]/);
  assert.doesNotMatch(workflow, /workflow_dispatch|gh release (edit|publish)|unverified-commands/);
  assert.match(workflow, /permissions: \{\}/);
  const jobPermissions = workflow.match(/    permissions:\n((?:      .+\n)+)/)?.[1];
  assert.equal(jobPermissions, '      contents: write\n      id-token: write\n      attestations: write\n');
  assert.match(workflow, /create-storage-record: false/);
  assert.match(workflow, /subject-path: dist\/\$\{\{ steps\.plan\.outputs\.installer \}\}/);
  assert.doesNotMatch(workflow, /release-check\.mjs readme|Compress-Archive|RELEASE_ZIP|plan\.outputs\.zip/);
  assert.match(workflow, /--signer-workflow Rytaryu\/OpenUT\/\.github\/workflows\/release\.yml/);
  assert.match(workflow, /cancel-in-progress: false/);
  assert.match(workflow, /bash \.\.\/\.github\/scripts\/release-checksum\.sh \.\.\/target\/release-plan\.json "\$RELEASE_INSTALLER"/);
  assert.match(workflow, /-p openut --bin openut/);
  assert.doesNotMatch(workflow, /--workspace --bins/);
});
