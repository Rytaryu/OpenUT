import assert from 'node:assert/strict';
import test from 'node:test';
import {
  analysisState,
  BUILD_JOBS,
  CI_JOBS,
  CODEQL_JOBS,
  CODEQL_LANGUAGES,
  CODEQL_PATH,
  codeqlCheckState,
  newestRun,
  readPrChecks,
  workflowState,
} from './pr-checks.mjs';

const SHA = 'a'.repeat(40);
const BASE = 'b'.repeat(40);
const MERGE = 'c'.repeat(40);
const OLD = 'd'.repeat(40);
const REF = 'refs/pull/782/head';
const MERGE_REF = 'refs/pull/782/merge';
const START = '2026-12-08T04:00:00Z';
const AFTER = '2026-12-08T04:02:00Z';
const PR = { number: 782, head: { sha: SHA }, base: { ref: 'main', sha: BASE }, merge_commit_sha: MERGE };
const successJobs = (names) => names.map((name) => ({ name, status: 'completed', conclusion: 'success', head_sha: SHA }));
const successfulRun = (id, extra = {}) => ({ id, head_sha: SHA, event: 'pull_request',
  status: 'completed', conclusion: 'success', created_at: START, run_started_at: START, run_attempt: 1, ...extra });
const successfulCheck = (extra = {}) => ({ id: 11, name: 'CodeQL', head_sha: SHA,
  app: { slug: 'github-advanced-security' }, status: 'completed', conclusion: 'success', ...extra });
const successfulAnalyses = (sha = SHA) => CODEQL_LANGUAGES.map((language, index) => ({ id: index + 1,
  commit_sha: sha, ref: REF, created_at: AFTER, tool: { name: 'CodeQL' },
  category: `/language:${language}`, error: '' }));

function fixture() {
  const lists = new Map([
    [`/actions/workflows/ci.yml/runs?head_sha=${SHA}`, [successfulRun(1)]],
    [`/actions/workflows/build.yml/runs?head_sha=${SHA}`, [successfulRun(2)]],
    ['/actions/runs/1/jobs?filter=all', successJobs(CI_JOBS)],
    ['/actions/runs/2/jobs?filter=all', successJobs(BUILD_JOBS)],
    [`/actions/runs?head_sha=${SHA}`, [successfulRun(3, { path: CODEQL_PATH, event: 'dynamic', name: 'PR #782' })]],
    ['/actions/runs/3/jobs?filter=all', successJobs(CODEQL_JOBS)],
    [`/commits/${SHA}/check-runs?filter=latest`, [successfulCheck()]],
    [`/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`, successfulAnalyses()],
    [`/code-scanning/alerts?state=open&ref=${encodeURIComponent(REF)}&tool_name=CodeQL`, []],
    [`/code-scanning/analyses?ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`, []],
    [`/code-scanning/alerts?state=open&ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`, []],
  ]);
  const gets = new Map([[`/commits/${MERGE}`, { ok: true,
    data: { parents: [{ sha: BASE }, { sha: SHA }] } }]]);
  const calls = [];
  const gh = {
    list: async (path) => {
      calls.push(path);
      if (!lists.has(path)) throw new Error(`Unexpected list endpoint: ${path}`);
      const value = lists.get(path);
      if (value instanceof Error) throw value;
      return structuredClone(value);
    },
    get: async (path) => {
      calls.push(path);
      if (!gets.has(path)) throw new Error(`Unexpected GET endpoint: ${path}`);
      const value = gets.get(path);
      if (value instanceof Error) throw value;
      return structuredClone(value);
    },
  };
  return { gh, lists, gets, calls, check: () => readPrChecks(gh, structuredClone(PR)) };
}

test('requires the five normal CI jobs, the Windows package build, and the three CodeQL languages', () => {
  assert.deepEqual(CI_JOBS, ['verify (ubuntu-latest)', 'verify (windows-latest)', 'hand-off scripts',
    'release checksum (ubuntu-latest)', 'release checksum (windows-latest)']);
  assert.deepEqual(BUILD_JOBS, ['build (windows-latest)']);
  assert.deepEqual(CODEQL_JOBS, ['Analyze (actions)', 'Analyze (javascript-typescript)', 'Analyze (rust)']);
});

test('a successful latest head has six independently verified evidence groups', async () => {
  const world = fixture();
  const result = await world.check();
  assert.equal(result.state, 'success');
  assert.equal(result.evidence.length, 6);
  assert.ok(result.evidence.every((item) => item.state === 'success'));
  assert.ok(!world.calls.includes(`/commits/${MERGE}`));
  assert.ok(world.calls.some((path) => path.includes('refs%2Fpull%2F782%2Fhead')));
  assert.ok(!world.calls.some((path) => path.includes('refs%2Fpull%2F782%2Fmerge')));
});

test('a failed optional UI preview does not block a verified PR', async () => {
  const world = fixture();
  const path = `/actions/runs?head_sha=${SHA}`;
  world.lists.set(path, [...world.lists.get(path), successfulRun(4, {
    path: '.github/workflows/ui-previews.yml', event: 'workflow_dispatch', conclusion: 'failure',
  })]);
  assert.equal((await world.check()).state, 'success');
  assert.ok(!world.calls.some((item) => item.includes('/runs/4/')));
});

test('rerunning an older run cannot reuse the success of a newer-created run', () => {
  const olderRerun = successfulRun(1, { run_started_at: AFTER, status: 'in_progress', conclusion: null, run_attempt: 2 });
  const newer = successfulRun(2, { created_at: '2026-12-08T04:01:00Z', run_started_at: '2026-12-08T04:01:00Z' });
  assert.equal(newestRun([olderRerun, newer]).id, 1);
  assert.equal(workflowState(newestRun([olderRerun, newer]), successJobs(CI_JOBS), CI_JOBS), 'pending');
});

test('a failed-jobs retry reuses only exact-commit analyses uploaded during the same original run', async () => {
  const world = fixture();
  const runPath = `/actions/runs?head_sha=${SHA}`;
  const analysisPath = `/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`;
  world.lists.set(runPath, [successfulRun(3, { path: CODEQL_PATH, event: 'dynamic',
    run_attempt: 2, run_started_at: '2026-12-08T04:03:00Z' })]);
  // All required latest jobs/checks are successful. Other language uploads
  // finished after the run began but before this failed-jobs retry began.
  assert.equal((await world.check()).state, 'success');
  world.lists.set(analysisPath, successfulAnalyses().map((analysis) => ({ ...analysis,
    created_at: '2026-12-08T03:59:00Z' })));
  assert.equal((await world.check()).state, 'pending');
  world.lists.set(analysisPath, successfulAnalyses(OLD));
  assert.equal((await world.check()).state, 'pending');
});

for (const [name, workflow, names, runId] of [
  ['CI', 'ci.yml', CI_JOBS, 1], ['CodeQL', null, CODEQL_JOBS, 3],
]) {
  test(`${name} failed-jobs-only retry reuses successful jobs only within its selected workflow run`, async () => {
    const world = fixture();
    const originalJobs = names.map((jobName, index) => ({ id: index + 100, run_id: runId, head_sha: SHA,
      name: jobName, status: 'completed', conclusion: index === 0 ? 'failure' : 'success', run_attempt: 1 }));
    const retriedJob = { ...originalJobs[0], id: 200, conclusion: 'success', run_attempt: 2 };
    const jobsPath = `/actions/runs/${runId}/jobs?filter=all`;
    const runPath = workflow ? `/actions/workflows/${workflow}/runs?head_sha=${SHA}` : `/actions/runs?head_sha=${SHA}`;
    world.lists.set(runPath, [successfulRun(runId, { run_attempt: 2,
      ...(workflow ? {} : { event: 'dynamic', path: CODEQL_PATH }) })]);
    world.lists.set(jobsPath, [...originalJobs, retriedJob]);
    assert.equal((await world.check()).state, 'success');
    for (const conclusion of ['skipped', 'cancelled', null]) {
      world.lists.set(jobsPath, [...originalJobs, { ...retriedJob, conclusion,
        status: conclusion === null ? 'in_progress' : 'completed' }]);
      assert.equal((await world.check()).state, 'pending');
    }
    world.lists.set(jobsPath, [...originalJobs, { ...retriedJob, run_id: 999 }]);
    assert.equal((await world.check()).state, 'failure');
    world.lists.set(jobsPath, [...originalJobs, { ...retriedJob, head_sha: OLD }]);
    assert.equal((await world.check()).state, 'failure');
    // A similarly named job from another workflow run cannot fill a missing
    // required job, even if that other workflow ran at the same commit.
    world.lists.set(jobsPath, [...originalJobs.slice(1), { ...retriedJob, run_id: 999 }]);
    assert.equal((await world.check()).state, 'pending');
  });
}

test('the latest run wins independent of response order and preserves a newer retry attempt', () => {
  const old = successfulRun(1);
  const latest = successfulRun(2, { created_at: AFTER, run_attempt: 3, status: 'in_progress', conclusion: null });
  assert.equal(newestRun([latest, old]), latest);
  assert.equal(newestRun([old, latest]), latest);
  assert.equal(newestRun([]), null);
  assert.equal(newestRun([successfulRun(3), successfulRun(4)]).id, 4);
  assert.equal(workflowState(latest, successJobs(CI_JOBS), CI_JOBS), 'pending');
});

for (const conclusion of ['failure', 'timed_out', 'startup_failure', 'action_required']) {
  test(`a completed required workflow with ${conclusion} fails before review`, async () => {
    const world = fixture();
    world.lists.set(`/actions/workflows/ci.yml/runs?head_sha=${SHA}`,
      [successfulRun(1, { conclusion })]);
    assert.equal((await world.check()).state, 'failure');
  });
}

for (const conclusion of ['cancelled', 'skipped', 'neutral', null]) {
  test(`a latest ${String(conclusion)} run cannot reuse an earlier success`, async () => {
    const world = fixture();
    world.lists.get(`/actions/workflows/ci.yml/runs?head_sha=${SHA}`).push(
      successfulRun(4, { created_at: AFTER, conclusion }));
    world.lists.set('/actions/runs/4/jobs?filter=all', successJobs(CI_JOBS));
    assert.equal((await world.check()).state, 'pending');
  });
}

for (const [name, path, required] of [
  ['CI', '/actions/runs/1/jobs?filter=all', CI_JOBS],
  ['Windows build', '/actions/runs/2/jobs?filter=all', BUILD_JOBS],
  ['CodeQL', '/actions/runs/3/jobs?filter=all', CODEQL_JOBS],
]) {
  test(`${name} workflow success cannot replace a missing or skipped required job`, async () => {
    for (const state of ['missing', 'skipped', 'cancelled', 'in_progress']) {
      const world = fixture();
      const jobs = successJobs(required);
      if (state === 'missing') jobs.pop();
      else Object.assign(jobs.at(-1), { status: state === 'in_progress' ? state : 'completed', conclusion: state });
      world.lists.set(path, jobs);
      assert.equal((await world.check()).state, 'pending', state);
    }
  });

  test(`${name} workflow success does not hide a failed required job`, async () => {
    const world = fixture();
    const jobs = successJobs(required);
    jobs[0].conclusion = 'failure';
    world.lists.set(path, jobs);
    assert.equal((await world.check()).state, 'failure');
  });
}

test('optional skipped UI captures do not invalidate the required CI jobs', async () => {
  const world = fixture();
  world.lists.get('/actions/runs/1/jobs?filter=all').push({ name: 'Windows UI probe artifact',
    status: 'completed', conclusion: 'skipped', head_sha: SHA });
  assert.equal((await world.check()).state, 'success');
});

test('old SHA, schedule, and unrelated workflow runs cannot satisfy the required checks', async () => {
  for (const extra of [{ head_sha: OLD }, { event: 'schedule' }, { event: 'push' }]) {
    const world = fixture();
    world.lists.set(`/actions/workflows/ci.yml/runs?head_sha=${SHA}`, [successfulRun(1, extra)]);
    assert.equal((await world.check()).state, 'pending');
  }
  const world = fixture();
  world.lists.set(`/actions/runs?head_sha=${SHA}`, [successfulRun(3,
    { path: '.github/workflows/spoof-codeql.yml', event: 'dynamic', name: 'CodeQL' })]);
  assert.equal((await world.check()).state, 'failure');
});

test('a retargeted stack with successful CI and package checks returns the missing CodeQL action once evidence is readable', async () => {
  const world = fixture();
  const runPath = `/actions/runs?head_sha=${SHA}`;
  const originalRun = world.lists.get(runPath);
  const analysisPath = `/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`;
  const originalAnalyses = world.lists.get(analysisPath);
  world.lists.set(runPath, []);
  world.lists.set(analysisPath, []);
  const stacked = { ...structuredClone(PR), base: { ...PR.base, ref: 'feat/lower-pr' } };
  assert.equal((await readPrChecks(world.gh, stacked)).state, 'pending');
  stacked.base.ref = 'main';
  let result = await readPrChecks(world.gh, stacked);
  assert.equal(result.state, 'failure');
  assert.equal(result.evidence.find((item) => item.reason === 'codeql-not-started').name, 'CodeQL 未実行');
  // Reopening or pushing starts the default-setup run; a running run is still
  // pending, never a second missing-run failure or a successful review gate.
  world.lists.set(runPath, [{ ...originalRun[0], status: 'in_progress', conclusion: null }]);
  assert.equal((await readPrChecks(world.gh, stacked)).state, 'pending');
  world.lists.set(runPath, originalRun);
  world.lists.set(analysisPath, originalAnalyses);
  assert.equal((await readPrChecks(world.gh, stacked)).state, 'success');
});

test('missing CodeQL does not report an author action while ordinary checks or API evidence are incomplete', async () => {
  for (const pending of ['CI', 'Windows build', 'API']) {
    const world = fixture();
    world.lists.set(`/actions/runs?head_sha=${SHA}`, []);
    if (pending === 'API') {
      world.lists.set(`/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`, new Error('403 Private details'));
    } else {
      const path = `/actions/workflows/${pending === 'CI' ? 'ci.yml' : 'build.yml'}/runs?head_sha=${SHA}`;
      world.lists.get(path)[0].status = 'in_progress';
      world.lists.get(path)[0].conclusion = null;
    }
    const result = await world.check();
    assert.equal(result.state, 'pending');
    assert.equal(result.evidence.some((item) => item.reason === 'codeql-not-started'), false);
  }
});

test('default setup is identified by its path rather than its PR-specific name', async () => {
  const world = fixture();
  assert.equal(world.lists.get(`/actions/runs?head_sha=${SHA}`)[0].name, 'PR #782');
  assert.equal((await world.check()).state, 'success');
});

test('#782 regression: successful CI and analyses with four open CodeQL alerts fail before review', async () => {
  const world = fixture();
  world.lists.set(`/code-scanning/alerts?state=open&ref=${encodeURIComponent(REF)}&tool_name=CodeQL`,
    Array.from({ length: 4 }, (_, index) => ({ number: index + 1, state: 'open',
      most_recent_instance: { location: { path: 'tests/synthetic.mjs' } } })));
  const result = await world.check();
  assert.equal(result.state, 'failure');
  assert.equal(result.evidence.find((item) => item.name === 'CodeQL analysis').state, 'success');
  assert.equal(result.evidence.find((item) => item.name === 'CodeQL alerts').state, 'failure');
  assert.ok(!JSON.stringify(result).includes('synthetic.mjs'));
  assert.ok(!JSON.stringify(result).includes('most_recent_instance'));
});

test('a forged CodeQL check from another app or SHA does not pass', () => {
  for (const extra of [{ app: { slug: 'github-actions' } }, { head_sha: OLD }, { name: 'CodeQL fake' }]) {
    assert.equal(codeqlCheckState([successfulCheck(extra)], SHA), 'pending');
  }
  assert.equal(codeqlCheckState([successfulCheck(), successfulCheck({ id: 12,
    status: 'in_progress', conclusion: null })], SHA), 'pending');
  assert.equal(codeqlCheckState([successfulCheck({ conclusion: 'failure' })], SHA), 'failure');
});

test('analyses require every configured language, the exact PR ref and a current commit', () => {
  const options = { sha: SHA, ref: REF, startedAt: START };
  assert.equal(analysisState(successfulAnalyses(), options), 'success');
  assert.equal(analysisState(successfulAnalyses(MERGE), options), 'pending');
  assert.equal(analysisState(successfulAnalyses(MERGE), { ...options, sha: MERGE }), 'success');
  assert.equal(analysisState(successfulAnalyses(OLD), options), 'pending');
  assert.equal(analysisState(successfulAnalyses().slice(0, -1), options), 'pending');
  assert.equal(analysisState(successfulAnalyses().map((item) => ({ ...item, ref: 'refs/heads/main' })), options), 'pending');
  assert.equal(analysisState(successfulAnalyses().map((item) => ({ ...item, tool: { name: 'Other' } })), options), 'pending');
  assert.equal(analysisState(successfulAnalyses().map((item) => ({ ...item, created_at: '2026-12-07T00:00:00Z' })), options), 'pending');
  assert.equal(analysisState(successfulAnalyses().map((item) => ({ ...item, error: undefined })), options), 'pending');
});

test('the newest analysis in each language decides, including upload errors', () => {
  const options = { sha: SHA, ref: REF, startedAt: START };
  const analyses = successfulAnalyses();
  const bad = { ...analyses[0], id: 20, created_at: '2026-12-08T04:03:00Z', error: 'Synthetic upload failure' };
  assert.equal(analysisState([...analyses, bad], options), 'failure');
  const retry = { ...bad, id: 21, created_at: '2026-12-08T04:04:00Z', error: '' };
  assert.equal(analysisState([retry, ...analyses, bad], options), 'success');
});

test('synthetic merge SARIF requires the current base and head as exactly two ordered parents', async () => {
  const headKey = `/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`;
  const key = `/code-scanning/analyses?ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`;
  const mergeAnalyses = successfulAnalyses(MERGE).map((item) => ({ ...item, ref: MERGE_REF }));
  const valid = fixture();
  valid.lists.set(headKey, []);
  valid.lists.set(key, mergeAnalyses);
  assert.equal((await valid.check()).state, 'success');
  for (const parents of [[{ sha: OLD }, { sha: SHA }], [{ sha: BASE }, { sha: OLD }],
    [{ sha: SHA }, { sha: BASE }], [{ sha: BASE }], [{ sha: BASE }, { sha: SHA }, { sha: OLD }]]) {
    const world = fixture();
    world.lists.set(headKey, []);
    world.lists.set(key, mergeAnalyses);
    world.gets.set(`/commits/${MERGE}`, { ok: true, data: { parents } });
    assert.equal((await world.check()).state, 'pending');
  }
});

test('default-setup head uploads pass even when the unused merge ref does not exist', async () => {
  const world = fixture();
  for (const key of [...world.lists.keys()].filter((path) => path.includes(encodeURIComponent(MERGE_REF)))) {
    world.lists.set(key, Object.assign(new Error('Synthetic missing ref'), { status: 404 }));
  }
  world.gets.set(`/commits/${MERGE}`, { ok: false, status: 404 });
  const result = await world.check();
  assert.equal(result.state, 'success');
  assert.equal(result.evidence.find((item) => item.name === 'CodeQL upload').refMode, 'head');
  assert.ok(world.calls.every((path) => !path.includes(encodeURIComponent(MERGE_REF)) && !path.includes(MERGE)));
});

test('an absent head ref falls back to one complete parent-verified merge snapshot', async () => {
  const world = fixture();
  world.lists.set(`/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`,
    Object.assign(new Error('Synthetic missing ref'), { status: 404 }));
  world.lists.set(`/code-scanning/analyses?ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`,
    successfulAnalyses(MERGE).map((item) => ({ ...item, ref: MERGE_REF })));
  const result = await world.check();
  assert.equal(result.state, 'success');
  assert.equal(result.evidence.find((item) => item.name === 'CodeQL upload').refMode, 'merge');
  assert.ok(world.calls.includes(`/commits/${MERGE}`));
});

test('partial or failed current head analyses cannot be filled with languages from another ref', async () => {
  for (const error of [null, 'Synthetic analysis error']) {
    const world = fixture();
    const head = successfulAnalyses().slice(0, 1);
    if (error) head[0].error = error;
    world.lists.set(`/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`, head);
    world.lists.set(`/code-scanning/analyses?ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`,
      successfulAnalyses(MERGE).slice(1).map((item) => ({ ...item, ref: MERGE_REF })));
    const result = await world.check();
    assert.equal(result.state, error ? 'failure' : 'pending');
    assert.ok(!world.calls.some((path) => path.includes(encodeURIComponent(MERGE_REF))));
  }
});

test('an old head or cross-paired head/merge ref and SHA never satisfies the upload group', async () => {
  const headKey = `/code-scanning/analyses?ref=${encodeURIComponent(REF)}&tool_name=CodeQL`;
  const mergeKey = `/code-scanning/analyses?ref=${encodeURIComponent(MERGE_REF)}&tool_name=CodeQL`;
  for (const analyses of [successfulAnalyses(OLD), successfulAnalyses(MERGE),
    successfulAnalyses().map((item) => ({ ...item, ref: MERGE_REF }))]) {
    const world = fixture();
    world.lists.set(headKey, analyses);
    world.lists.set(mergeKey, successfulAnalyses().map((item) => ({ ...item, ref: MERGE_REF })));
    assert.equal((await world.check()).state, 'pending');
  }
});

test('diagnostics identify the failed API group and status without copying its response', async () => {
  const world = fixture();
  world.lists.set(`/code-scanning/alerts?state=open&ref=${encodeURIComponent(REF)}&tool_name=CodeQL`,
    Object.assign(new Error('private token or raw alert body'), { status: 403 }));
  const result = await world.check();
  assert.equal(result.state, 'pending');
  assert.deepEqual(result.evidence.at(-1), { name: 'CodeQL alerts', state: 'pending', reason: 'api-unreadable', httpStatus: 403 });
  assert.ok(!JSON.stringify(result).includes('private'));
  assert.ok(!JSON.stringify(result).includes('token'));
  assert.ok(result.evidence.every((item) => /^[a-z][a-z-]+$/.test(item.reason)));
});

test('unreadable, missing or malformed CodeQL evidence fails closed without exposing response details', async () => {
  for (const suffix of ['analyses', 'alerts']) {
    for (const value of [new Error('403 Synthetic secret response'), new Error('404 Not found'), null, {}]) {
      const world = fixture();
      const key = [...world.lists.keys()].find((path) => path.startsWith(`/code-scanning/${suffix}?`));
      world.lists.set(key, value);
      const result = await world.check();
      assert.equal(result.state, 'pending', `${suffix}: ${JSON.stringify(value)}`);
      assert.ok(!JSON.stringify(result).includes('Synthetic secret'));
    }
  }
});
