import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { selectScriptTests } from './check-script-tests.mjs';

function fixture(t, files) {
  const root = mkdtempSync(join(tmpdir(), 'openut-script-tests-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, '.github/scripts'), { recursive: true });
  mkdirSync(join(root, 'tools/handoff-events'), { recursive: true });
  copyFileSync(new URL('./check-script-tests.mjs', import.meta.url), join(root, '.github/scripts/check-script-tests.mjs'));
  for (const [file, passes] of Object.entries(files)) {
    writeFileSync(join(root, file), `import test from 'node:test';\ntest(${JSON.stringify(file)}, () => { ${passes ? '' : "throw new Error('fixture failure');"} });\n`);
  }
  return root;
}

function run(root, args = []) {
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  return spawnSync(process.execPath, ['.github/scripts/check-script-tests.mjs', ...args], {
    cwd: root, encoding: 'utf8', env,
  });
}

test('future scripts and handoff event tests are included by default in both profiles', (t) => {
  const root = fixture(t, {
    '.github/scripts/z-future.test.mjs': true,
    'tools/handoff-events/new-event.test.mjs': true,
    '.github/scripts/a-required.test.mjs': true,
    '.github/scripts/package-ui-probe-licenses.test.mjs': true,
    '.github/scripts/capture-egui.test.mjs': false,
    '.github/scripts/release-checksum.test.mjs': true,
  });
  const required = [
    '.github/scripts/a-required.test.mjs',
    '.github/scripts/package-ui-probe-licenses.test.mjs',
    '.github/scripts/z-future.test.mjs',
    'tools/handoff-events/new-event.test.mjs',
  ];
  assert.deepEqual(selectScriptTests(root), [...required, '.github/scripts/release-checksum.test.mjs'].sort());
  assert.deepEqual(selectScriptTests(root, 'ci'), required);
});

test('a failed optional rasterizer test cannot fail either required profile', (t) => {
  const root = fixture(t, {
    '.github/scripts/future-required.test.mjs': true,
    'tools/handoff-events/required.test.mjs': true,
    '.github/scripts/capture-egui.test.mjs': false,
  });
  for (const args of [[], ['--profile', 'ci']]) {
    const result = run(root, args);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.doesNotMatch(result.stdout, /fixture failure/);
  }
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  const optional = spawnSync(process.execPath, ['--test', '.github/scripts/capture-egui.test.mjs'], {
    cwd: root, encoding: 'utf8', env,
  });
  assert.notEqual(optional.status, 0);
  assert.match(optional.stdout, /fixture failure/);
});

for (const file of ['.github/scripts/future-required.test.mjs', 'tools/handoff-events/future-required.test.mjs']) {
  test(`a failure in ${file} still fails both required profiles`, (t) => {
    const root = fixture(t, { [file]: false });
    for (const args of [[], ['--profile', 'ci']]) {
      const result = run(root, args);
      assert.equal(result.status, 1, result.stdout + result.stderr);
      assert.match(result.stdout, /fixture failure/);
    }
  });
}

test('local verification runs checksums once while CI leaves them to its dedicated jobs', (t) => {
  const root = fixture(t, {
    '.github/scripts/required.test.mjs': true,
    '.github/scripts/release-checksum.test.mjs': false,
  });
  assert.equal(selectScriptTests(root).filter((file) => file.endsWith('release-checksum.test.mjs')).length, 1);
  const local = run(root);
  assert.equal(local.status, 1, local.stdout + local.stderr);
  assert.match(local.stdout, /fixture failure/);
  const ci = run(root, ['--profile', 'ci']);
  assert.equal(ci.status, 0, ci.stdout + ci.stderr);
});

test('an invalid profile, missing directory or empty suite fails instead of reporting success', (t) => {
  const root = fixture(t, { '.github/scripts/capture-egui.test.mjs': true });
  for (const args of [[], ['--profile', 'unknown'], ['--ci']]) {
    const result = run(root, args);
    assert.equal(result.status, 1, result.stdout + result.stderr);
  }
  rmSync(join(root, 'tools/handoff-events'), { recursive: true });
  assert.throws(() => selectScriptTests(root), /ENOENT/);
});
