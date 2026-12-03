import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { createGithubClient, planGate, runGate } from './docs-agent-gate.mjs';

const REPO = 'Rytaryu/OpenUT';
const BOT = 'openut-docs[bot]';
const OWNER = 'Rytaryu';
const SHA = 'a'.repeat(40);
const HEAD = 'b'.repeat(40);
const NOW = Date.parse('2026-12-03T04:30:00.000Z');
const MINUTE = 60_000;

// A mistaken fallback to a real service must fail before making a request.
globalThis.fetch = async () => { throw new Error('unexpected network access'); };

let commentId = 1;
function comment(body, minutesAgo, login = BOT, extra = {}) {
  const at = new Date(NOW - minutesAgo * MINUTE).toISOString();
  return { id: commentId++, user: { login }, body, created_at: at, updated_at: at, ...extra };
}
const start = (run, attempt, minutesAgo, login = BOT) =>
  comment(`<!-- docs-agent:start run=${run} attempt=${attempt} -->`, minutesAgo, login);
const result = (run, outcome, minutesAgo, login = BOT) =>
  comment(`<!-- docs-agent:result run=${run} outcome=${outcome} -->`, minutesAgo, login);
const handback = (minutesAgo, login = BOT) => comment('<!-- docs-agent:handback -->', minutesAgo, login);
const deferred = (until, minutesAgo = 1, login = BOT) =>
  comment(`<!-- docs-agent:deferred until=${new Date(until).toISOString()} -->`, minutesAgo, login);

function issue(number, login = OWNER, extra = {}) {
  return { number, state: 'open', user: { login }, labels: [{ name: 'role:docs' }],
    title: 'synthetic request', body: 'Document the existing behavior.',
    created_at: new Date(NOW - 7 * 24 * 60 * MINUTE).toISOString(), ...extra };
}
function pr(number, extra = {}) {
  return { ...issue(number, BOT), pull_request: { url: `https://api.github.com/repos/${REPO}/pulls/${number}` },
    head: { ref: `docs/issue-${number}`, sha: HEAD, repo: { full_name: REPO } },
    base: { ref: 'main', repo: { full_name: REPO } }, mergeable: true, draft: false, ...extra };
}

function mockGithub({ targets = [], pulls = [], comments = {}, globalComments = [], paused = 404 } = {}) {
  const calls = [];
  const normalize = (path) => {
    const url = new URL(path, 'https://api.github.com');
    return { path: url.pathname.replace(`/repos/${REPO}`, ''), query: url.searchParams };
  };
  const gh = {
    async get(path) {
      const route = normalize(path);
      calls.push({ method: 'get', ...route });
      if (route.path === '/contents/docs/project/PAUSED') {
        assert.equal(route.query.get('ref'), 'main');
        return { ok: paused >= 200 && paused < 300, status: paused, data: {} };
      }
      const detail = /^\/pulls\/(\d+)$/.exec(route.path);
      if (detail) {
        const data = [...pulls, ...targets].find((target) => target.number === Number(detail[1]) && target.pull_request);
        return { ok: !!data, status: data ? 200 : 404, data: structuredClone(data ?? {}) };
      }
      throw new Error(`unexpected read: ${route.path}`);
    },
    async list(path) {
      const route = normalize(path);
      calls.push({ method: 'list', ...route });
      if (route.path === '/issues') {
        assert.equal(route.query.get('state'), 'open');
        assert.equal(route.query.get('labels'), 'role:docs');
        return structuredClone(targets);
      }
      if (route.path === '/pulls') {
        assert.equal(route.query.get('state'), 'open');
        return structuredClone([...pulls, ...targets.filter((target) => target.pull_request
          && !pulls.some((pull) => pull.number === target.number))]);
      }
      if (route.path === '/issues/comments') {
        assert.equal(route.query.get('since'), new Date(NOW - 24 * 60 * MINUTE).toISOString());
        return structuredClone(globalComments);
      }
      const target = /^\/issues\/(\d+)\/comments$/.exec(route.path);
      if (target) return structuredClone(comments[Number(target[1])] ?? []);
      throw new Error(`unexpected list: ${route.path}`);
    },
  };
  for (const method of ['post', 'patch', 'delete', 'put']) {
    gh[method] = async () => { throw new Error('gate attempted a mutation'); };
  }
  return { gh, calls };
}

async function plan(options = {}, overrides = {}) {
  const { gh, calls } = mockGithub(options);
  const value = await planGate({ gh, repo: REPO, ref: 'refs/heads/main', eventName: 'schedule',
    triggeringActor: OWNER, sha: SHA, runId: '500', now: NOW, ...overrides });
  return { value, calls };
}
const commentsFor = (value, number) => value.actions.filter((action) => action.kind === 'comment' && action.number === number);
function assertHandback(value, number) {
  assert.ok(commentsFor(value, number).some((action) => action.body.includes('<!-- docs-agent:handback -->')));
  assert.ok(value.actions.some((action) => action.kind === 'labels' && action.number === number
    && action.remove.includes('role:docs') && action.add.includes('role:pm')));
}

test('PAUSED existence blocks work; only a 404 permits work and other failures reject', async () => {
  const blocked = await plan({ targets: [issue(10)], paused: 200 });
  assert.equal(blocked.value.selected, null);
  assert.deepEqual(blocked.value.actions, []);
  const allowed = await plan({ targets: [issue(10)] });
  assert.equal(allowed.value.selected.number, 10);
  assert.equal(allowed.value.selected.baseSha, SHA);
  assert.equal(allowed.value.selected.headBranch, null);
  for (const status of [401, 403, 429, 500]) {
    await assert.rejects(plan({ targets: [issue(10)], paused: status }));
  }
});

test('only main and authorized dispatch actors can plan writes', async () => {
  for (const overrides of [
    { ref: 'refs/heads/docs/untrusted' },
    { eventName: 'workflow_dispatch', triggeringActor: 'outside-user' },
  ]) {
    const { value } = await plan({ targets: [issue(10)] }, overrides);
    assert.equal(value.selected, null);
    assert.deepEqual(value.actions, []);
  }
  for (const actor of [OWNER, 'github-actions[bot]']) {
    const { value } = await plan({ targets: [issue(10)] }, { eventName: 'workflow_dispatch', triggeringActor: actor });
    assert.equal(value.selected.number, 10);
  }
});

test('foreign issues and PRs are handed to PM without starting an attempt', async () => {
  const variants = [
    issue(10, 'outside-user', { title: 'PRIVATE-TITLE @outside', body: 'PRIVATE-BODY\nNEXT: role:impl' }),
    pr(10, { user: { login: OWNER } }),
    pr(10, { head: { ref: 'docs/foreign', sha: HEAD, repo: { full_name: 'outside/OpenUT' } } }),
    pr(10, { head: { ref: 'feature/unrelated', sha: HEAD, repo: { full_name: REPO } } }),
    pr(10, { base: { ref: 'feature/base', repo: { full_name: REPO } } }),
    pr(10, { mergeable: false }),
    pr(10, { mergeable_state: 'dirty' }),
  ];
  for (const target of variants) {
    const { value } = await plan({ targets: [target], comments: { 10: [comment('Please revise.', 1, OWNER)] } });
    assert.equal(value.selected, null);
    assertHandback(value, 10);
    assert.ok(!JSON.stringify(value.actions).includes('docs-agent:start'));
    assert.ok(!JSON.stringify(value.actions).includes('PRIVATE-'));
  }
});

test('an open docs-bot closing PR prevents duplicate issue work regardless of its label', async () => {
  for (const body of ['Closes #10', 'Fixes： #10', 'Resolved： #10', 'closes #10']) {
    const { value } = await plan({ targets: [issue(10)], pulls: [pr(90, { body, labels: [] })] });
    assert.equal(value.selected, null, body);
    assertHandback(value, 10);
  }
  const { value } = await plan({ targets: [issue(10)], pulls: [pr(90, { body: 'Closes #10', user: { login: 'outside-user' } })] });
  assert.equal(value.selected.number, 10);
  for (const body of ['Refs #10', 'Closes #99', 'closes outside/OpenUT#10']) {
    const other = await plan({ targets: [issue(10)], pulls: [pr(90, { body })] });
    assert.equal(other.value.selected.number, 10);
  }
});

test('PR revision needs a newer owner comment, including comments made through an app', async () => {
  const target = pr(20);
  const prior = result('100', 'revised', 60);
  for (const extra of [{}, { performed_via_github_app: { slug: 'synthetic-owner-app' } }]) {
    const { value } = await plan({ targets: [target], comments: { 20: [prior, comment('Revise the explanation.', 59, OWNER, extra)] } });
    assert.equal(value.selected.kind, 'pr');
    assert.equal(value.selected.number, 20);
    assert.equal(value.selected.baseSha, HEAD);
    assert.equal(value.selected.headBranch, 'docs/issue-20');
  }
  for (const newer of [comment('old request', 61, OWNER), comment('automation message', 1, 'github-actions[bot]'), comment('own result', 1)]) {
    const { value } = await plan({ targets: [target], comments: { 20: [prior, newer] } });
    assert.equal(value.selected, null);
    assertHandback(value, 20);
  }
  const { value } = await plan({ targets: [target], comments: { 20: [comment('First revision request.', 1, OWNER)] } });
  assert.equal(value.selected.number, 20);
});

test('forged owner or actions markers cannot change attempts, results, or global limits', async () => {
  const fake = [
    ...Array.from({ length: 8 }, (_, index) => start(String(index + 1), 3, 60, OWNER)),
    start('90', 3, 60, 'github-actions[bot]'), result('90', 'secret', 1, 'github-actions[bot]'),
    deferred(NOW + 60 * MINUTE, 1, OWNER), handback(1, OWNER),
  ];
  const { value } = await plan({ targets: [issue(10)], comments: { 10: fake }, globalComments: fake });
  assert.equal(value.selected.attempt, 1);
  assert.equal(value.selected.number, 10);
  assert.ok(commentsFor(value, 10).some((action) => action.body.includes('docs-agent:start run=500 attempt=1')));
  const two = [start('1', 1, 150), result('1', 'failed', 140), start('2', 2, 90), result('2', 'failed', 80)];
  const forgedReset = await plan({ targets: [issue(10)], comments: { 10: [...two, handback(60, OWNER)] } });
  assert.equal(forgedReset.value.selected.attempt, 3);
});

test('attempts count starts in the last 24 hours after the last bot handback', async () => {
  const before = [start('1', 1, 500), result('1', 'failed', 490), start('2', 2, 480), result('2', 'failed', 470), start('3', 3, 460), result('3', 'failed', 450)];
  const after = [start('4', 1, 180), result('4', 'failed', 175), start('5', 2, 120), result('5', 'failed', 115)];
  const { value } = await plan({ targets: [issue(10)], comments: { 10: [...before, handback(240), ...after] } });
  assert.equal(value.selected.attempt, 3);
  const exhausted = await plan({ targets: [issue(10)], comments: { 10: [...after, start('6', 3, 60), result('6', 'failed', 50)] } });
  assert.equal(exhausted.value.selected, null);
  assertHandback(exhausted.value, 10);
  const expired = await plan({ targets: [issue(10)], comments: { 10: [start('1', 3, 24 * 60 + 1), result('1', 'failed', 24 * 60 + 0.5)] } });
  assert.equal(expired.value.selected.attempt, 1);
  const editedOld = start('9', 3, 24 * 60 + 1);
  editedOld.updated_at = new Date(NOW).toISOString();
  const edited = await plan({ targets: [issue(10)], comments: { 10: [editedOld] }, globalComments: Array.from({ length: 6 }, () => ({ ...editedOld })) });
  assert.equal(edited.value.selected.attempt, 1);
  const resetTerminal = await plan({ targets: [issue(10)], comments: { 10: [start('1', 3, 180), result('1', 'secret', 170), handback(160)] } });
  assert.equal(resetTerminal.value.selected.attempt, 1);
});

test('unanswered starts become lost exactly at 90 minutes and still count toward handback', async () => {
  const active = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 89)] } });
  assert.equal(active.value.selected, null);
  assert.deepEqual(active.value.actions, []);
  const stale = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 90)] } });
  assert.equal(stale.value.selected.attempt, 2);
  assert.ok(commentsFor(stale.value, 10).some((action) => action.body.includes('docs-agent:result run=100 outcome=lost')));
  const unrelated = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 90), result('999', 'failed', 60)] } });
  assert.equal(unrelated.value.selected.attempt, 2);
  assert.ok(commentsFor(unrelated.value, 10).some((action) => action.body.includes('docs-agent:result run=100 outcome=lost')));
  const exhausted = await plan({ targets: [issue(10)], comments: { 10: [start('98', 1, 180), result('98', 'failed', 175), start('99', 2, 150), result('99', 'failed', 145), start('100', 3, 90)] } });
  assert.equal(exhausted.value.selected, null);
  assertHandback(exhausted.value, 10);
  assert.ok(commentsFor(exhausted.value, 10).some((action) => action.body.includes('outcome=lost')));
});

test('retry backoff is 30 minutes and terminal PM results do not restart work', async () => {
  for (const outcome of ['cancelled','failed','incomplete','timeout','other_status','api_error','rate_limited','listing_incomplete','invalid_output','job_failed','publish_error','lost']) {
    const blocked = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 60), result('100', outcome, 29)] } });
    assert.equal(blocked.value.selected, null, outcome);
    const ready = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 60), result('100', outcome, 30)] } });
    assert.equal(ready.value.selected.attempt, 2, outcome);
  }
  for (const outcome of ['no_change','input_too_large','secret','partial']) {
    const { value } = await plan({ targets: [issue(10)], comments: { 10: [start('100', 1, 60), result('100', outcome, 50)] } });
    assert.equal(value.selected, null, outcome);
    assertHandback(value, 10);
  }
});

test('six repository starts defer each eligible target once without changing labels', async () => {
  const globalComments = Array.from({ length: 6 }, (_, index) => start(String(100 + index), 1, 100 + index));
  const { value } = await plan({ targets: [issue(10), issue(11)], globalComments });
  assert.equal(value.selected, null);
  assert.equal(value.remaining, false);
  assert.equal(value.actions.length, 2);
  assert.ok(value.actions.every((action) => action.kind === 'comment' && action.body.includes('docs-agent:deferred until=')));
  assert.deepEqual(value.actions.map((action) => action.number).sort((a,b) => a-b), [10,11]);
  const already = await plan({ targets: [issue(10)], globalComments, comments: { 10: [deferred(NOW + MINUTE)] } });
  assert.deepEqual(already.value.actions, []);
  const forged = await plan({ targets: [issue(10)], globalComments, comments: { 10: [deferred(NOW + MINUTE, 1, OWNER)] } });
  assert.equal(forged.value.actions.length, 1);
  const expired = await plan({ targets: [issue(10)], globalComments, comments: { 10: [deferred(NOW - 1)] } });
  assert.equal(expired.value.actions.length, 1);
  const five = await plan({ targets: [issue(10)], globalComments: globalComments.slice(0,5) });
  assert.equal(five.value.selected.number, 10);
});

test('PRs precede issues, each group is numeric, and remaining counts eligible work', async () => {
  const targets = [issue(2),pr(30),issue(1),pr(20)];
  const comments = { 20: [comment('Revise.', 1, OWNER)], 30: [comment('Revise.', 1, OWNER)] };
  const { value } = await plan({ targets, comments });
  assert.equal(value.selected.number, 20);
  assert.equal(value.selected.kind, 'pr');
  assert.equal(value.remaining, true);
  const issues = await plan({ targets: [issue(10),issue(2)] });
  assert.equal(issues.value.selected.number, 2);
  const only = await plan({ targets: [issue(10),issue(11,'outside-user')] });
  assert.equal(only.value.selected.number, 10);
  assert.equal(only.value.remaining, false);
  const closed = await plan({ targets: [issue(1,OWNER,{state:'closed'}),issue(2)] });
  assert.equal(closed.value.selected.number, 2);
});

test('owner requests and global starts beyond the first hundred comments affect decisions', async () => {
  const filler = Array.from({ length: 101 }, () => comment('ordinary comment', 120, 'outside-user'));
  const prPlan = await plan({ targets: [pr(20)], comments: { 20: [...filler, comment('Revise after the first page.',1,OWNER)] } });
  assert.equal(prPlan.value.selected.number,20);
  const global = [...filler,...Array.from({length:6},(_,index) => start(String(index+1),1,60))];
  const limited = await plan({targets:[issue(10)],globalComments:global});
  assert.equal(limited.value.selected,null);
  assert.ok(limited.value.actions.some((action) => action.body.includes('docs-agent:deferred')));
});

test('GitHub read client paginates past 100 records with and without Link headers', async () => {
  for (const links of [false,true]) {
    const requests=[];
    const client=createGithubClient({repo:REPO,token:'synthetic-placeholder',fetchImpl:async(url,options) => {
      const parsed=new URL(url); const page=Number(parsed.searchParams.get('page'));
      requests.push({url:parsed,options});
      assert.equal(options.method ?? 'GET','GET');
      assert.equal(parsed.searchParams.get('per_page'),'100');
      const data=Array.from({length:page<=2?100:3},(_,index) => ({id:(page-1)*100+index}));
      const headers=links && page<3 ? {link:`<https://api.github.com/repos/${REPO}/issues/10/comments?per_page=100&page=${page+1}>; rel="next"`} : {};
      return new Response(JSON.stringify(data),{status:200,headers});
    }});
    const all=await client.list('/issues/10/comments');
    assert.equal(all.length,203);
    assert.equal(all.at(-1).id,202);
    assert.deepEqual(requests.map(({url}) => Number(url.searchParams.get('page'))),[1,2,3]);
  }
});

test('gate persists one complete plan to its local artifact and workflow output', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'docs-gate-output-'));
  try {
    const { gh } = mockGithub({ targets: [issue(10)] });
    const env = { REPO, GITHUB_REF: 'refs/heads/main', GITHUB_EVENT_NAME: 'schedule',
      GITHUB_TRIGGERING_ACTOR: OWNER, GITHUB_SHA: SHA, GITHUB_RUN_ID: '500',
      OUT_DIR: join(dir,'artifact'), GITHUB_OUTPUT: join(dir,'output'), GITHUB_STEP_SUMMARY: join(dir,'summary') };
    const value = await runGate({ gh, env, now: NOW });
    const artifact = JSON.parse(readFileSync(join(env.OUT_DIR,'gate.json'),'utf8'));
    assert.deepEqual(artifact,value);
    assert.equal(value.selected.number,10);
    assert.equal(readFileSync(env.GITHUB_OUTPUT,'utf8'),`gate=${JSON.stringify(value)}\n`);
    assert.equal(existsSync(env.GITHUB_STEP_SUMMARY),false);
  } finally {
    rmSync(dir,{recursive:true,force:true});
  }
});

test('dry run writes only its local summary and read failures leave no artifacts', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'docs-gate-dry-'));
  try {
    const env = { REPO, GITHUB_REF: 'refs/heads/main', GITHUB_EVENT_NAME: 'schedule',
      GITHUB_TRIGGERING_ACTOR: OWNER, GITHUB_SHA: SHA, GITHUB_RUN_ID: '500', DRY_RUN:'true',
      OUT_DIR:join(dir,'artifact'), GITHUB_OUTPUT:join(dir,'output'), GITHUB_STEP_SUMMARY:join(dir,'summary') };
    const { gh } = mockGithub({ targets:[issue(10)] });
    const value = await runGate({ gh,env,now:NOW });
    assert.equal(value.selected.number,10);
    assert.ok(readFileSync(env.GITHUB_STEP_SUMMARY,'utf8').includes('"number":10'));
    assert.equal(existsSync(env.OUT_DIR),false);
    assert.equal(existsSync(env.GITHUB_OUTPUT),false);
    const failed=mockGithub({targets:[issue(10)],paused:500});
    await assert.rejects(runGate({gh:failed.gh,env:{...env,DRY_RUN:'false'},now:NOW}));
    assert.equal(existsSync(env.OUT_DIR),false);
    assert.equal(existsSync(env.GITHUB_OUTPUT),false);
  } finally {
    rmSync(dir,{recursive:true,force:true});
  }
});
