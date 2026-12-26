import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';
import { notifyMainCheck, waitForMainCheck } from './main-check-followup.mjs';
import { readMainHealth } from './main-health.mjs';
import { createClient } from './handoff.mjs';

const REPO = 'owner/example';
const SHA = 'a'.repeat(40);
const NEXT = 'b'.repeat(40);
const source = (extra = {}) => ({
  id: 101,
  run_attempt: 1,
  path: '.github/workflows/ci.yml',
  head_branch: 'main',
  head_sha: SHA,
  event: 'workflow_dispatch',
  status: 'in_progress',
  conclusion: null,
  repository: { full_name: REPO },
  head_repository: { full_name: REPO },
  ...extra,
});
const input = (extra = {}) => ({ repo: REPO, runId: '101', runAttempt: '1', sha: SHA, ...extra });
const notification = (extra = {}) => input({ eventName: 'workflow_dispatch', ref: 'refs/heads/main', ...extra });

test('the actual notifier CLI finishes its imports and dispatches with a completely synthetic fetch', () => {
  const directory = mkdtempSync(join(tmpdir(), 'main-check-followup-cli-'));
  const preload = join(directory, 'fake github.mjs');
  const recorded = join(directory, 'calls.json');
  const syntheticToken = 'synthetic-followup-test-token';
  try {
    // Importing only the helpers does not exercise an executable's top-level
    // await. A separate Node process catches the former unsettled import cycle.
    writeFileSync(preload, `
import { writeFileSync } from 'node:fs';
const calls = [];
const recorded = ${JSON.stringify(recorded)};
writeFileSync(recorded, JSON.stringify(calls));
globalThis.fetch = async (url, options = {}) => {
  if (options.headers?.authorization !== ${JSON.stringify(`Bearer ${syntheticToken}`)}) {
    throw new Error('Invalid synthetic credential');
  }
  const method = options.method ?? 'GET';
  const body = options.body ? JSON.parse(options.body) : null;
  calls.push({ method, url: String(url), body });
  writeFileSync(recorded, JSON.stringify(calls));
  let data;
  let status = 200;
  if (method === 'GET' && url === 'https://api.github.com/repos/${REPO}/actions/runs/101') {
    data = ${JSON.stringify(source())};
  } else if (method === 'GET' && url === 'https://api.github.com/repos/${REPO}/commits/main') {
    data = { sha: '${SHA}' };
  } else if (method === 'POST' && url === 'https://api.github.com/repos/${REPO}/actions/workflows/handoff.yml/dispatches') {
    status = 204;
  } else {
    // No branch of this preload falls back to a real network request.
    throw new Error('Unexpected synthetic request');
  }
  return { ok: true, status, text: async () => status === 204 ? '' : JSON.stringify(data) };
};
`);
    const cli = fileURLToPath(new URL('./notify-main-check.mjs', import.meta.url));
    const result = spawnSync(process.execPath, ['--import', pathToFileURL(preload).href, cli], {
      encoding: 'utf8', timeout: 10_000,
      env: { ...process.env, NODE_OPTIONS: '', GITHUB_TOKEN: syntheticToken, REPO,
        GITHUB_RUN_ID: '101', GITHUB_RUN_ATTEMPT: '1', GITHUB_SHA: SHA,
        GITHUB_EVENT_NAME: 'workflow_dispatch', GITHUB_REF: 'refs/heads/main' },
    });
    assert.equal(result.error, undefined, 'the CLI must finish before its timeout');
    assert.equal(result.signal, null);
    assert.equal(result.status, 0, result.stderr);
    assert.ok(!`${result.stdout}${result.stderr}`.includes(syntheticToken));
    assert.match(result.stdout, /Main-check follow-up dispatched: run 101 attempt 1/);
    assert.deepEqual(JSON.parse(readFileSync(recorded, 'utf8')), [
      { method: 'GET', url: `https://api.github.com/repos/${REPO}/actions/runs/101`, body: null },
      { method: 'GET', url: `https://api.github.com/repos/${REPO}/commits/main`, body: null },
      { method: 'POST', url: `https://api.github.com/repos/${REPO}/actions/workflows/handoff.yml/dispatches`,
        body: { ref: 'main', inputs: { source_run_id: '101', source_run_attempt: '1', source_sha: SHA } } },
    ]);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

function world({ run = source(), tip = SHA, respond } = {}) {
  const calls = [];
  const delays = [];
  const logs = [];
  let runReads = 0;
  let tipReads = 0;
  const gh = {
    async must(method, path, body) {
      const call = { method, path, body };
      calls.push(call);
      if (respond) {
        const result = await respond(call, calls);
        if (result !== undefined) return result;
      }
      if (method === 'GET' && /^\/actions\/runs\/\d+$/.test(path)) {
        runReads++;
        return typeof run === 'function' ? run(runReads) : structuredClone(run);
      }
      if (method === 'GET' && path === '/commits/main') {
        tipReads++;
        return { sha: typeof tip === 'function' ? tip(tipReads) : tip };
      }
      if (method === 'POST' && path === '/actions/workflows/handoff.yml/dispatches') return null;
      throw new Error(`Unexpected fake request: ${method} ${path}`);
    },
  };
  return {
    gh, calls, delays, logs,
    options: { gh, sleep: async (ms) => delays.push(ms), log: (line) => logs.push(line) },
    writes: () => calls.filter((call) => call.method !== 'GET'),
    reads: () => ({ run: runReads, tip: tipReads }),
  };
}

for (const workflow of ['ci.yml', 'build.yml']) {
  for (const event of ['push', 'schedule', 'workflow_dispatch']) {
    test(`${workflow} on main explicitly dispatches handoff from ${event}`, async () => {
      const w = world({ run: source({ path: `.github/workflows/${workflow}`, event }) });
      assert.equal(await notifyMainCheck({ ...notification({ eventName: event }), ...w.options }), true);
      assert.deepEqual(w.writes(), [{
        method: 'POST', path: '/actions/workflows/handoff.yml/dispatches',
        body: { ref: 'main', inputs: { source_run_id: '101', source_run_attempt: '1', source_sha: SHA } },
      }]);
      assert.equal(w.delays.length, 0, 'healthy notification does not add a fixed delay');
    });
  }
}

test('PR and non-main executions never dispatch a privileged follow-up', async () => {
  for (const extra of [{ eventName: 'pull_request' }, { eventName: 'pull_request_target' },
    { ref: 'refs/pull/12/merge' }, { ref: 'refs/heads/feature' }]) {
    const w = world();
    assert.equal(await notifyMainCheck({ ...notification(extra), ...w.options }), false);
    assert.equal(w.writes().length, 0);
  }
});

test('the dispatcher verifies the source run rather than trusting its environment', async () => {
  const invalid = [
    { id: 102 }, { run_attempt: 2 }, { head_branch: 'feature' }, { head_sha: NEXT },
    { event: 'pull_request' }, { event: 'workflow_run' },
    { path: '.github/workflows/handoff.yml' }, { path: '.github/workflows/ci.yml@refs/heads/feature' },
    { repository: { full_name: 'attacker/example' } },
    { head_repository: { full_name: 'attacker/example' } },
    { repository: null }, { head_repository: null },
  ];
  for (const extra of invalid) {
    const w = world({ run: source(extra) });
    assert.equal(await notifyMainCheck({ ...notification(), ...w.options }), false, JSON.stringify(extra));
    assert.equal(w.writes().length, 0);
  }
});

test('stale main notifications neither dispatch nor poll', async () => {
  const w = world({ tip: NEXT });
  assert.equal(await notifyMainCheck({ ...notification(), ...w.options }), false);
  assert.equal(w.writes().length, 0);
  assert.equal(w.delays.length, 0);
  const followup = world({ tip: NEXT });
  assert.equal(await waitForMainCheck({ ...input(), ...followup.options }), false);
  assert.equal(followup.writes().length, 0);
  assert.equal(followup.delays.length, 0);
});

test('normal full sweeps need no source run', async () => {
  const w = world();
  assert.equal(await waitForMainCheck({ repo: REPO, ...w.options }), true);
  assert.deepEqual(w.calls, []);
});

test('a follow-up waits for the source workflow itself to finish', async () => {
  const states = ['queued', 'in_progress', 'completed'];
  const w = world({ run: (read) => source({ status: states[Math.min(read - 1, 2)],
    conclusion: read >= 3 ? 'success' : null }) });
  assert.equal(await waitForMainCheck({ ...input(), ...w.options }), true);
  assert.equal(w.reads().run, 3);
  assert.equal(w.delays.length, 2);
  assert.ok(w.delays.every((ms) => ms > 0 && ms <= 10_000));
  assert.deepEqual(w.writes(), [], 'waiting never dispatches another run');
});

test('source completion cannot authorize merging when the other required workflow is still pending', async () => {
  for (const first of ['ci.yml', 'build.yml']) {
    const completed = source({ status: 'completed', conclusion: 'success', path: `.github/workflows/${first}` });
    const w = world({ run: completed });
    assert.equal(await waitForMainCheck({ ...input(), ...w.options }), true);
    const checks = { 'ci.yml': source({ status: first === 'ci.yml' ? 'completed' : 'in_progress',
      conclusion: first === 'ci.yml' ? 'success' : null }),
    'build.yml': source({ id: 102, path: '.github/workflows/build.yml',
      status: first === 'build.yml' ? 'completed' : 'in_progress',
      conclusion: first === 'build.yml' ? 'success' : null }) };
    w.gh.list = async (path) => [checks[path.includes('ci.yml') ? 'ci.yml' : 'build.yml']];
    assert.equal((await readMainHealth(w.gh, { main: 'main' })).state, 'pending');
    for (const run of Object.values(checks)) { run.status = 'completed'; run.conclusion = 'success'; }
    assert.equal((await readMainHealth(w.gh, { main: 'main' })).state, 'success');
  }
});

test('failure and cancellation still reach the existing health gate without becoming success', async () => {
  for (const conclusion of ['failure', 'cancelled', 'timed_out', 'skipped']) {
    const w = world({ run: source({ status: 'completed', conclusion }) });
    assert.equal(await waitForMainCheck({ ...input(), ...w.options }), true, conclusion);
    w.gh.list = async (path) => [source({ id: path.includes('ci.yml') ? 101 : 102,
      status: 'completed', conclusion: path.includes('ci.yml') ? conclusion : 'success' })];
    assert.notEqual((await readMainHealth(w.gh, { main: 'main' })).state, 'success', conclusion);
    assert.deepEqual(w.writes(), []);
  }
});

test('duplicate and out-of-order notifications remain bounded and do not mutate any PR', async () => {
  for (const order of [[101, 102, 101, 102], [102, 101, 102, 101]]) {
    const w = world({ run: source({ status: 'completed', conclusion: 'success' }),
      respond: ({ method, path }) => method === 'GET' && path.startsWith('/actions/runs/')
        ? source({ id: Number(path.split('/').at(-1)), status: 'completed', conclusion: 'success' }) : undefined });
    for (const id of order) assert.equal(await waitForMainCheck({ ...input({ runId: String(id) }), ...w.options }), true);
    assert.deepEqual(w.writes(), []);
    assert.equal(w.delays.length, 0);
  }
});

test('a changed tip or a newer rerun during the wait makes the source obsolete', async () => {
  for (const options of [
    { tip: (read) => read > 1 ? NEXT : SHA },
    { run: (read) => source({ run_attempt: read > 1 ? 2 : 1 }) },
  ]) {
    const w = world(options);
    assert.equal(await waitForMainCheck({ ...input(), ...w.options }), false);
    assert.ok(w.delays.length <= 1);
    assert.deepEqual(w.writes(), []);
  }
});

test('untrusted source identities are rejected before waiting', async () => {
  for (const extra of [{ id: 102 }, { run_attempt: 2 }, { head_sha: NEXT }, { head_branch: 'feature' },
    { event: 'pull_request' }, { path: '.github/workflows/unrelated.yml' },
    { repository: { full_name: 'attacker/example' } }, { head_repository: { full_name: 'attacker/example' } }]) {
    const w = world({ run: source(extra) });
    assert.equal(await waitForMainCheck({ ...input(), ...w.options }), false);
    assert.equal(w.delays.length, 0);
    assert.equal(w.writes().length, 0);
  }
});

test('malformed or partial source inputs cannot become an ordinary sweep', async () => {
  for (const extra of [{ runId: '' }, { runAttempt: '' }, { sha: '' }, { runId: '0' },
    { runId: '-1' }, { runId: '101;echo bad' }, { runId: '9007199254740992' },
    { runAttempt: '0' }, { runAttempt: '1.5' }, { sha: 'a'.repeat(7) }, { sha: 'G'.repeat(40) }]) {
    const w = world();
    await assert.rejects(waitForMainCheck({ ...input(extra), ...w.options }));
    assert.equal(w.writes().length, 0);
  }
});

test('the completion wait has a finite deadline and never dispatches itself', async () => {
  const w = world();
  await assert.rejects(waitForMainCheck({ ...input(), ...w.options }));
  assert.ok(w.reads().run >= 2 && w.reads().run <= 30);
  assert.ok(w.delays.reduce((sum, ms) => sum + ms, 0) <= 90_000);
  assert.deepEqual(w.writes(), []);
});

test('API time counts toward the absolute completion deadline', async () => {
  let elapsed = 0;
  const w = world({ respond: ({ method, path }) => {
    if (method === 'GET' && path.startsWith('/actions/runs/')) elapsed += 45_000;
  } });
  await assert.rejects(waitForMainCheck({ ...input(), ...w.options,
    now: () => elapsed,
    sleep: async (ms) => { elapsed += ms; w.delays.push(ms); },
  }), /timed out/i);
  assert.ok(w.reads().run <= 2, 'slow API calls cannot restart the entire polling budget');
  assert.ok(w.delays.length <= 1);
  assert.deepEqual(w.writes(), []);
});

test('a source completing after the deadline cannot make an expired wait succeed', async () => {
  let elapsed = 0;
  const w = world({ run: (read) => source({ status: read === 1 ? 'in_progress' : 'completed',
    conclusion: read === 1 ? null : 'success' }),
  respond: ({ method, path }) => {
    if (method === 'GET' && path.startsWith('/actions/runs/')) elapsed += 60_000;
  } });
  await assert.rejects(waitForMainCheck({ ...input(), ...w.options,
    now: () => elapsed,
    sleep: async (ms) => { elapsed += ms; w.delays.push(ms); },
  }), /timed out/i);
  assert.ok(w.reads().run <= 2);
  assert.deepEqual(w.writes(), []);
});

test('temporary read failures retry within a finite budget and do not expose response bodies', async () => {
  let failures = 0;
  const w = world({ run: source({ status: 'completed', conclusion: 'success' }),
    respond: ({ path }) => {
      if (path === '/actions/runs/101' && failures++ < 2) {
        throw Object.assign(new Error('synthetic-private-response'), { status: 503 });
      }
    } });
  assert.equal(await waitForMainCheck({ ...input(), ...w.options }), true);
  assert.equal(failures, 3);
  assert.ok(w.delays.length <= 2);
  assert.ok(!w.logs.join('\n').includes('synthetic-private-response'));
});

test('temporary dispatch failures retry but cannot create an unbounded dispatch chain', async () => {
  let failures = 0;
  const w = world({ respond: ({ method }) => {
    if (method === 'POST' && failures++ < 2) throw Object.assign(new Error('synthetic-private-response'), { status: 502 });
  } });
  assert.equal(await notifyMainCheck({ ...notification(), ...w.options }), true);
  assert.equal(w.writes().length, 3);
  assert.ok(w.writes().every(({ path }) => path === '/actions/workflows/handoff.yml/dispatches'));
  assert.ok(!w.logs.join('\n').includes('synthetic-private-response'));
});

for (const method of ['GET', 'POST']) {
  for (const status of [403, 503]) {
    test(`${method} HTTP ${status} fails closed with bounded sanitized diagnostics`, async () => {
      const w = world({ respond: (call) => {
        if (call.method === method) throw Object.assign(new Error('synthetic-private-response'), { status });
      } });
      let error;
      try { await notifyMainCheck({ ...notification(), ...w.options }); } catch (caught) { error = caught; }
      assert.ok(error, 'an unreadable API or rejected dispatch must not be accepted');
      assert.ok(!String(error).includes('synthetic-private-response'));
      assert.ok(!w.logs.join('\n').includes('synthetic-private-response'));
      assert.ok(w.calls.filter((call) => call.method === method).length <= 3);
      if (method === 'GET') assert.equal(w.writes().length, 0);
    });
  }
}

test('a quota signal survives preflight and notifier retry boundaries without another request or sleep', async () => {
  for (const operation of ['wait', 'notify-read', 'notify-write']) {
    const calls = [];
    const sleeps = [];
    const logs = [];
    const gh = createClient({ repo: REPO, token: 'synthetic-followup',
      sleep: async (ms) => sleeps.push(ms), fetchImpl: async (url, options) => {
        calls.push({ method: options.method, path: new URL(url).pathname });
        if (operation !== 'notify-write' || options.method === 'POST') {
          return new Response('<html>synthetic-private-response</html>', {
            status: 403, headers: { 'x-ratelimit-remaining': '0' },
          });
        }
        return new Response(JSON.stringify(url.endsWith('/commits/main') ? { sha: SHA }
          : source({ status: 'completed', conclusion: 'success' })));
      } });
    const options = { gh, sleep: async (ms) => sleeps.push(ms), log: (line) => logs.push(line) };
    await assert.rejects(operation === 'wait' ? waitForMainCheck({ ...input(), ...options })
      : notifyMainCheck({ ...notification(), ...options }), (error) => error === gh.rateLimit());
    assert.equal(calls.length, operation === 'notify-write' ? 3 : 1, operation);
    assert.deepEqual(sleeps, [], operation);
    assert.ok(!logs.join('\n').includes('synthetic-private-response'));
  }
});
