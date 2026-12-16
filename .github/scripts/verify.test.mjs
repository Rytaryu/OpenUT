import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('./verify.sh', import.meta.url));
const requiredCargo = [
  ['cargo', 'fmt', '--all', '--check'],
  ['cargo', 'clippy', '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings'],
  ['cargo', 'test', '--workspace', '--all-features', '--locked'],
];
const windowsChecks = [
  ['cargo', 'check', '--release', '--locked', '--target', 'x86_64-pc-windows-msvc', '--workspace', '--bins'],
];

function run({ os = 'Windows_NT', fail = '', skipScripts = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'openut-verify-'));
  try {
    const scripts = join(root, '.github', 'scripts');
    const bin = join(root, 'bin');
    const log = join(root, 'calls');
    mkdirSync(scripts, { recursive: true });
    mkdirSync(bin);
    copyFileSync(script, join(scripts, 'verify.sh'));
    writeFileSync(log, '');
    for (const name of ['cargo', 'node', 'powershell.exe']) {
      const path = join(bin, name);
      writeFileSync(path, `#!/usr/bin/env bash
printf '%s\\0' '${name}' "$@" >> "$VERIFY_TEST_LOG"
printf '\\n' >> "$VERIFY_TEST_LOG"
stage="$1"
if [[ "$stage" == check ]]; then
  stage=default
fi
if [[ "$stage" == "$VERIFY_TEST_FAIL_STAGE" ]]; then exit 42; fi
`);
      chmodSync(path, 0o755);
    }
    const result = spawnSync('bash', [join(scripts, 'verify.sh')], {
      cwd: root,
      encoding: 'utf8',
      env: {
        ...process.env,
        PATH: `${bin}${delimiter}${process.env.PATH}`,
        OS: os,
        OPENUT_SKIP_SCRIPT_TESTS: skipScripts ? '1' : '',
        VERIFY_TEST_LOG: log,
        VERIFY_TEST_FAIL_STAGE: fail,
      },
    });
    const calls = readFileSync(log, 'utf8').split('\n').filter(Boolean)
      .map((line) => line.split('\0').slice(0, -1));
    return { ...result, calls };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('Windows checks the single packaged executable set before reporting success', () => {
  // ci.yml runs the Node tests in a separate job; native checks must still run.
  const result = run({ skipScripts: true });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(result.calls, [...requiredCargo, ...windowsChecks]);
  assert.match(result.stdout, /##verify-ok/);
});

test('non-Windows verification retains required checks without Windows commands', () => {
  const result = run({ os: 'Linux' });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(result.calls.slice(0, 3), requiredCargo);
  assert.deepEqual(result.calls.slice(3), [
    ['node', '.github/scripts/check-script-tests.mjs'],
  ]);
  assert.match(result.stdout, /##verify-ok/);
});

test('a failed required script test command stops verification with its exit status', () => {
  const result = run({ os: 'Linux', fail: '.github/scripts/check-script-tests.mjs' });
  assert.equal(result.status, 42, result.stdout + result.stderr);
  assert.deepEqual(result.calls, [...requiredCargo, ['node', '.github/scripts/check-script-tests.mjs']]);
  assert.doesNotMatch(result.stdout, /##verify-ok/);
});

for (const [index, fail] of ['default'].entries()) {
  test(`a failed Windows ${fail} check stops verification with its exit status`, () => {
    const result = run({ fail, skipScripts: true });
    assert.equal(result.status, 42, result.stdout + result.stderr);
    assert.deepEqual(result.calls, [...requiredCargo, ...windowsChecks.slice(0, index + 1)]);
    assert.doesNotMatch(result.stdout, /##verify-ok/);
  });
}

test('only the production docs workflow reads the Gemini key', () => {
  const workflows = new URL('../workflows/', import.meta.url);
  const readers = readdirSync(workflows)
    .filter((name) => /\.ya?ml$/.test(name))
    .filter((name) => readFileSync(new URL(name, workflows), 'utf8').includes('GEMINI_API_KEY'));
  assert.deepEqual(readers, ['docs-agent.yml']);
});


test('the development build uploads one package without trial artifacts or a feature switch', () => {
  const workflow = readFileSync(new URL('../workflows/build.yml', import.meta.url), 'utf8');
  assert.equal((workflow.match(/uses: actions\/upload-artifact@/g) ?? []).length, 1);
  assert.match(workflow, /name: openut-windows-x64\s/);
  assert.doesNotMatch(workflow, /dist-trial|openut-windows-x64-trial|unverified-commands|--try/);
});
