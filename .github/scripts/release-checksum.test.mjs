import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { prepareRelease, validateChecksum } from './release-check.mjs';

const version = '0.1.0';
const installer = `OpenUT-${version}-windows-x64-setup.exe`;
const script = fileURLToPath(new URL('./release-check.mjs', import.meta.url));
const generator = fileURLToPath(new URL('./release-checksum.sh', import.meta.url));
// NUL, CRLF, Ctrl-Z and non-ASCII bytes distinguish raw binary hashing from
// Windows text input. The fixture is synthetic and is never executed.
const binary = Buffer.concat([
  Buffer.from([0x4d, 0x5a, 0x00, 0x0d, 0x0a, 0x1a, 0xff]),
  Buffer.from(Array.from({ length: 256 }, (_, index) => index)),
]);
const digest = createHash('sha256').update(binary).digest('hex');
const checksum = `${digest} *${installer}\n`;
const textChecksum = `${digest}  ${installer}\n`;
const versionOutput = `OpenUT ${version}\nコミット abc1234\n種類 リリース\n使える機能 なし（読むだけ）\n`;
const notesTemplate = 'OpenUT {manual_update_through}\n\nOpenUT {version}\n\n{changelog}\n\n'
  + '| Tracker Firmware | {firmware} |\n| VIVE Hub Runtime | {vive_hub} |\n'
  + '| SteamVR | {steamvr} |\n| HMD | {headset} |\n';

function fixture(run) {
  const directory = mkdtempSync(join(tmpdir(), 'openut checksum '));
  const plan = join(directory, 'release plan.json');
  const sum = join(directory, `${installer}.sha256`);
  const file = join(directory, installer);
  const data = prepareRelease({
    tag: `v${version}`, version, mainAncestor: true,
    changelog: `# Changelog\n\n## ${version}\nSynthetic checksum regression.\n`,
    verified: {
      firmware: ['synthetic-firmware'],
      tested: { vive_hub: 'synthetic-runtime', steamvr: 'synthetic-steamvr', headset: 'synthetic-headset' },
    },
  });
  // release.yml runs `earlier-releases` between the checksum and the notes.
  writeFileSync(plan, JSON.stringify({ ...data, manual_update_through: null }));
  writeFileSync(file, binary);
  const cli = (...args) => spawnSync(process.execPath, [script, ...args], {
    cwd: directory, encoding: 'utf8',
  });
  const bash = (...args) => spawnSync('bash', args, { cwd: directory, encoding: 'utf8' });
  try {
    return run({ directory, plan, sum, file, cli, bash });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function success(result) {
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr || result.stdout);
}

test('the host sha256sum default exposes the legacy Windows separator failure', t => fixture(({ bash }) => {
  const result = bash('-c', 'sha256sum -- "$1"', 'openut-checksum-test', installer);
  success(result);
  const bytes = Buffer.from(result.stdout, 'utf8');
  const expectedSeparator = process.platform === 'win32' ? ' *' : '  ';
  const legacyAccepted = /^([0-9a-fA-F]{64}) {2}([^\r\n]+)\r?\n?$/.test(result.stdout);
  t.diagnostic(JSON.stringify({
    platform: process.platform,
    default_checksum: result.stdout,
    separator_hex: bytes.subarray(64, 66).toString('hex'),
    utf8_bom: bytes.subarray(0, 3).equals(Buffer.from([0xef, 0xbb, 0xbf])),
    crlf: result.stdout.endsWith('\r\n'),
    legacy_validator_accepted: legacyAccepted,
  }));
  assert.equal(result.stdout.slice(0, 64), digest);
  assert.equal(result.stdout.slice(64, 66), expectedSeparator);
  assert.equal(result.stdout.slice(66).replace(/\r?\n$/, ''), installer);
  assert.equal(legacyAccepted, process.platform !== 'win32');
}));

test('the release helper hashes a real binary, verifies it and feeds the notes CLI without a tag', () => fixture(({
  directory, plan, sum, cli, bash,
}) => {
  success(bash(generator.replaceAll('\\', '/'), plan.replaceAll('\\', '/'), installer));
  assert.deepEqual(readFileSync(sum), Buffer.from(checksum));
  success(bash('-c', 'sha256sum --check --strict -- "$1"', 'openut-checksum-test', `${installer}.sha256`));
  success(cli('checksum', plan, sum));

  const output = join(directory, 'VERSION.txt');
  const header = join(directory, 'notes-header.md');
  const notes = join(directory, 'notes.md');
  writeFileSync(output, versionOutput);
  writeFileSync(header, notesTemplate);
  success(cli('notes', plan, output, sum, header, notes));
  const body = readFileSync(notes, 'utf8');
  assert.ok(body.startsWith(`OpenUT ${version}\n`));
  assert.ok(body.includes('Synthetic checksum regression.'));
  assert.ok(body.includes('| Tracker Firmware | synthetic-firmware |'));
  assert.doesNotMatch(body, /\{(?:version|changelog|firmware|vive_hub|steamvr|headset)\}/);
  assert.ok(!body.includes(versionOutput));
  assert.ok(!body.includes(checksum));
  assert.doesNotMatch(body, /## (?:ビルド|SHA-256)|gh attestation verify/);
  assert.deepEqual(readFileSync(sum), Buffer.from(checksum));
}));

test('notes CLI still rejects invalid version and checksum inputs before creating its output', () => fixture(({
  directory, plan, sum, cli,
}) => {
  const output = join(directory, 'VERSION.txt');
  const header = join(directory, 'notes-header.md');
  const notes = join(directory, 'notes.md');
  writeFileSync(header, notesTemplate);
  const invalid = [
    [versionOutput.replace(version, '9.9.9'), checksum, /matching version/],
    [versionOutput.replace('種類 リリース', '種類 開発版'), checksum, /release lines/],
    [versionOutput, checksum.replace(installer, 'different.exe'), /checksum must contain/],
    [versionOutput, checksum.replace(digest, digest.slice(1)), /checksum must contain/],
    [versionOutput, checksum + checksum, /checksum must contain/],
  ];
  for (const [versionText, checksumText, error] of invalid) {
    writeFileSync(output, versionText);
    writeFileSync(sum, checksumText);
    const result = cli('notes', plan, output, sum, header, notes);
    assert.ifError(result.error);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, error);
    assert.equal(existsSync(notes), false);
    assert.equal(readFileSync(output, 'utf8'), versionText);
    assert.equal(readFileSync(sum, 'utf8'), checksumText);
  }
}));

test('checksum CLI preserves both GNU mode markers and normalizes only hex case and line endings', () => fixture(({
  plan, sum, cli,
}) => {
  for (const [input, expected] of [
    [checksum, checksum],
    [textChecksum, textChecksum],
    [checksum.replace(digest, digest.toUpperCase()).replace(/\n/g, '\r\n'), checksum],
    [textChecksum.replace(digest, digest.toUpperCase()).replace(/\n/g, '\r\n'), textChecksum],
    [checksum.trimEnd(), checksum],
  ]) {
    writeFileSync(sum, input);
    success(cli('checksum', plan, sum));
    assert.deepEqual(readFileSync(sum), Buffer.from(expected));
    assert.equal(validateChecksum(input, installer), expected);
  }
}));

test('checksum CLI rejects a different digest or changed binary before rewriting the checksum', () => fixture(({
  plan, sum, file, cli,
}) => {
  const wrongDigest = `${digest[0] === '0' ? '1' : '0'}${digest.slice(1)}`;
  const wrong = checksum.replace(digest, wrongDigest).replace(/\n/g, '\r\n');
  writeFileSync(sum, wrong);
  const result = cli('checksum', plan, sum);
  assert.notEqual(result.status, 0);
  assert.deepEqual(readFileSync(sum), Buffer.from(wrong));

  writeFileSync(sum, checksum);
  writeFileSync(file, Buffer.concat([binary, Buffer.from([0])]));
  assert.notEqual(cli('checksum', plan, sum).status, 0);
  assert.deepEqual(readFileSync(sum), Buffer.from(checksum));
}));

test('checksum CLI rejects incorrect filenames and malformed records without rewriting them', () => fixture(({
  plan, sum, cli,
}) => {
  for (const invalid of [
    checksum.replace(version, '1.2.3'),
    checksum.replace(installer, `dist/${installer}`),
    checksum.replace(installer, `C:\\${installer}`),
    checksum.replace(' *', ' '),
    checksum.replace(' *', '  *'),
    checksum.replace(' *', '\t*'),
    checksum.replace(' *', ' ?'),
    checksum.replace(digest, digest.slice(1)),
    checksum.replace(digest, 'g'.repeat(64)),
    `\ufeff${checksum}`,
    `${checksum}${checksum}`,
    `${checksum}\n`,
  ]) {
    writeFileSync(sum, invalid);
    const result = cli('checksum', plan, sum);
    assert.notEqual(result.status, 0, JSON.stringify(invalid));
    assert.deepEqual(readFileSync(sum), Buffer.from(invalid));
  }
}));
