import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const workflow = name => readFileSync(new URL(`../workflows/${name}.yml`, import.meta.url), 'utf8');
const build = workflow('build');
const ci = workflow('ci');
const release = workflow('release');

// These are workflow contracts: the protected runner/publishing boundary
// cannot be exercised by running a workflow file locally.
const block = (text, header, indent) => {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex(line => line === `${' '.repeat(indent)}${header}:`);
  assert.notEqual(start, -1, header);
  const end = lines.findIndex((line, index) => index > start &&
    line.trim() !== '' && !line.trimStart().startsWith('#') &&
    line.search(/\S/) <= indent);
  return lines.slice(start + 1, end === -1 ? undefined : end).join('\n');
};

test('every new PR head runs the real Windows package workflow without a path filter', () => {
  const trigger = block(build, 'pull_request', 2);
  assert.match(trigger, /^    types: \[opened, synchronize, reopened\]$/m);
  assert.doesNotMatch(trigger, /\bpaths(?:-ignore)?:|\bbranches(?:-ignore)?:/);
  assert.match(build, /^    if: github\.event_name == 'pull_request' \|\| github\.ref == 'refs\/heads\/main' \|\| github\.event_name == 'workflow_dispatch'$/m);
  assert.doesNotMatch(build, /^  pull_request_target:/m);
  assert.match(build, /^  contents: read$/m);
  assert.doesNotMatch(build, /(?:contents|issues|pull-requests|id-token|attestations): write|secrets\./);
  assert.match(build, /uses: actions\/checkout@[^\n]+\n        with:\n          persist-credentials: false/);
});

test('PRs and main share the actual default executables, DLL, licenses and installer smoke', () => {
  assert.match(build, /cargo build --release --locked --target "\$WINDOWS_TARGET" --workspace --bins/);
  assert.match(build, /cargo build --release --locked --target "\$WINDOWS_TARGET" -p openut-driver/);
  assert.match(build, /cp "\$release_dir\/driver_openut\.dll" dist\/openut\/bin\/win64\/driver_openut\.dll/);
  assert.match(build, /node \.github\/scripts\/package-licenses\.mjs/);
  assert.match(build, /& \.github\/scripts\/build-installer\.ps1 -Version \$env:INSTALLER_VERSION/);
  assert.equal((build.match(/^      - name: Build and smoke-test the installer$/gm) ?? []).length, 1);
  const steps = block(build, 'steps', 4);
  const guards = [...steps.matchAll(/^        if: (.+)$/gm)].map(([, guard]) => guard);
  assert.deepEqual(guards, ["github.ref == 'refs/heads/main'"], 'only publishing is conditional; PRs cannot skip package validation');
  assert.doesNotMatch(build, /continue-on-error: true|download-artifact|actions\/cache/);
});

test('only main uploads a development package and releases keep fresh provenance builds', () => {
  const upload = [...build.matchAll(/- uses: actions\/upload-artifact@[^\n]+\n([\s\S]*?)(?=\n      - |$(?![\s\S]))/g)];
  assert.equal(upload.length, 1);
  assert.match(upload[0][1], /^        if: github\.ref == 'refs\/heads\/main'$/m);
  assert.match(upload[0][1], /^          name: openut-windows-x64$/m);
  assert.match(upload[0][1], /^          path: dist\/$/m);
  assert.doesNotMatch(release, /actions\/cache|download-artifact/);
  assert.match(release, /cargo build --release --locked --target "\$WINDOWS_TARGET" -p openut --bin openut/);
  assert.match(release, /cargo build --release --locked --target "\$WINDOWS_TARGET" -p openut-driver/);
  assert.match(release, /gh attestation verify "\$RELEASE_INSTALLER" --repo Rytaryu\/OpenUT/);
});

test('the native Inno probe reuses all-feature test binaries and still requires the exact test', () => {
  const probe = ci.match(/- name: Check Rust arguments in the actual Inno parser\n([\s\S]*?)(?=\n      - )/)?.[1];
  assert.ok(probe);
  assert.match(probe, /if: runner\.os == 'Windows'/);
  assert.match(probe, /\$tests = @\(cargo test --locked --all-features --lib -- --list\)/);
  assert.match(probe, /"\$test`: test" -cnotin \$tests/);
  assert.match(probe, /cargo test --locked --all-features --lib \$test -- --ignored --exact/);
  assert.match(probe, /if \(\$LASTEXITCODE -ne 0\) \{ throw 'Native Inno argument test failed\.' \}/);
  const verify = readFileSync(new URL('./verify.sh', import.meta.url), 'utf8');
  assert.match(verify, /^cargo test --workspace --all-features --locked$/m);
  assert.match(verify, /^  cargo check --release --locked --target x86_64-pc-windows-msvc --workspace --bins$/m);
});
