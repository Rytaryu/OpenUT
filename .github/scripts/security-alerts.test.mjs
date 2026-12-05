import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ApiError, BOT, BUCKETS, START, END, TITLE, acknowledged, createClient, initialState,
  managedBody, noticeBody, noticeMarker, parseState, plan, readAlerts, readScan, run, scanHealth, severity } from './security-alerts.mjs';

const W = '2026-12-01T00:00:00.000Z';
const R = '2026-12-01T01:00:00.000Z';
const OLD = '2026-11-30T00:00:00Z';
const NEW = '2026-12-01T00:30:00Z';
const c = (values = {}) => Object.fromEntries(BUCKETS.map((key) => [key, values[key] ?? 0]));
const alert = (level = 'high', created = OLD) => ({ created_at: created, rule: { security_severity_level: level } });
const health = { state: 'ok', at: W, jobs: 1, failed: 0 };
const observed = (items = [], at = R) => ({ ok: true, at, open: items.reduce((result, item) => {
  result[severity(item)]++;
  return result;
}, c()), alerts: items.map((item) => ({ bucket: severity(item), created: item.created_at ?? null })) });
const baseline = (open = {}) => ({ ...initialState(), ack: { at: W, open: c(open) }, lastOk: W,
  scan: { state: 'ok', okAt: W, since: null, notified: null } });
const stateBody = (state) => managedBody(state, observed([]), health) + '\n\n## 判定\nPM text survives.\n';

// The mock keeps real HTTP-shaped requests while containing only invented data.
function github({ state = baseline(), items = [], scan = 'ok', issue = true } = {}) {
  const model = { now: R, items, scan, issue: issue ? { number: 12, state: 'open', user: { login: BOT },
    created_at: OLD, title: TITLE, body: stateBody(state), labels: [{ name: 'maintenance' }, { name: 'security' }, { name: 'role:impl' }] } : null,
  comments: [], requests: [], logs: [], extraIssues: [], beforeRead: null, fail: null };
  const response = (data, status = 200) => new Response(JSON.stringify(data), { status,
    headers: { date: new Date(model.now).toUTCString(), 'content-type': 'application/json' } });
  model.fetchImpl = async (url, options) => {
    const parsed = new URL(url);
    const path = parsed.pathname.replace('/repos/Rytaryu/OpenUT', '') + parsed.search;
    const request = { method: options.method, path, body: options.body ? JSON.parse(options.body) : null };
    model.requests.push(request);
    const error = model.fail?.(request, model);
    if (error === 'network') throw new Error('PRIVATE_ERROR_SENTINEL');
    if (error === 'html') return new Response('PRIVATE_HTML_SENTINEL');
    if (error) return response({ message: 'PRIVATE_RESPONSE_SENTINEL' }, error);
    if (path.startsWith('/code-scanning/alerts?')) {
      const page = Number(parsed.searchParams.get('page'));
      return response(model.items.slice((page - 1) * 100, page * 100));
    }
    if (path.startsWith('/actions/workflows?')) return response({ workflows: model.scan === 'missing' ? []
      : [{ id: 67, path: 'dynamic/github-code-scanning/codeql' }] });
    if (path.startsWith('/actions/workflows/67/runs?')) return response({ workflow_runs: model.scan === 'no_runs' ? []
      : model.runs ?? [{ id: 87654321, created_at: W, conclusion: model.scan === 'failure' ? 'failure' : 'success' }] });
    if (path.startsWith('/actions/runs/87654321/jobs?')) {
      const page = Number(parsed.searchParams.get('page'));
      const jobs = model.jobs ?? [{ conclusion: 'success', name: 'PRIVATE_JOB_NAME' }];
      return response({ jobs: jobs.slice((page - 1) * 100, page * 100) });
    }
    if (path.startsWith('/issues?')) return response([...(model.issue ? [model.issue] : []), ...model.extraIssues]);
    if (request.method === 'POST' && path === '/issues') {
      model.issue = { number: 12, user: { login: BOT }, state: 'open', created_at: model.now,
        ...request.body, labels: request.body.labels.map((name) => ({ name })) };
      return response(model.issue, 201);
    }
    if (path === '/issues/12' && request.method === 'GET') {
      model.beforeRead?.(model);
      return response(model.issue);
    }
    if (path === '/issues/12' && request.method === 'PATCH') {
      model.issue.body = request.body.body;
      return response(model.issue);
    }
    if (path.startsWith('/issues/12/comments?')) {
      const page = Number(parsed.searchParams.get('page'));
      return response(model.comments.slice((page - 1) * 100, page * 100));
    }
    if (path === '/issues/12/comments' && request.method === 'POST') {
      model.comments.push({ user: { login: BOT }, body: request.body.body });
      return response(model.comments.at(-1), 201);
    }
    if (path === '/issues/12/labels' && request.method === 'POST') {
      for (const name of request.body.labels) if (!model.issue.labels.some((label) => label.name === name)) model.issue.labels.push({ name });
      return response(model.issue.labels);
    }
    if (path.startsWith('/issues/12/labels/') && request.method === 'DELETE') {
      const name = decodeURIComponent(path.split('/').at(-1));
      model.issue.labels = model.issue.labels.filter((label) => label.name !== name);
      return new Response(null, { status: 204 });
    }
    throw new Error(`Unhandled synthetic endpoint: ${request.method} ${path}`);
  };
  model.api = createClient({ repo: 'Rytaryu/OpenUT', token: 'SYNTHETIC_TOKEN', fetchImpl: model.fetchImpl });
  model.execute = (options = {}) => run({ api: model.api, paused: async () => false,
    now: model.now, log: (line) => model.logs.push(line), ...options });
  model.state = () => parseState(model.issue.body);
  model.writes = () => model.requests.filter((request) => request.method !== 'GET');
  return model;
}

test('alerts use explicit pages, main/open filters and the first response Date', async () => {
  const g = github({ items: Array.from({ length: 237 }, () => alert()) });
  const result = await readAlerts(g.api, '2026-12-02T00:00:00Z');
  assert.equal(result.open.high, 237);
  assert.equal(result.at, R);
  assert.equal(g.requests.length, 3);
  assert.ok(g.requests.every((request) => request.path.includes('state=open&ref=refs/heads/main&per_page=100')));
  const large = github({ items: Array.from({ length: 1001 }, () => alert()) });
  assert.equal((await readAlerts(large.api, R)).reason, 'too_many');
  assert.equal(large.requests.length, 11);
  const boundary = github({ items: Array.from({ length: 1000 }, () => alert()) });
  assert.equal((await readAlerts(boundary.api, R)).open.high, 1000);
  assert.equal(boundary.requests.length, 11);
  const fallback = await readAlerts(async () => ({ data: [], date: 'invalid' }), R);
  assert.equal(fallback.at, R);
});

for (const failure of [403, 404, 503, 'network', 'html', 'object']) {
  test(`alert read failure ${failure} keeps acknowledgement and fails without a zero count`, async () => {
    const g = github({ state: baseline({ high: 1 }) });
    if (failure === 'object') {
      const original = g.api;
      g.api = (method, path, body) => path.startsWith('/code-scanning/alerts?')
        ? Promise.resolve({ data: {} }) : original(method, path, body);
    } else g.fail = (request) => request.path.startsWith('/code-scanning/alerts?') && failure;
    assert.equal(await g.execute(), 1);
    assert.deepEqual(g.state().ack, baseline({ high: 1 }).ack);
    assert.match(g.issue.body, /main の未解決: 分かりません/);
    assert.doesNotMatch(g.issue.body, /0 件/);
    assert.equal(g.comments.length, 0);
    assert.doesNotMatch(g.logs.join('\n'), /PRIVATE_/);
  });
}

for (const path of ['/issues?', '/issues/12']) {
  test(`unreadable state ${path} causes no writes or duplicate issue`, async () => {
    const g = github();
    g.fail = (request) => request.path.startsWith(path) && 503;
    assert.equal(await g.execute(), 1);
    assert.deepEqual(g.writes(), []);
  });
}

test('new creation at the same count notifies; unchanged and resolved counts only advance baseline', async () => {
  const g = github({ state: baseline({ high: 1, medium: 1 }), items: [alert('high', NEW), alert('medium')] });
  assert.equal(await g.execute(), 0);
  assert.equal(g.comments.length, 1);
  assert.match(g.comments[0].body, /^深刻なアラート（critical・high）が増えました/);
  assert.deepEqual(g.state().ack, { at: R, open: c({ high: 1, medium: 1 }) });
  assert.equal(g.state().pending, null);
  assert.ok(g.issue.labels.some((label) => label.name === 'role:pm'));
  assert.ok(!g.issue.labels.some((label) => label.name === 'role:impl'));
  const writes = g.writes().length;
  await g.execute();
  assert.equal(g.comments.length, 1);
  assert.equal(g.writes().length, writes);
  g.items = [];
  g.now = '2026-12-01T02:00:00Z';
  await g.execute();
  assert.equal(g.state().ack.open.high, 0);
  assert.equal(g.comments.length, 1);
  g.items = [alert()];
  g.now = '2026-12-01T03:00:00Z';
  await g.execute();
  assert.equal(g.comments.length, 2);
  assert.equal(g.state().ack.open.high, 1);
});

for (const items of [[], [alert('low')]]) {
  test(`first successful read creates classified state issue (${items.length} open)`, async () => {
    const g = github({ issue: false, items });
    assert.equal(await g.execute(), 0);
    const creation = g.writes().find((request) => request.path === '/issues');
    assert.deepEqual(creation.body.labels, ['maintenance', 'security']);
    assert.equal(creation.body.title, TITLE);
    assert.equal(g.comments.length, items.length ? 1 : 0);
  });
}

test('invalid, old and extra state data cannot publish unknown data', () => {
  for (const data of ['not json', '{"v":1}', '{"v":2}', JSON.stringify({ ...baseline(), pending: {} })]) {
    assert.deepEqual(parseState(`${START}\n<!-- openut-code-scanning:data ${data} -->\n${END}`), initialState());
  }
  const state = baseline({ low: 1 });
  const parsed = parseState(`${START}\n<!-- openut-code-scanning:data ${JSON.stringify({ ...state, secret: 'PRIVATE_STATE' })} -->\n${END}`);
  assert.deepEqual(parsed, state);
  assert.doesNotMatch(JSON.stringify(parsed), /PRIVATE_STATE/);
});

test('all severity buckets and unreadable creation times are counted conservatively', () => {
  const samples = [...BUCKETS.slice(0, 4).map((level) => alert(level)),
    ...['error', 'warning', 'note'].map((level) => ({ rule: { severity: level } })),
    { rule: { security_severity_level: 'none' } }, { rule: null },
    { rule: { security_severity_level: 'PRIVATE_UNKNOWN', severity: 'PRIVATE_UNKNOWN' } }];
  assert.deepEqual(samples.map(severity), [...BUCKETS.slice(0, 7), 'other', 'other', 'other']);
  assert.equal(severity({ rule: { security_severity_level: 'unknown', severity: 'warning' } }), 'warning');
  const planned = plan(baseline({ high: 1 }), observed([alert('high', null)]), health, R);
  assert.equal(planned.notice.alerts.n.high, 1);
});

test('continuous read failures notify after 26 hours, once, and reset quietly on recovery', async () => {
  const g = github();
  g.fail = (request) => request.path.startsWith('/code-scanning/alerts?') && 503;
  for (const [hours, expected] of [[25, 0], [27, 1], [30, 1]]) {
    g.now = new Date(Date.parse(W) + hours * 3_600_000).toISOString();
    assert.equal(await g.execute(), 1);
    assert.equal(g.comments.length, expected);
  }
  assert.equal(g.state().failNotified, true);
  g.fail = null;
  await g.execute();
  assert.equal(g.comments.length, 1);
  assert.equal(g.state().failSince, null);
  assert.equal(g.state().failNotified, false);
  const first = github({ issue: false });
  first.fail = (request) => request.path.startsWith('/code-scanning/alerts?') && 403;
  assert.equal(await first.execute(), 1);
  assert.equal(first.comments.length, 1);
  assert.equal(first.state().ack, null);
});

test('private alert, run and job details never enter public bodies, markers or logs', async () => {
  const g = github({ items: [{ ...alert('PRIVATE_LEVEL', NEW), number: 98765,
    rule: { id: 'PRIVATE_RULE', name: 'PRIVATE_RULE_NAME', description: 'PRIVATE_RULE_DESC', security_severity_level: 'PRIVATE_LEVEL' },
    most_recent_instance: { location: { path: 'PRIVATE_PATH', start_line: 98765 }, message: { text: 'PRIVATE_MESSAGE' } },
    tool: { name: 'PRIVATE_TOOL' } }] });
  await g.execute();
  const output = [g.issue.body, ...g.comments.map((comment) => comment.body), ...g.logs].join('\n');
  assert.doesNotMatch(output, /PRIVATE_|98765|87654321|SYNTHETIC_TOKEN/);
  assert.match(output, /そのほか 1/);
});

for (const scenario of ['missing', 'no_runs', 'stale', 'failure', 'empty', 'page2_failure']) {
  test(`scan bad: ${scenario}, one notification per episode and live alert counts`, async () => {
    const g = github({ scan: scenario, items: [alert('low')] });
    // Acknowledge the existing alert so only scan health is being tested.
    g.issue.body = stateBody(baseline({ low: 1 }));
    if (scenario === 'stale') g.now = '2026-12-11T00:00:01Z';
    if (scenario === 'empty') g.jobs = [];
    if (scenario === 'page2_failure') g.jobs = [...Array.from({ length: 100 }, () => ({ conclusion: 'success' })), { conclusion: 'failure' }];
    assert.equal(await g.execute(), 0);
    assert.equal(g.state().scan.state, 'bad');
    assert.match(g.issue.body, /main の未解決: 1 件/);
    assert.match(g.issue.body, /0 件でも安全とは言えない/);
    assert.equal(g.comments.length, 1);
    await g.execute();
    assert.equal(g.comments.length, 1);
    if (scenario === 'page2_failure') assert.ok(g.requests.some((request) => request.path.includes('/jobs?filter=latest&per_page=100&page=2')));
  });
}

test('scan health rejects skipped/null jobs and accepts the exact nine-day boundary', () => {
  for (const conclusion of ['skipped', null, 'cancelled']) assert.equal(scanHealth({ created_at: W, conclusion: 'success' }, [{ conclusion }], R).state, 'bad');
  assert.equal(scanHealth({ created_at: W, conclusion: 'success' }, [{ conclusion: 'success' }], '2026-12-10T00:00:00Z').state, 'ok');
});

for (const scenario of ['workflow403', 'unsorted', 'page2_503', 'jobs_limit']) {
  test(`unknown scan ${scenario} delays its notice, then bad and recovery reset correctly`, async () => {
    const g = github();
    if (scenario === 'workflow403') g.fail = (request) => request.path.startsWith('/actions/workflows?') && 403;
    if (scenario === 'unsorted') g.runs = [{ id: 1, created_at: OLD }, { id: 2, created_at: W }];
    if (scenario === 'page2_503') {
      g.jobs = Array.from({ length: 101 }, () => ({ conclusion: 'success' }));
      g.fail = (request) => request.path.includes('/jobs?') && request.path.endsWith('page=2') && 503;
    }
    if (scenario === 'jobs_limit') g.jobs = Array.from({ length: 501 }, () => ({ conclusion: 'success' }));
    g.now = '2026-12-02T01:00:00Z';
    assert.equal(await g.execute(), 1);
    assert.equal(g.state().scan.state, 'unknown');
    assert.equal(g.comments.length, 0);
    g.now = '2026-12-02T03:00:00Z';
    await g.execute();
    await g.execute();
    assert.equal(g.comments.length, 1);
    g.fail = null;
    g.runs = undefined;
    g.jobs = undefined;
    g.scan = 'missing';
    await g.execute();
    assert.equal(g.comments.length, 2);
    g.scan = 'ok';
    await g.execute();
    assert.equal(g.comments.length, 2);
    assert.equal(g.state().scan.since, null);
    assert.equal(g.state().scan.notified, null);
  });
}

test('workflow and job listing paginate; first unknown scan notifies immediately', async () => {
  const paths = [];
  const api = async (_method, path) => {
    paths.push(path);
    if (path.startsWith('/actions/workflows?')) return { data: { workflows: path.endsWith('page=1')
      ? Array.from({ length: 100 }, () => ({ path: 'unrelated' })) : [{ id: 2, path: 'dynamic/github-code-scanning/codeql' }] } };
    if (path.includes('/runs?')) return { data: { workflow_runs: [{ id: 3, created_at: W, conclusion: 'success' }] } };
    return { data: { jobs: [{ conclusion: 'success' }] } };
  };
  assert.equal((await readScan(api, R)).state, 'ok');
  assert.equal(paths.length, 4);
  assert.deepEqual(plan(initialState(), observed(), { state: 'unknown' }, R).notice.scan, ['unknown', R]);
});

test('oldest bot state wins and every update preserves concurrent PM changes outside its markers', async () => {
  const g = github({ items: [alert('high', NEW)] });
  g.extraIssues = [{ ...g.issue, number: 11, user: { login: 'outsider' }, created_at: '2020-01-01T00:00:00Z' },
    { ...g.issue, number: 13, created_at: W }];
  let reads = 0;
  g.beforeRead = (model) => { model.issue.body += `\nPM concurrent ${++reads}\n`; };
  await g.execute();
  assert.equal(g.comments.length, 1);
  assert.match(g.issue.body, /PM text survives/);
  for (let index = 1; index <= 3; index++) assert.match(g.issue.body, new RegExp(`PM concurrent ${index}`));
  assert.match(g.logs.join('\n'), /State issues: 2/);
  assert.ok(g.requests.filter((request) => request.path.startsWith('/issues/')).every((request) => !request.path.startsWith('/issues/13')));
});

test('PAUSED performs zero API calls and dry run performs zero mutations', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'openut-security-paused-'));
  const cwd = process.cwd();
  let calls = 0;
  try {
    await mkdir(join(directory, 'docs/project'), { recursive: true });
    await writeFile(join(directory, 'docs/project/PAUSED'), 'synthetic pause');
    process.chdir(directory);
    assert.equal(await run({ api: async () => { calls++; throw new Error('unexpected call'); }, log: () => {} }), 0);
    assert.equal(calls, 0);
  } finally {
    process.chdir(cwd);
    await rm(directory, { recursive: true, force: true });
  }
  const paused = github({ items: [alert()] });
  assert.equal(await paused.execute({ paused: async () => true }), 0);
  assert.deepEqual(paused.requests, []);
  for (const issue of [true, false]) {
    const dry = github({ issue, items: [alert('high', NEW)] });
    assert.equal(await dry.execute({ dryRun: true }), 0);
    assert.deepEqual(dry.writes(), []);
    assert.match(dry.logs.join('\n'), /Dry run/);
  }
});

test('workflow declares only required permissions, fixed main reads, triggers and no secrets', async () => {
  const workflow = await readFile(new URL('../workflows/security-alerts.yml', import.meta.url), 'utf8');
  // D-233: the periodic summary is retired; the workflow runs only on demand.
  for (const name of ['workflow_dispatch:', 'dry_run:', 'concurrency:', 'cancel-in-progress: false']) assert.ok(workflow.includes(name));
  for (const name of ['schedule:', 'workflow_run:', 'push:']) assert.ok(!workflow.includes(name));
  assert.match(workflow, /ref: \$\{\{ github.event.repository.default_branch \}\}/);
  assert.match(workflow, /node-version: '22'/);
  assert.doesNotMatch(workflow, /secrets\./);
  assert.deepEqual([...workflow.matchAll(/^      ([\w-]+): (read|write)$/gm)].map((match) => match[1]).sort(),
    ['actions', 'contents', 'issues', 'security-events']);
});

function notificationScenario(kind) {
  const g = github({ items: kind === 'alerts' ? [alert('high', NEW)] : [] });
  if (kind === 'fail') {
    g.now = '2026-12-02T03:00:00Z';
    g.alertFailure = true;
  }
  if (kind === 'scan') g.scan = 'missing';
  return g;
}
function isAdvanced(kind, state) {
  return kind === 'alerts' ? state.ack?.open.high === 1 && state.pending === null
    : kind === 'fail' ? state.failNotified : state.scan.notified === 'bad';
}

for (const kind of ['alerts', 'fail', 'scan']) {
  for (const stage of ['comment', 'label', 'final_body']) {
    test(`${kind}: ${stage} failure retries its same notice key without losing acknowledgement`, async () => {
      const g = notificationScenario(kind);
      let injected = false;
      g.fail = (request) => {
        if (g.alertFailure && request.path.startsWith('/code-scanning/alerts?')) return 503;
        const matches = stage === 'comment' ? request.path === '/issues/12/comments' && request.method === 'POST'
          : stage === 'label' ? request.path === '/issues/12/labels' && request.method === 'POST'
            : request.method === 'PATCH' && isAdvanced(kind, parseState(request.body.body));
        if (matches && !injected) { injected = true; return 503; }
        return null;
      };
      assert.equal(await g.execute(), 1);
      assert.equal(injected, true);
      assert.equal(isAdvanced(kind, g.state()), false);
      if (kind === 'alerts') assert.equal(g.state().pending.high, 1);
      await g.execute();
      assert.equal(isAdvanced(kind, g.state()), true);
      assert.equal(g.comments.length, 1);
      await g.execute();
      assert.equal(g.comments.length, 1);
      const mutationPaths = g.writes().map((request) => request.path);
      assert.ok(mutationPaths.indexOf('/issues/12') < mutationPaths.indexOf('/issues/12/comments'));
      if (stage === 'comment') assert.ok(!g.writes().slice(0, 2).some((request) => request.path === '/issues/12/labels'));
    });
  }
}

for (const change of ['increase', 'decrease']) {
  test(`pending survives a ${change} after failed PM label and creates a new key`, async () => {
    const g = github({ state: baseline({ high: 1 }), items: [alert(), alert()] });
    g.fail = (request) => request.path === '/issues/12/labels' && 503;
    await g.execute();
    assert.equal(g.state().pending.high, 1);
    assert.equal(g.state().ack.open.high, 1);
    const firstMarker = g.comments[0].body.match(/<!-- openut-code-scanning:notice .* -->/)[0];
    g.fail = null;
    g.now = '2026-12-01T02:00:00Z';
    g.items = Array.from({ length: change === 'increase' ? 3 : 1 }, () => alert());
    await g.execute();
    assert.equal(g.comments.length, 2);
    assert.ok(!g.comments[1].body.includes(firstMarker));
    assert.equal(g.state().ack.open.high, g.items.length);
    assert.equal(g.state().pending, null);
    if (change === 'decrease') {
      assert.match(g.comments[1].body, /少なくとも 1 件/);
      assert.match(g.comments[1].body, /前の回で知らせ終えられなかった分を含みます/);
    }
    const writes = g.writes().length;
    await g.execute();
    assert.equal(g.comments.length, 2);
    assert.equal(g.writes().length, writes);
  });
}

test('same counts can legitimately notify again after a drop advances the watermark', async () => {
  const g = github({ items: [alert()] });
  await g.execute();
  const first = g.comments[0].body;
  g.items = [];
  g.now = '2026-12-01T02:00:00Z';
  await g.execute();
  g.items = [alert()];
  g.now = '2026-12-01T03:00:00Z';
  await g.execute();
  assert.equal(g.comments.length, 2);
  assert.notEqual(g.comments[1].body, first);
});

test('a resolved count advances baseline after a simultaneous scan notice, so an old reopen is seen', async () => {
  const g = github({ state: baseline({ high: 1 }), scan: 'missing' });
  await g.execute();
  assert.equal(g.comments.length, 1);
  assert.equal(g.state().ack.open.high, 0);
  assert.equal(g.state().ack.at, R);
  g.items = [alert()];
  g.now = '2026-12-01T02:00:00Z';
  await g.execute();
  assert.equal(g.comments.length, 2);
  assert.match(g.comments[1].body, /少なくとも 1 件/);
});

for (const create of [false, true]) {
  test(`failure staging ${create ? 'creation' : 'body'} sends no comment or label`, async () => {
    const g = github({ issue: !create, items: [alert('high', NEW)] });
    g.fail = (request) => (create ? request.path === '/issues' && request.method === 'POST'
      : request.path === '/issues/12' && request.method === 'PATCH') && 503;
    assert.equal(await g.execute(), 1);
    assert.ok(!g.writes().some((request) => request.path.endsWith('/comments') || request.path.endsWith('/labels')));
    if (!create) assert.equal(g.state().pending, null);
  });
}

test('pending is preserved while alerts unreadable, then included on the next good read', async () => {
  const prior = baseline({ high: 1 });
  prior.pending = c({ high: 1 });
  const g = github({ state: prior, items: [alert()] });
  g.fail = (request) => request.path.startsWith('/code-scanning/alerts?') && 503;
  await g.execute();
  assert.deepEqual(g.state().pending, prior.pending);
  assert.deepEqual(g.state().ack, prior.ack);
  assert.equal(g.comments.length, 0);
  g.fail = null;
  await g.execute();
  assert.equal(g.comments.length, 1);
  assert.equal(g.state().pending, null);
});

for (const kind of ['fail', 'scan']) {
  test(`${kind} notice is withdrawn quietly if episode ends before comment succeeds`, async () => {
    const g = notificationScenario(kind);
    g.fail = (request) => g.alertFailure && request.path.startsWith('/code-scanning/alerts?') ? 503
      : request.path === '/issues/12/comments' && request.method === 'POST' ? 503 : null;
    await g.execute();
    assert.equal(g.state().pending, null);
    g.fail = null;
    g.scan = 'ok';
    g.alertFailure = false;
    await g.execute();
    assert.equal(g.comments.length, 0);
    assert.ok(!g.writes().some((request) => request.path === '/issues/12/labels'));
  });
}

test('role removal failure advances delivered notice but returns failure', async () => {
  const g = github({ items: [alert('high', NEW)] });
  g.fail = (request) => request.method === 'DELETE' && 503;
  assert.equal(await g.execute(), 1);
  assert.equal(g.state().ack.open.high, 1);
  assert.equal(g.state().pending, null);
  assert.ok(g.issue.labels.some((label) => label.name === 'role:pm'));
});

test('existing notice markers are accepted only from the bot, with paginated comments', async () => {
  const g = github({ items: [alert('high', NEW)] });
  const planned = plan(baseline(), observed(g.items), health, R);
  const body = noticeBody(planned, observed(g.items));
  g.comments = Array.from({ length: 100 }, () => ({ user: { login: 'outsider' }, body }));
  g.comments.push({ user: { login: BOT }, body });
  await g.execute();
  assert.equal(g.comments.length, 101);
  assert.ok(g.requests.some((request) => request.path.endsWith('/comments?per_page=100&page=2')));
  assert.equal(g.state().pending, null);
  assert.equal(noticeMarker(planned.notice), noticeMarker(planned.notice));
  assert.equal(acknowledged(planned, observed(g.items)).ack.open.high, 1);
});

test('API errors expose only sanitized classification and HTTP status', async () => {
  const api = createClient({ repo: 'Rytaryu/OpenUT', token: 'PRIVATE_TOKEN',
    fetchImpl: async () => new Response('PRIVATE_BODY', { status: 403 }) });
  await assert.rejects(() => api('GET', '/example'), (error) => error instanceof ApiError
    && error.status === 403 && error.reason === 'permission' && !String(error).includes('PRIVATE'));
  assert.throws(() => createClient({ repo: 'bad/../../repo' }), ApiError);
});
