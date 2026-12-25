import assert from 'node:assert/strict';
import test from 'node:test';
import { closingIssues, closingIssuesIncludingCode } from './handoff.mjs';
import { isMainIncident, isMainRepair, mainCheckState, mainIncidentRecovered, readMainHealth, syncMainIncidents } from './main-health.mjs';

const repo = 'owner/example';
const TIP = 'a'.repeat(40);
const bot = { login: 'github-actions[bot]' };
const run = (id, conclusion = 'success', extra = {}) => ({ id, run_attempt: 1,
  head_branch: 'main', head_sha: TIP, event: 'push', status: 'completed', conclusion,
  created_at: new Date(id * 1000).toISOString(), ...extra });
const check = (workflow, id, conclusion = 'success', extra = {}) => ({ workflow,
  name: workflow === 'ci.yml' ? 'CI' : 'Windows build', ...mainCheckState([run(id, conclusion, extra)], 'main') });
const health = (...checks) => ({ checks, failures: checks.filter((item) => item.state === 'failure'),
  state: checks.some((item) => item.state === 'failure') ? 'failure' : checks.every((item) => item.state === 'success') ? 'success' : 'pending' });
const incident = (extra = {}) => ({ number: 5, body: '<!-- handoff:red-main 10 -->', state: 'open',
  user: bot, labels: [{ name: 'role:impl' }], ...extra });

test('main checks use branch and trigger identity, with ancestor success allowed', () => {
  assert.equal(mainCheckState([run(1), run(2, 'failure', { event: 'pull_request' }),
    run(3, 'failure', { head_branch: 'feature' })], 'main').state, 'success');
  assert.equal(mainCheckState([run(1, 'success', { head_sha: 'b'.repeat(40) })], 'main').state, 'success');
  assert.equal(mainCheckState([run(2, 'success', { head_branch: 'feature' })], 'main').state, 'pending');
  assert.equal(mainCheckState([], 'main').state, 'pending');
});

test('pending, cancellation and skips cannot turn an older failure green', () => {
  for (const extra of [{ status: 'in_progress', conclusion: null }, { conclusion: 'cancelled' }, { conclusion: 'skipped' }]) {
    const state = mainCheckState([run(1, 'failure'), run(2, 'success', extra)], 'main');
    assert.equal(state.state, 'failure');
    assert.equal(state.run.id, 1);
    assert.equal(mainCheckState([run(1), run(2, 'success', extra)], 'main').state, 'pending');
  }
  assert.equal(mainCheckState([run(1, 'failure'), run(2)], 'main').state, 'success');
});

test('an older main retry cannot override a newer-created branch run', () => {
  const rerun = run(10, null, { status: 'in_progress', run_attempt: 2,
    run_started_at: new Date(30_000).toISOString() });
  const newer = run(20, 'success', { run_started_at: new Date(20_000).toISOString() });
  assert.equal(mainCheckState([rerun, newer], 'main').state, 'success');
  assert.equal(mainCheckState([newer, rerun], 'main').run.id, 20);
  assert.equal(mainCheckState([{ ...rerun, status: 'completed', conclusion: 'failure' }, newer], 'main').state, 'success');
  assert.equal(mainCheckState([{ ...rerun, status: 'completed', conclusion: 'success' },
    { ...newer, conclusion: 'failure' }], 'main').state, 'failure');
  assert.equal(mainCheckState([run(20, 'failure'), run(20, 'success', { run_attempt: 2 })], 'main').state, 'success');
});

test('CI and build are independent; an unreadable check cannot confirm recovery', async () => {
  const gh = { must: async () => ({ sha: TIP }),
    list: async (path) => path.includes('ci.yml') ? [run(20)] : [run(19, 'failure')] };
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'failure');
  gh.list = async (path) => { if (path.includes('build.yml')) throw new Error('unavailable'); return [run(20)]; };
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'pending');
  assert.equal((await readMainHealth(gh, { main: 'main', buildWorkflow: '' })).state, 'success');
  gh.list = async () => ({ workflow_runs: [] });
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'pending');
});

test('main requires exact tip CI while an ancestor Windows package can remain valid after docs changes', async () => {
  const old = run(22, 'success', { head_sha: 'b'.repeat(40), run_attempt: 2 });
  let ci = [old];
  const gh = {
    must: async (_method, path) => path === '/commits/main' ? { sha: TIP } : {
      status: 'ahead', merge_base_commit: { sha: old.head_sha },
      files: [{ filename: 'docs/guide/install.md', status: 'modified' }],
    },
    list: async (path) => {
      if (path.includes('ci.yml')) {
        assert.ok(path.includes(`head_sha=${TIP}`));
        return ci;
      }
      return [old];
    },
  };
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'pending');
  ci = [];
  assert.equal((await readMainHealth(gh, { main: 'main' })).needsCiRun, true);
  ci = [old, run(23, 'failure')];
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'failure');
  ci = [old, run(24)];
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'success');
  gh.must = async () => { throw new Error('unavailable'); };
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'pending');
});

test('main Windows build reuse requires a complete docs-only ancestry comparison', async () => {
  const old = run(22, 'success', { head_sha: 'b'.repeat(40) });
  const valid = { status: 'ahead', merge_base_commit: { sha: old.head_sha }, files: [
    { filename: 'README.md', status: 'modified' },
    { filename: 'docs/guide/install.md', status: 'renamed', previous_filename: 'docs/guide/setup.md' },
  ] };
  let comparison = valid;
  let windows = [old];
  const gh = {
    must: async (_method, path) => {
      if (path === '/commits/main') return { sha: TIP };
      assert.equal(path, `/compare/${old.head_sha}...${TIP}`);
      if (!comparison) throw new Error('unavailable');
      return comparison;
    },
    list: async (path) => path.includes('build.yml') ? windows : [run(23)],
  };
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'success');
  for (comparison of [
    { ...valid, status: 'diverged' },
    { ...valid, merge_base_commit: { sha: 'c'.repeat(40) } },
    { ...valid, files: undefined },
    { ...valid, files: Array.from({ length: 300 }, (_, i) => ({ filename: `docs/${i}.md` })) },
    { ...valid, files: [{ filename: 'src/main.rs' }] },
    { ...valid, files: [{ filename: 'docs/renamed.md', status: 'renamed', previous_filename: 'src/obsolete.rs' }] },
    { ...valid, files: [{ filename: 'docs/renamed.md', status: 'renamed' }] },
    null,
  ]) {
    const result = await readMainHealth(gh, { main: 'main' });
    assert.equal(result.state, 'pending');
    assert.equal(result.needsBuildRun, true);
  }
  comparison = valid;
  windows = [old, run(24, 'failure')];
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'failure');
  windows = [old, run(24, null, { status: 'in_progress' })];
  const pending = await readMainHealth(gh, { main: 'main' });
  assert.equal(pending.state, 'pending');
  assert.equal(pending.needsBuildRun, false);
  windows = [old, run(25)];
  assert.equal((await readMainHealth(gh, { main: 'main' })).state, 'success');
});

test('an older Windows package cannot cover embedded UI asset changes or renames', async () => {
  const old = run(22, 'success', { head_sha: 'b'.repeat(40) });
  let files = [];
  const gh = {
    must: async (_method, path) => path === '/commits/main' ? { sha: TIP } : {
      status: 'ahead', merge_base_commit: { sha: old.head_sha }, files,
    },
    list: async (path) => path.includes('build.yml') ? [old] : [run(23)],
  };
  for (const filename of [
    'docs/design/ui/sound/setup-mark-1.wav',
    'docs/design/ui/icons/openut.ico',
    'docs/design/ui/icons/app-48.png',
    'docs/design/ui/text/main_window.toml',
  ]) {
    const documentation = filename.replace('docs/design/ui/', 'docs/guide/');
    for (const file of [
      { filename, status: 'modified' },
      { filename: documentation, status: 'renamed', previous_filename: filename },
      { filename, status: 'renamed', previous_filename: documentation },
    ]) {
      files = [file];
      const result = await readMainHealth(gh, { main: 'main' });
      assert.equal(result.state, 'pending', JSON.stringify(file));
      assert.equal(result.needsBuildRun, true, JSON.stringify(file));
    }
  }
  files = [{ filename: 'docs/guide/install.md', status: 'modified' }];
  const docsOnly = await readMainHealth(gh, { main: 'main' });
  assert.equal(docsOnly.state, 'success');
  assert.equal(docsOnly.needsBuildRun, false);
});

test('a failed optional UI preview does not create a main incident', async () => {
  const checks = new Map([
    [`/actions/workflows/ci.yml/runs?branch=main&head_sha=${TIP}`, [run(20)]],
    ['/actions/workflows/build.yml/runs?branch=main', [run(21)]],
    ['/actions/workflows/ui-previews.yml/runs?branch=main', [run(22, 'failure', { event: 'workflow_dispatch' })]],
  ]);
  const gh = { list: async (path) => path.startsWith('/issues?') ? [] : checks.get(path),
    must: async (method, path) => {
      assert.equal(method, 'GET');
      assert.equal(path, '/commits/main');
      return { sha: TIP };
    } };
  const result = await readMainHealth(gh, { main: 'main' });
  const incidents = await syncMainIncidents(gh, { health: result, repo, main: 'main' });
  assert.equal(incidents.mergeBlocked, false);
  assert.deepEqual(incidents.openIncidents, []);
});

test('only bot-created main incidents are trusted, including legacy markers', () => {
  assert.equal(isMainIncident(incident()), true);
  assert.equal(isMainIncident(incident({ body: '<!-- handoff:main-health -->' })), true);
  assert.equal(isMainIncident(incident({ user: { login: 'stranger' } })), false);
  assert.equal(isMainIncident(incident({ user: { login: 'owner' } })), false);
  assert.equal(isMainIncident(incident({ pull_request: {} })), false);
  assert.equal(isMainIncident(incident({ body: 'main CI failed' })), false);
});

test('recovery needs later success of every failed workflow, including rerun attempts', () => {
  const issue = incident({ body: '<!-- handoff:main-health -->\n<!-- handoff:main-failed build.yml 12 1 -->' });
  assert.equal(mainIncidentRecovered(issue, [], health(check('ci.yml', 20), check('build.yml', 11))), false);
  assert.equal(mainIncidentRecovered(issue, [], health(check('ci.yml', 20), check('build.yml', 12))), false);
  assert.equal(mainIncidentRecovered(issue, [], health(check('ci.yml', 20), check('build.yml', 12, 'success', { run_attempt: 2 }))), true);
  assert.equal(mainIncidentRecovered(issue, [], health(check('ci.yml', 20), check('build.yml', 13))), true);
  assert.equal(mainIncidentRecovered(issue, [], health(check('ci.yml', 20), check('build.yml', 13, 'cancelled'))), false);
  assert.equal(mainIncidentRecovered(incident(), [], health(check('ci.yml', 11), check('build.yml', 9))), true);
  const laterBuild = { user: bot, body: '<!-- handoff:main-failed build.yml 30 1 -->' };
  assert.equal(mainIncidentRecovered(incident(), [laterBuild], health(check('ci.yml', 40), check('build.yml', 20))), false);
  assert.equal(mainIncidentRecovered(incident(), [{ ...laterBuild, user: { login: 'stranger' } }],
    health(check('ci.yml', 40), check('build.yml', 20))), true);
});

test('repair admission needs a target directive and reference, never native incident closure', () => {
  const pr = { body: '修復対象: #5\nRefs #5', user: { login: 'owner' }, base: { ref: 'main' },
    head: { repo: { full_name: repo } } };
  const admit = (candidate, issues = [incident()]) => isMainRepair(candidate, issues,
    { main: 'main', repo, closingIssues, closingIssuesIncludingCode });
  assert.equal(admit(pr), true);
  for (const body of ['Refs #5', '修復対象: #5', '修復対象: #5\nRefs #6',
    '`修復対象: #5`\nRefs #5', '```\n修復対象: #5\n```\nRefs #5',
    '修復対象: #5\n```\nRefs #5\n```', '    修復対象: #5\nRefs #5',
    '修復対象: #5\nRefs #5\nCloses #5', '修復対象: #5\nRefs #5\nFixes #5',
    '修復対象: #5\nRefs #5\n```\nCloses #5\n```', '修復対象: #5\nRefs #5\n`Closes #5`']) {
    assert.equal(admit({ ...pr, body }), false, body);
  }
  assert.equal(admit({ ...pr, user: { login: 'stranger' } }), false);
  assert.equal(admit({ ...pr, draft: true }), false);
  assert.equal(admit({ ...pr, base: { ref: 'other' } }), false);
  assert.equal(admit({ ...pr, head: { repo: { full_name: 'stranger/fork' } } }), false);
  assert.equal(admit(pr, [incident({ state: 'closed' })]), false);
  assert.equal(admit(pr, [incident({ user: { login: 'owner' } })]), false);
  assert.equal(isMainRepair(pr, [incident()], { main: 'main', repo, closingIssues }), false);
});

function world(initial = [], { claimRefs = new Map(), staleIssues = false } = {}) {
  const issues = structuredClone(initial);
  const comments = new Map(issues.map((issue) => [issue.number, []]));
  const wakes = [];
  const calls = [];
  const logs = [];
  let failWake = false;
  let failRetry = false;
  let failClaim = false;
  let uncertainClaim = false;
  let failClaimRead = false;
  let claimResponse = null;
  let claimStatus = 201;
  const gh = {
    async call(method, path, data) {
      assert.equal(method, 'POST');
      assert.equal(path, '/git/refs');
      try { return { ok: true, status: claimStatus, data: await this.must(method, path, data) }; }
      catch (error) {
        if (error.status) return { ok: false, status: error.status, data: null };
        throw error;
      }
    },
    async list(path) {
      if (path.startsWith('/issues?')) return staleIssues ? [] : issues;
      const match = path.match(/^\/issues\/(\d+)\/comments$/);
      assert.ok(match, path);
      return comments.get(Number(match[1]));
    },
    async must(method, path, data) {
      calls.push({ method, path, data });
      if (method === 'POST' && path === '/git/refs') {
        if (failClaim) throw Object.assign(new Error('unavailable'), { status: 403 });
        if (claimRefs.has(data.ref)) throw Object.assign(new Error('exists'), { status: 422 });
        const claim = { ref: data.ref, object: { type: 'commit', sha: data.sha } };
        claimRefs.set(data.ref, claim);
        if (uncertainClaim) throw Object.assign(new Error('private response detail'),
          uncertainClaim === 'timeout' ? { name: 'AbortError' } : { status: 503 });
        return claimResponse ?? claim;
      }
      if (method === 'GET' && path.startsWith('/git/ref/')) {
        if (failClaimRead) throw Object.assign(new Error('private response detail'), { status: 403 });
        const claim = claimRefs.get(`refs/${path.slice('/git/ref/'.length)}`);
        if (!claim) throw Object.assign(new Error('not found'), { status: 404 });
        return claim;
      }
      if (method === 'POST' && path.endsWith('/rerun-failed-jobs')) {
        if (failRetry) throw Object.assign(new Error('unavailable'), { status: 503 });
        return;
      }
      if (method === 'POST' && path === '/issues') {
        const issue = incident({ number: 100 + issues.length, ...data });
        issues.push(issue); comments.set(issue.number, []); return issue;
      }
      const match = path.match(/^\/issues\/(\d+)(\/comments)?$/);
      assert.ok(match, path);
      const number = Number(match[1]);
      if (method === 'POST') { comments.get(number).push({ user: bot, body: data.body }); return; }
      assert.equal(method, 'PATCH');
      Object.assign(issues.find((issue) => issue.number === number), data);
    },
  };
  const options = { repo, main: 'main', sign: 'test automation',
    async setRole(number, labels, role) {
      issues.find((issue) => issue.number === number).labels = [...labels.filter((label) => !label.startsWith('role:')
        && !['waiting', 'backlog'].includes(label)), ...(role ? [role] : [])];
    },
    async wake(role, number) { if (failWake) { failWake = false; return false; } wakes.push({ role, number }); return true; } };
  return { issues, comments, wakes, calls, logs, claimRefs, set failWake(value) { failWake = value; },
    set failRetry(value) { failRetry = value; },
    set failClaim(value) { failClaim = value; },
    set uncertainClaim(value) { uncertainClaim = value; },
    set failClaimRead(value) { failClaimRead = value; },
    set claimResponse(value) { claimResponse = value; },
    set claimStatus(value) { claimStatus = value; },
    sweep: (state) => syncMainIncidents(gh, { ...options, health: state, log: (line) => logs.push(line) }) };
}

const periodicFailure = (extra = {}) => run(20, 'startup_failure', { event: 'schedule', ...extra });
const periodicHealth = (...runs) => ({ ...health({
  workflow: 'ci.yml', name: 'CI', ...mainCheckState(runs, 'main', TIP),
}, check('build.yml', 19)), sha: TIP });
const retryCalls = (w) => w.calls.filter(({ path }) => path.endsWith('/rerun-failed-jobs'));
const retryRef = 'refs/heads/automation/main-retry/Y2kueW1s/20-attempt-1';

test('same-SHA periodic startup failure retries failed jobs once and waits for proof', async () => {
  const w = world();
  const earlier = run(17);
  let result = await w.sweep(periodicHealth(earlier, periodicFailure()));
  assert.equal(result.mergeBlocked, true);
  assert.equal(w.issues.length, 0);
  assert.equal(retryCalls(w).length, 1);
  assert.equal(retryCalls(w)[0].path, '/actions/runs/20/rerun-failed-jobs');
  for (const run of [
    periodicFailure({ status: 'in_progress', conclusion: null, run_attempt: 2 }),
    periodicFailure({ conclusion: 'cancelled', run_attempt: 2 }),
  ]) {
    result = await w.sweep(periodicHealth(earlier, run));
    assert.equal(result.mergeBlocked, true);
    assert.equal(retryCalls(w).length, 1);
    assert.equal(w.issues.length, 0);
  }
  await w.sweep(periodicHealth(earlier, periodicFailure({ run_attempt: 2 })));
  assert.equal(retryCalls(w).length, 1);
  assert.equal(w.issues.length, 1);
  assert.equal(w.issues[0].state, 'open');
  assert.match(w.issues[0].body, /handoff:main-failed ci.yml 20 2/);
  result = await w.sweep(periodicHealth(earlier, periodicFailure({ conclusion: 'success', run_attempt: 3 })));
  assert.equal(result.mergeBlocked, false);
  assert.equal(w.issues[0].state, 'closed');
});

test('repeated attempt-one snapshots use one atomic claim even with a stale Issue listing', async () => {
  const w = world([], { staleIssues: true });
  const snapshot = periodicHealth(run(17), periodicFailure());
  await w.sweep(snapshot);
  await w.sweep(snapshot);
  await w.sweep(snapshot);
  assert.equal(retryCalls(w).length, 1);
  assert.deepEqual(w.claimRefs.get(retryRef), { ref: retryRef, object: { type: 'commit', sha: TIP } });
  const claim = w.calls.find((call) => call.method === 'POST' && call.path === '/git/refs');
  assert.deepEqual(claim.data, { ref: retryRef, sha: TIP });
  assert.ok(w.calls.indexOf(claim) < w.calls.indexOf(retryCalls(w)[0]));
  assert.equal(w.calls.some((call) => call.method === 'DELETE'), false, 'claims cannot be erased by a later sweep');
});

test('concurrent sweeps sharing the claim dispatch failed jobs only once', async () => {
  const claimRefs = new Map();
  const first = world([], { claimRefs });
  const second = world([], { claimRefs });
  const snapshot = periodicHealth(run(17), periodicFailure());
  const results = await Promise.all([first.sweep(snapshot), second.sweep(snapshot)]);
  assert.equal(retryCalls(first).length + retryCalls(second).length, 1);
  assert.equal(results.every((result) => result.mergeBlocked), true);
  assert.equal(first.issues.length + second.issues.length, 1, 'the sweep without ownership escalates uncertainty');
});

test('failed, uncertain or mismatched claim creation never dispatches the workflow', async () => {
  const snapshot = periodicHealth(run(17), periodicFailure());
  for (const mode of ['denied', 'lost-response', 'timeout', 'not-created', 'wrong-response-sha', 'wrong-response-ref', 'wrong-object-type']) {
    const w = world();
    if (mode === 'denied') w.failClaim = true;
    if (mode === 'lost-response') w.uncertainClaim = true;
    if (mode === 'timeout') w.uncertainClaim = 'timeout';
    if (mode === 'not-created') w.claimStatus = 200;
    if (mode === 'wrong-response-sha') w.claimResponse = { ref: retryRef, object: { type: 'commit', sha: 'b'.repeat(40) } };
    if (mode === 'wrong-response-ref') w.claimResponse = { ref: 'refs/heads/main', object: { type: 'commit', sha: TIP } };
    if (mode === 'wrong-object-type') w.claimResponse = { ref: retryRef, object: { type: 'tag', sha: TIP } };
    assert.equal((await w.sweep(snapshot)).mergeBlocked, true, mode);
    assert.equal(retryCalls(w).length, 0, mode);
    assert.equal(w.issues.length, 1, mode);
    assert.equal(w.wakes.length, 1, mode);
    assert.doesNotMatch(w.logs.join('\n'), /private response detail/, mode);
    await w.sweep(snapshot);
    assert.equal(retryCalls(w).length, 0, mode);
    assert.equal(w.wakes.length, 1, mode);
  }
});

test('an unreadable existing claim escalates once without dispatching or exposing response text', async () => {
  const w = world([], { claimRefs: new Map([[retryRef, { ref: retryRef, object: { type: 'commit', sha: TIP } }]]) });
  w.failClaimRead = true;
  const snapshot = periodicHealth(run(17), periodicFailure());
  assert.equal((await w.sweep(snapshot)).mergeBlocked, true);
  assert.equal((await w.sweep(snapshot)).mergeBlocked, true);
  assert.equal(retryCalls(w).length, 0);
  assert.equal(w.issues.length, 1);
  assert.equal(w.wakes.length, 1);
  assert.match(w.logs.join('\n'), /claim read failed \(HTTP 403\)/);
  assert.doesNotMatch(w.logs.join('\n'), /private response detail/);
});

test('an existing claim from a crashed dispatcher is not permission to dispatch again', async () => {
  const snapshot = periodicHealth(run(17), periodicFailure());
  for (const claim of [
    { ref: retryRef, object: { type: 'commit', sha: TIP } },
    { ref: retryRef, object: { type: 'commit', sha: 'b'.repeat(40) } },
    { ref: 'refs/heads/main', object: { type: 'commit', sha: TIP } },
  ]) {
    const w = world([], { claimRefs: new Map([[retryRef, claim]]) });
    assert.equal((await w.sweep(snapshot)).mergeBlocked, true);
    assert.equal(retryCalls(w).length, 0);
    assert.equal(w.issues.length, 1);
    assert.ok(w.calls.some((call) => call.method === 'GET'
      && call.path === '/git/ref/heads/automation/main-retry/Y2kueW1s/20-attempt-1'));
  }
});

test('a rejected dispatch retains its claim across stale Issue reads and later sweeps', async () => {
  const w = world([], { staleIssues: true });
  w.failRetry = true;
  const snapshot = periodicHealth(run(17), periodicFailure());
  await w.sweep(snapshot);
  w.failRetry = false;
  await w.sweep(snapshot);
  assert.equal(retryCalls(w).length, 1);
  assert.equal(w.claimRefs.has(retryRef), true);
});

test('a claim cannot substitute for a current main SHA or prior same-SHA success', async () => {
  const good = periodicHealth(run(17), periodicFailure());
  for (const snapshot of [
    { ...good, sha: 'b'.repeat(40) },
    { ...good, sha: null },
    { ...good, failures: [{ ...good.failures[0], priorSuccess: run(17, 'success', { head_sha: 'b'.repeat(40) }) }] },
  ]) {
    const w = world();
    assert.equal((await w.sweep(snapshot)).mergeBlocked, true);
    assert.equal(retryCalls(w).length, 0);
    assert.equal(w.claimRefs.size, 0);
  }
});

test('regular failure, different-SHA success or rejected retry preserves the incident', async () => {
  for (const runs of [
    [run(17), periodicFailure({ conclusion: 'failure' })],
    [run(17), periodicFailure({ conclusion: 'timed_out' })],
    [run(17), periodicFailure({ event: 'push' })],
    [run(17, 'success', { head_sha: 'b'.repeat(40) }), periodicFailure()],
  ]) {
    const w = world();
    const result = await w.sweep(periodicHealth(...runs));
    assert.equal(result.mergeBlocked, true);
    assert.equal(retryCalls(w).length, 0);
    assert.equal(w.issues.length, 1);
  }
  const w = world();
  w.failRetry = true;
  const status = periodicHealth(run(17), periodicFailure());
  await w.sweep(status);
  await w.sweep(status);
  assert.equal(retryCalls(w).length, 1);
  assert.equal(w.issues.length, 1);
});

test('failure and recovery replay keeps one incident and reports a new failing run once', async () => {
  const w = world();
  let result = await w.sweep(health(check('ci.yml', 10), check('build.yml', 20, 'failure')));
  const issue = w.issues[0];
  assert.equal(w.issues.length, 1);
  assert.equal(w.wakes.length, 1);
  assert.equal(result.protectedIssueNumbers.has(issue.number), true);
  await w.sweep(health(check('ci.yml', 10), check('build.yml', 20, 'failure')));
  assert.equal(w.wakes.length, 1);
  issue.labels = ['bug', 'ci', 'waiting'];
  await w.sweep(health(check('ci.yml', 30, 'failure'), check('build.yml', 20, 'failure')));
  assert.equal(w.issues.length, 1);
  assert.equal(w.wakes.length, 2);
  assert.ok(issue.labels.includes('role:impl'));
  await w.sweep(health(check('ci.yml', 40), check('build.yml', 20, 'failure')));
  assert.equal(issue.state, 'open');
  await w.sweep(health(check('ci.yml', 40), check('build.yml', 41, 'cancelled')));
  assert.equal(issue.state, 'open');
  result = await w.sweep(health(check('ci.yml', 40), check('build.yml', 42)));
  assert.equal(issue.state, 'closed');
  assert.equal(result.openIncidents.length, 0);
  assert.equal(result.protectedIssueNumbers.has(issue.number), true);
  await w.sweep(health(check('ci.yml', 50, 'failure'), check('build.yml', 42)));
  assert.equal(w.issues.length, 2);
});

test('interrupted notification retries without another incident or a false done marker', async () => {
  const w = world();
  w.failWake = true;
  const state = health(check('ci.yml', 10, 'failure'), check('build.yml', 11));
  await w.sweep(state);
  assert.equal(w.comments.get(w.issues[0].number).length, 0);
  await w.sweep(state);
  await w.sweep(state);
  assert.equal(w.issues.length, 1);
  assert.equal(w.wakes.length, 1);
  assert.equal(w.comments.get(w.issues[0].number).length, 1);
});

test('an ancestor retry success leaves the recorded failure blocking merges until a later recovery', async () => {
  const w = world();
  const failedRun = run(20, 'failure');
  const build = check('build.yml', 30);
  let result = await w.sweep(health({ workflow: 'ci.yml', name: 'CI',
    ...mainCheckState([failedRun], 'main') }, build));
  const issue = w.issues[0];
  assert.equal(result.mergeBlocked, true);
  const oldRetry = run(10, 'success', { head_sha: 'b'.repeat(40), run_attempt: 2,
    run_started_at: new Date(40_000).toISOString() });
  // Even if an API response temporarily omits the newer failed run, the
  // persisted incident independently prevents an unrelated green clearing it.
  const unrelatedGreen = { workflow: 'ci.yml', name: 'CI',
    ...mainCheckState([oldRetry], 'main') };
  assert.equal(unrelatedGreen.state, 'success');
  result = await w.sweep(health(unrelatedGreen, build));
  assert.equal(issue.state, 'open');
  assert.equal(result.openIncidents.length, 1);
  assert.equal(result.mergeBlocked, true);
  const recovered = { workflow: 'ci.yml', name: 'CI',
    ...mainCheckState([failedRun, oldRetry, run(21, 'success', {
      run_started_at: new Date(50_000).toISOString() })], 'main') };
  result = await w.sweep(health(recovered, build));
  assert.equal(issue.state, 'closed');
  assert.equal(result.openIncidents.length, 0);
  assert.equal(result.mergeBlocked, false);
});

test('an old ancestor retry finishing before the first sweep cannot hide a newer main failure', async () => {
  const w = world();
  const oldRetry = run(10, 'success', { head_sha: 'b'.repeat(40), run_attempt: 2,
    run_started_at: new Date(40_000).toISOString() });
  const failedRun = run(20, 'failure');
  const ci = { workflow: 'ci.yml', name: 'CI', ...mainCheckState([oldRetry, failedRun], 'main') };
  assert.equal(ci.state, 'failure');
  assert.equal(ci.run.id, 20);
  const result = await w.sweep(health(ci, check('build.yml', 30)));
  assert.equal(w.issues.length, 1);
  assert.match(w.issues[0].body, /handoff:main-failed ci\.yml 20 1/);
  assert.equal(result.mergeBlocked, true);
});

test('legacy incidents recover only after main and forged incidents remain unchanged', async () => {
  const w = world([incident(), incident({ number: 6, user: { login: 'stranger' } })]);
  await w.sweep(health(check('ci.yml', 11), check('build.yml', 7)));
  assert.equal(w.issues[0].state, 'closed');
  assert.equal(w.issues[1].state, 'open');
  const closed = world([incident({ state: 'closed' })]);
  await closed.sweep(health(check('ci.yml', 10, 'failure'), check('build.yml', 9)));
  assert.equal(closed.issues.length, 1);
  assert.equal(closed.wakes.length, 0);
});
