import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  changelogSection, draftArguments, isReleaseVersion, parseVerifiedFile,
  prepareRelease, releaseNotes, renderReadme, validateChecksum, validateVersionOutput,
} from './release-check.mjs';

const version = '0.1.0-beta.1';
const checked = {
  firmware: ['synthetic-firmware'],
  tested: { vive_hub: 'synthetic-runtime', steamvr: 'synthetic-steamvr', headset: 'example headset' },
};
const changelog = '# Changelog\n\n## 0.1.0-beta.2\nNext.\n\n## 0.1.0-beta.1\nCurrent.\n\n## 0.0.0\nOld.\n';
const inputs = () => ({ tag: `v${version}`, version, mainAncestor: true, changelog, verified: checked });
const plan = () => prepareRelease(inputs());
const output = `OpenUT ${version}\nコミット abc1234\n種類 リリース\n使える機能 なし（読むだけ）\n`;
const digest = 'a'.repeat(64);
const checksum = `${digest}  OpenUT-${version}-windows-x64.zip\n`;

test('release version syntax accepts SemVer prereleases without build metadata', () => {
  for (const good of ['0.0.0', version, '1.2.3-beta.10', '2.0.0-rc.0', '1.0.0-a-1']) {
    assert.equal(isReleaseVersion(good), true, good);
  }
  for (const bad of ['v0.1.0', '1.2', '01.2.3', '1.02.3', '1.2.03', '1.2.3-01',
    '1.2.3-beta..1', '1.2.3-', '1.2.3+metadata', '1.2.3-beta.1+dev', '1.2.3\n', null]) {
    assert.equal(isReleaseVersion(bad), false, String(bad));
  }
});

test('all five pre-build requirements independently stop a candidate', () => {
  const invalid = [
    { tag: 'v0.1.0-beta.2' },
    { version: '0.1.0+build', tag: 'v0.1.0+build' },
    { mainAncestor: false },
    { changelog: '# Changelog\n\n## 0.0.0\nOld only.\n' },
    { verified: { firmware: [], tested: {} } },
  ];
  for (const changes of invalid) {
    assert.throws(() => prepareRelease({ ...inputs(), ...changes }), undefined, JSON.stringify(changes));
  }
  assert.deepEqual(plan(), {
    tag: `v${version}`, version, prerelease: true,
    folder: `OpenUT-${version}`, zip: `OpenUT-${version}-windows-x64.zip`,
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

test('checksums contain the zip basename and exactly two spaces', () => {
  assert.equal(validateChecksum(checksum, plan().zip), checksum);
  for (const invalid of [checksum.replace(digest, 'b'.repeat(63)), checksum.replace('  ', ' '),
    checksum.replace('  ', '   '), checksum.replace('OpenUT-', 'dist/OpenUT-'),
    checksum.replace('OpenUT-', 'C:\\OpenUT-'), checksum + 'extra\n', checksum.replace('.zip', '.exe')]) {
    assert.throws(() => validateChecksum(invalid, plan().zip));
  }
  assert.throws(() => validateChecksum(checksum, `dist/${plan().zip}`));
});

test('notes preserve the beta notice, this release, checked combinations and verification command', () => {
  const notes = releaseNotes(plan(), 'Invited testers only.\n', output, checksum);
  assert.ok(notes.startsWith('Invited testers only.\n'));
  assert.ok(notes.includes(`## ${version}\nCurrent.`));
  assert.ok(!notes.includes('Next.'));
  assert.ok(!notes.includes('Old.'));
  for (const value of [...checked.firmware, ...Object.values(checked.tested), output, checksum,
    `gh attestation verify ${plan().zip} --repo Rytaryu/OpenUT --signer-workflow Rytaryu/OpenUT/.github/workflows/release.yml`]) {
    assert.ok(notes.includes(value), value);
  }
  assert.equal(renderReadme('OpenUT {version}\n/v{version}/docs/guide/\n', version),
    `OpenUT ${version}\n/v${version}/docs/guide/\n`);
  assert.throws(() => releaseNotes(plan(), ' ', output, checksum));
});

test('draft creation never creates a tag or publishes and prerelease follows the version', () => {
  const beta = draftArguments({ ...plan(), prerelease: false }, 'notes.md');
  assert.deepEqual(beta, ['release', 'create', `v${version}`, '--draft', '--verify-tag',
    '--title', `OpenUT ${version}`, '--notes-file', 'notes.md', plan().zip, `${plan().zip}.sha256`, '--prerelease']);
  const stable = prepareRelease({ ...inputs(), tag: 'v1.0.0', version: '1.0.0', changelog: '## 1.0.0\nStable.' });
  assert.ok(!draftArguments(stable, 'notes.md').includes('--prerelease'));
  assert.throws(() => draftArguments({ ...plan(), zip: '../unexpected.zip' }, 'notes.md'));
});

test('the workflow checks before building and verifies the attestation before creating a draft', () => {
  const workflow = readFileSync(new URL('../workflows/release.yml', import.meta.url), 'utf8');
  const ordered = ['release-check.mjs preflight', 'cargo build --release', 'release-check.mjs version',
    'Compress-Archive', 'sha256sum', 'actions/attest@v4', 'gh attestation verify', 'release-check.mjs draft'];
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
  assert.match(workflow, /--signer-workflow Rytaryu\/OpenUT\/\.github\/workflows\/release\.yml/);
  assert.match(workflow, /cancel-in-progress: false/);
  assert.match(workflow, /-p openut --bin openut/);
  assert.doesNotMatch(workflow, /--workspace --bins/);
});
