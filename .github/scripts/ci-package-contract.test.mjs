import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const workflow = name => readFileSync(new URL(`../workflows/${name}.yml`, import.meta.url), 'utf8');
const build = workflow('build');
const ci = workflow('ci');
const release = workflow('release');
const handoff = workflow('handoff');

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
  const windows = block(build, 'windows', 2);
  assert.match(build, /cargo build --release --locked --target "\$WINDOWS_TARGET" --workspace --bins/);
  assert.match(build, /cargo build --release --locked --target "\$WINDOWS_TARGET" -p openut-driver/);
  assert.match(build, /cp "\$release_dir\/driver_openut\.dll" dist\/openut\/bin\/win64\/driver_openut\.dll/);
  assert.match(build, /node \.github\/scripts\/package-licenses\.mjs/);
  assert.match(build, /& \.github\/scripts\/build-installer\.ps1 -Version \$env:INSTALLER_VERSION/);
  assert.equal((build.match(/^      - name: Build and smoke-test the installer$/gm) ?? []).length, 1);
  const steps = block(windows, 'steps', 4);
  const guards = [...steps.matchAll(/^        if: (.+)$/gm)].map(([, guard]) => guard);
  assert.deepEqual(guards, ["github.ref == 'refs/heads/main'"], 'only publishing is conditional; PRs cannot skip package validation');
  assert.doesNotMatch(windows, /continue-on-error: true|download-artifact|actions\/cache/);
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

test('every PR runs the packaged provenance verifier that a release depends on', () => {
  const steps = block(block(build, 'windows', 2), 'steps', 4);
  const [, step] = steps.match(/      - name: Check the provenance verification of the built application\n([\s\S]*?)(?=\n      - )/) ?? [];
  assert.ok(step);
  assert.match(step, /dist\/openut\.exe installer verify "\$RUNNER_TEMP\/openut-development-installer\/\$INSTALLER" \\\n\s+src\/update\/provenance\/testdata\/v0\.1\.6\.sigstore\.json 0\.1\.6/);
  // Exit code 30 alone would also accept a verifier that cannot check anything.
  assert.match(step, /\[\[ "\$code" == 30 && "\$output" == '来歴の証明を確認できませんでした　ファイルが違う' \]\]$/);
  for (const option of ['--bundle', '--custom-trusted-root', '--signer-workflow', '--source-ref']) {
    assert.ok(steps.match(/for option in ([^;]+);/)?.[1].split(' ').includes(option), option);
  }
});

test('main completion notifications wait for all checks without granting PR jobs write access', () => {
  for (const [name, text, dependencies] of [
    ['CI', ci, ['verify', 'scripts', 'release-checksum']],
    ['Windows build', build, ['windows']],
  ]) {
    const followup = block(text, 'main-check-followup', 2);
    const jobs = [...block(text, 'jobs', 0).matchAll(/^  ([\w-]+):$/gm)].map(([, id]) => id);
    const needs = followup.match(/^    needs: \[([^\]]+)\]$/m)?.[1]
      .split(',').map(value => value.trim());
    assert.deepEqual(needs, dependencies, `${name}: completion must cover every product job`);
    assert.deepEqual(needs, jobs.filter(id => id !== 'main-check-followup'),
      `${name}: a new product job must also delay the completion notification`);
    const guard = followup.match(/^    if: (?:>-\n)?([\s\S]*?)(?=\n    [\w-]+:)/m)?.[1]
      .split('\n').filter(line => !line.trimStart().startsWith('#')).join(' ')
      .replace(/\s+/g, ' ').trim();
    assert.match(guard ?? '', /^always\(\) && github\.ref == 'refs\/heads\/main' && (?:\(github\.event_name == 'push' \|\| github\.event_name == 'schedule' \|\| github\.event_name == 'workflow_dispatch'\)|contains\(fromJSON\('\["push","schedule","workflow_dispatch"\]'\), github\.event_name\))$/,
      `${name}: only trusted main runs may notify, including failed or cancelled dependencies`);
    assert.match(followup, /^    runs-on: ubuntu-latest$/m);
    assert.match(followup, /^    timeout-minutes: 3$/m);
    assert.match(followup, /^    continue-on-error: true$/m,
      'notification transport cannot turn passing product checks into a main outage');
    assert.equal(block(text, 'permissions', 0).trim(), 'contents: read');
    assert.deepEqual(block(followup, 'permissions', 4).split('\n').map(line => line.trim()).filter(Boolean),
      ['contents: read', 'actions: write']);
    for (const id of jobs.filter(id => id !== 'main-check-followup')) {
      assert.doesNotMatch(block(text, id, 2), /^\s+(?:actions|contents|issues|pull-requests|id-token|attestations): write$/m,
        `${name}/${id}: PR code must remain read-only`);
    }
    assert.equal((followup.match(/uses: actions\/checkout@/g) ?? []).length, 1);
    assert.match(followup, /^          ref: \$\{\{ github\.event\.repository\.default_branch \}\}$/m);
    assert.match(followup, /^          persist-credentials: false$/m);
    assert.match(followup, /^          sparse-checkout: \.github\/scripts$/m);
    assert.match(followup, /^          node-version: '22'$/m);
    assert.match(followup, /^          GITHUB_TOKEN: \$\{\{ github\.token \}\}$/m);
    assert.match(followup, /^        run: node \.github\/scripts\/notify-main-check\.mjs$/m);
    assert.doesNotMatch(followup, /download-artifact|actions\/cache|secrets\.|github\.event\.pull_request/);
  }
});

test('explicit main completion dispatches preserve events and one running plus the latest pending sweep', () => {
  assert.match(block(handoff, 'workflow_run', 2), /^    workflows: \[CI, Windows build\]$/m);
  assert.match(block(handoff, 'workflow_run', 2), /^    types: \[completed\]$/m);
  assert.match(block(handoff, 'check_run', 2), /^    types: \[completed\]$/m);
  assert.match(block(handoff, 'schedule', 2), /^    - cron: '47 \* \* \* \*'$/m);
  const concurrency = block(block(handoff, 'sweep', 2), 'concurrency', 4);
  assert.match(concurrency, /^      group: handoff$/m);
  assert.doesNotMatch(concurrency, /^\s+queue:/m,
    'default single-pending replaces obsolete waiting sweeps without canceling the active job');
  assert.match(concurrency, /^      cancel-in-progress: false$/m);
  assert.doesNotMatch(handoff.split(/^jobs:/m)[0], /^concurrency:/m,
    'the concurrency group stays on the filtered job, not on unrelated events');
  const sweep = block(handoff, 'sweep', 2);
  const guard = sweep.match(/^    if: >-\n([\s\S]*?)(?=\n    runs-on:)/m)?.[1]
    .trim().replace(/\s+/g, ' ');
  assert.equal(guard,
    "(github.event_name != 'check_run' || (github.event.check_run.name == 'CodeQL' && github.event.check_run.app.slug == 'github-advanced-security')) && "
    + "(github.event_name != 'pull_request_target' || github.event.action != 'labeled' || github.event.label.name == 'role:review') && "
    + "(github.event_name != 'issue_comment' || (github.event.issue.pull_request && (startsWith(github.event.comment.body, 'REVIEW: APPROVE') || "
    + "startsWith(github.event.comment.body, '再開依頼:') || contains(github.event.comment.body, 'マージの条件を確認'))))",
    'unrelated skipped events must not replace a valid waiting sweep');
  assert.match(block(handoff, 'pull_request_target', 2),
    /^    types: \[opened, synchronize, reopened, ready_for_review, labeled, closed\]$/m);
  assert.match(block(handoff, 'issues', 2), /^    types: \[closed\]$/m);
  assert.match(block(handoff, 'issue_comment', 2), /^    types: \[created\]$/m);
  const inputs = block(block(handoff, 'workflow_dispatch', 2), 'inputs', 4);
  for (const name of ['source_run_id', 'source_run_attempt', 'source_sha']) {
    assert.match(block(inputs, name, 6), /^        type: string$/m, `${name} must remain a string`);
    assert.match(block(inputs, name, 6), /^        default: ''$/m,
      `${name} must remain optional for normal event and manual sweeps`);
  }
  assert.match(handoff, /^          SOURCE_RUN_ID: \$\{\{ inputs\.source_run_id \}\}$/m);
  assert.match(handoff, /^          SOURCE_RUN_ATTEMPT: \$\{\{ inputs\.source_run_attempt \}\}$/m);
  assert.match(handoff, /^          SOURCE_SHA: \$\{\{ inputs\.source_sha \}\}$/m);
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
