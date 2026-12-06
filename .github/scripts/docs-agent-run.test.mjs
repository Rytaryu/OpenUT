import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';

import { API_ORIGIN, createApi } from './docs-agent-lib.mjs';
import { INLINE_FILE_BYTES, INLINE_TOTAL_BYTES, REQUEST_BYTES, FILE_BYTES, OUTPUT_BYTES,
  WAIT_MS, runAgent, runAgentCli } from './docs-agent-run.mjs';

const KEY = 'synthetic-run-key-355';
const SHA = 'a'.repeat(40);
const CLONE = 'b'.repeat(40);
const REPO = 'Rytaryu/OpenUT';
const OWNER = 'Rytaryu';
const BOT = 'openut-docs[bot]';
const START = Date.parse('2026-12-03T05:00:00.000Z');
const BASE = new Map([
  ['README.md', 'BASE_SOURCE_TAG\n'],
  ['docs/guide/keep.md', 'unchanged\n'],
  ['docs/guide/delete.md', 'removed\n'],
]);
const WORK = new Map([
  ['README.md', '# Revised documentation\n'],
  ['docs/guide/keep.md', 'unchanged\n'],
  ['docs/guide/new.md', 'new guide\n'],
]);
const json = (body, status = 200) => new Response(JSON.stringify(body), { status,
  headers: { 'content-type': 'application/json' } });

// An omitted injection must fail closed, never fall back to a live API.
globalThis.fetch = async () => { throw new Error('unexpected external request'); };

function artifacts(dir, prefix = '') {
  let entries;
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return []; }
  return entries.flatMap((entry) => entry.isDirectory()
    ? artifacts(join(dir, entry.name), `${prefix}${entry.name}/`)
    : [[`${prefix}${entry.name}`, readFileSync(join(dir, entry.name))]]);
}

function fixture(t, options = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'docs-agent-run-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const outDir = join(dir, 'result');
  const summaryPath = join(dir, 'summary.md');
  const kind = options.kind ?? 'issue';
  const number = kind === 'pr' ? 56 : 55;
  const gate = { repo: REPO, selected: { kind, number, baseSha: SHA,
    headBranch: kind === 'pr' ? 'docs/issue-77' : null, attempt: 1 }, remaining: false };
  const baseFiles = options.baseFiles ?? new Map(BASE);
  const work = options.work ?? new Map(WORK);
  const outputs = options.outputs ?? new Map([
    ['pr.md', '## 変更点\nDocumentation updated.\n## 根拠\nExisting behavior.\n'],
    ['report.md', 'Documentation updated.\n'],
    ['clone-head.txt', `${CLONE}\n`],
  ]);
  const state = { now: START, calls: [], ghCalls: [], created: [], polls: 0, deleted: [], cancelled: [], sleeps: [] };
  const target = { number, title: 'Synthetic documentation request',
    body: kind === 'pr' ? 'Closes #77\nSynthetic revision request.' : 'SYNTHETIC-ISSUE-INSTRUCTIONS',
    user: { login: kind === 'pr' ? BOT : OWNER },
    created_at: '2026-12-03T00:00:00.000Z',
    head: { sha: SHA, ref: 'docs/issue-77', repo: { full_name: REPO } },
    base: { ref: 'main', repo: { full_name: REPO } } };
  const ownerIssue = { number: 77, title: 'Linked owner issue', body: 'LINKED-OWNER-ISSUE',
    user: { login: OWNER }, created_at: '2026-12-02T00:00:00.000Z' };
  const comments = options.comments ?? [{ user: { login: OWNER }, body: 'OWNER-COMMENT',
    created_at: '2026-12-03T02:00:00.000Z' }];
  const gh = {
    async get(path) {
      state.ghCalls.push(path);
      const url = new URL(path, 'https://api.github.com');
      if (url.pathname === `/issues/${number}` || url.pathname === `/pulls/${number}`) return { ok: true, status: 200, data: target };
      if (url.pathname === '/issues/77') return { ok: true, status: 200, data: ownerIssue };
      if (url.pathname.startsWith('/contents/')) {
        assert.equal(url.searchParams.get('ref'), SHA, 'PR files must use the pinned head');
        const path = decodeURIComponent(url.pathname.slice('/contents/'.length));
        if (options.prOversizeMetadata && path === 'README.md') return { ok: true, status: 200, data: {
          type: 'file', path, encoding: 'none', content: '', size: INLINE_FILE_BYTES + 1,
        } };
        if (baseFiles.has(path)) return { ok: true, status: 200, data: {
          type: 'file', path, encoding: 'base64', content: Buffer.from(baseFiles.get(path)).toString('base64'),
        } };
        const children = new Map();
        for (const name of baseFiles.keys()) {
          if (!name.startsWith(`${path}/`)) continue;
          const rest = name.slice(path.length + 1);
          const child = rest.split('/')[0];
          children.set(child, { path: `${path}/${child}`, type: rest.includes('/') ? 'dir' : 'file' });
        }
        if (children.size) return { ok: true, status: 200, data: [...children.values()] };
        return { ok: false, status: 404, data: null };
      }
      throw new Error('unexpected GitHub read');
    },
    async list(path) {
      state.ghCalls.push(path);
      assert.equal(path, `/issues/${number}/comments`);
      return comments;
    },
  };
  const defaultListing = [...work].map(([path, value]) => ({ path: `workspace/work/${path}`,
    type: 'FILE', size_bytes: String(options.reportedSize ?? Buffer.byteLength(value)) }));
  const fetchImpl = async (url, init) => {
    const u = new URL(url);
    assert.equal(u.origin, API_ORIGIN);
    assert.equal(init.headers['x-goog-api-key'], KEY);
    state.calls.push({ method: init.method, url: u, headers: init.headers, body: init.body });
    if (init.method === 'POST' && u.pathname === '/v1beta/interactions') {
      const body = JSON.parse(init.body);
      state.created.push(body);
      if (options.createThrows) throw Object.assign(new Error('synthetic request timed out'), { name: 'TimeoutError' });
      if (state.created.length <= (options.connectFailures ?? 0)) throw Object.assign(new Error('synthetic connection refused'), { cause: { code: 'ECONNREFUSED' } });
      const status = options.createStatuses?.[state.created.length - 1] ?? 200;
      if (status !== 200) return json({ error: { message: options.createErrorMessage ?? 'synthetic failure' } }, status);
      const response = json({ id: 'int-synthetic', environment_id: 'env-synthetic', status: 'in_progress' });
      if (options.createBodyFailure) response.text = async () => {
        throw Object.assign(new Error('synthetic failure after headers'), { cause: { code: 'ECONNREFUSED' } });
      };
      return response;
    }
    if (init.method === 'POST' && /interactions\/int-synthetic(?::cancel|\/cancel)$/.test(u.pathname)) {
      state.cancelled.push(u.pathname);
      return json({ status: 'cancelled' });
    }
    if (init.method === 'GET' && u.pathname === '/v1beta/interactions/int-synthetic') {
      state.polls += 1;
      const poll = options.pollResponses?.[state.polls - 1];
      if (poll?.http && poll.http !== 200) return json({ error: { message: 'synthetic polling failure' } }, poll.http);
      const status = poll?.status ?? options.terminal ?? 'completed';
      return json({ id: 'int-synthetic', environment_id: 'env-synthetic', status,
        environment: state.created.at(-1)?.environment,
        usage: { total_tokens: 1234 },
        steps: [{ type: 'model_output', content: [{ type: 'text', text: options.answer ?? 'Finished.' }] }],
        ...(options.responseExtra ?? {}),
      });
    }
    if (init.method === 'DELETE' && u.pathname === '/v1beta/environments/env-synthetic') {
      state.deleted.push('env-synthetic');
      return json({}, options.deleteStatus ?? 200);
    }
    const file = /^\/v1beta\/environments\/env-synthetic\/files\/(.*)$/.exec(u.pathname);
    if (init.method === 'GET' && file) {
      const path = file[1].split('/').map(decodeURIComponent).join('/');
      if (u.searchParams.get('alt') === 'media') {
        if (path.startsWith('workspace/work/')) {
          const rel = path.slice('workspace/work/'.length);
          if (options.downloadFailure === rel) return json({ error: { message: 'synthetic download failure' } }, 503);
          return work.has(rel) ? new Response(work.get(rel)) : new Response('', { status: 404 });
        }
        if (path.startsWith('workspace/out/')) {
          const rel = path.slice('workspace/out/'.length);
          return outputs.has(rel) ? new Response(outputs.get(rel)) : new Response('', { status: 404 });
        }
        throw new Error('unexpected download');
      }
      assert.equal(path, 'workspace/work');
      const token = u.searchParams.get('page_token') ?? '';
      if (options.listPageFailure === token) return json({ error: { message: 'synthetic unavailable page' } }, 503);
      if (options.malformedPage === token) return json([]);
      const index = token === '' ? 0 : Number(token);
      const pages = options.listPages ?? [defaultListing];
      assert.ok(index < pages.length);
      return json({ files: pages[index], ...(index + 1 < pages.length ? { next_page_token: String(index + 1) } : {}) });
    }
    throw new Error('unexpected Gemini route');
  };
  const run = (overrides = {}) => runAgent({ gate, repoDir: dir, outDir, summaryPath, key: KEY,
    gh, api: createApi({ key: KEY, fetchImpl }), now: () => state.now,
    sleep: async (ms) => { state.sleeps.push(ms); state.now += ms; },
    ...(options.loadPinnedBase ? {} : { baseFiles }), ...overrides });
  const content = () => artifacts(outDir).map(([path, value]) => `${path}\n${value.toString('utf8')}`).join('\n');
  return { dir, outDir, summaryPath, gate, state, run, content, outputs, work, baseFiles, gh, fetchImpl };
}

test('the production request pins the base, separates owner text, and puts its key only in API headers', async (t) => {
  const f = fixture(t);
  const result = await f.run();
  assert.equal(result.outcome, 'pr');
  assert.equal(f.state.created.length, 1);
  const request = f.state.created[0];
  assert.equal(request.agent, 'antigravity-preview-09-2026');
  assert.deepEqual(request.agent_config, { type: 'antigravity', model: 'gemini-4-hydrogen', max_total_tokens: 800000 });
  assert.equal(WAIT_MS, 30 * 60_000);
  assert.deepEqual(request.tools, [{ type: 'code_execution' }]);
  assert.equal(request.background, true);
  assert.equal(request.environment.type, 'remote');
  assert.equal(request.environment.network, 'disabled');
  assert.equal(Object.hasOwn(request, 'generation_config'), false);
  assert.equal(JSON.stringify(request).toLowerCase().includes(KEY), false);
  const sources = request.environment.sources;
  const repository = sources.filter((source) => source.type === 'repository');
  assert.equal(repository.length, 1);
  assert.equal(repository[0].source, `https://github.com/${REPO}`);
  assert.equal(repository[0].target, '/workspace/openut');
  for (const [path, value] of BASE) assert.equal(sources.find((source) => source.target === `/workspace/work/${path}`)?.content, value);
  assert.ok(sources.find((source) => source.target === '/workspace/task/start.sh')?.content.includes('rev-parse HEAD'));
  const ownerRequest = sources.find((source) => source.target === '/workspace/task/request.md')?.content;
  assert.match(ownerRequest, /SYNTHETIC-ISSUE-INSTRUCTIONS/);
  assert.equal(request.input.includes('SYNTHETIC-ISSUE-INSTRUCTIONS'), false);
  for (const required of ['AGENTS.md', 'docs/project/roles/docs.md', '/workspace/task/start.sh', '/workspace/task/request.md', '/workspace/out/']) assert.ok(request.input.includes(required));
  assert.equal(result.baseSha, SHA);
  assert.deepEqual(result.changes.map(({ path, status }) => [path, status]).sort(), [
    ['README.md', 'modified'], ['docs/guide/delete.md', 'deleted'], ['docs/guide/new.md', 'added'],
  ]);
  assert.deepEqual(f.state.deleted, ['env-synthetic']);
  assert.ok(artifacts(f.outDir).some(([path]) => path === 'files/README.md'));
  assert.equal(readFileSync(join(f.outDir, 'response.json'), 'utf8').includes('BASE_SOURCE_TAG'), false);
  assert.equal(f.content().toLowerCase().includes(KEY), false);
  assert.equal(readFileSync(f.summaryPath, 'utf8').toLowerCase().includes(KEY), false);
});

test('the runner accepts the actual gate plan without a redundant repository field', async (t) => {
  const f = fixture(t);
  const { repo: omittedRepo, ...gate } = f.gate;
  assert.equal(omittedRepo, REPO);
  assert.equal((await f.run({ gate })).outcome, 'pr');
  const repository = f.state.created[0].environment.sources.find((source) => source.type === 'repository');
  assert.equal(repository.source, `https://github.com/${REPO}`);
});

test('the CLI environment loads the gate and committed main snapshot before producing artifacts', async (t) => {
  const f = fixture(t);
  const hookDir = join(f.dir, 'empty-hooks');
  mkdirSync(hookDir);
  const git = (...args) => execFileSync('git', ['-c', 'user.name=Synthetic runner test',
    '-c', 'user.email=runner-test@example.invalid', '-c', 'init.defaultBranch=main',
    '-c', `core.hooksPath=${hookDir}`, ...args], {
    cwd: f.dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
  git('init', '-q');
  const sourceFiles = new Map([...BASE, ['src/synthetic.rs', 'OUTSIDE-SOURCE-CHECKOUT']]);
  for (const [path, text] of sourceFiles) {
    mkdirSync(dirname(join(f.dir, path)), { recursive: true });
    writeFileSync(join(f.dir, path), text);
  }
  git('add', '--', ...sourceFiles.keys());
  git('commit', '-q', '-m', 'synthetic main snapshot');
  const baseSha = git('rev-parse', 'HEAD');
  writeFileSync(join(f.dir, 'README.md'), 'DIRTY-WORKTREE-SHOULD-NOT-SEND');
  const { repo: unusedRepo, ...gate } = f.gate;
  assert.equal(unusedRepo, REPO);
  gate.selected.baseSha = baseSha;
  const gateFile = join(f.dir, 'gate.json');
  writeFileSync(gateFile, JSON.stringify(gate));
  const ghToken = 'synthetic-readonly-github-token-355';
  const bothApis = async (url, init) => {
    const parsed = new URL(url);
    if (parsed.origin === API_ORIGIN) return f.fetchImpl(url, init);
    assert.equal(parsed.origin, 'https://api.github.com');
    assert.equal(init.method, 'GET');
    const headers = new Headers(init.headers);
    assert.equal(headers.get('authorization'), `Bearer ${ghToken}`);
    assert.equal(headers.has('x-goog-api-key'), false);
    const path = parsed.pathname.replace(`/repos/${REPO}`, '');
    if (path.endsWith('/comments')) return json(await f.gh.list(path));
    const response = await f.gh.get(path);
    return json(response.data, response.status);
  };
  const result = await runAgentCli({ env: { GATE_FILE: gateFile, REPO_DIR: f.dir,
    OUT_DIR: f.outDir, GITHUB_STEP_SUMMARY: f.summaryPath, GEMINI_API_KEY: KEY,
    GITHUB_TOKEN: ghToken, GITHUB_REPOSITORY: REPO }, fetchImpl: bothApis,
    now: () => f.state.now, sleep: async (ms) => { f.state.now += ms; } });
  assert.equal(result.outcome, 'pr');
  assert.equal(result.baseSha, baseSha);
  const sources = f.state.created[0].environment.sources;
  assert.equal(sources.find((source) => source.target === '/workspace/work/README.md').content, BASE.get('README.md'));
  assert.equal(JSON.stringify(sources).includes('DIRTY-WORKTREE-SHOULD-NOT-SEND'), false);
  assert.equal(JSON.stringify(sources).includes('OUTSIDE-SOURCE-CHECKOUT'), false);
  assert.equal(JSON.stringify(f.state.created).includes(ghToken), false);
  assert.equal(JSON.parse(readFileSync(join(f.outDir, 'result.json'), 'utf8')).baseSha, baseSha);
  assert.equal(readFileSync(join(f.outDir, 'files/README.md'), 'utf8'), WORK.get('README.md'));
  assert.match(readFileSync(f.summaryPath, 'utf8'), /pr/);
  assert.deepEqual(f.state.deleted, ['env-synthetic']);
});

test('owner comments through apps are kept, foreign/bot text is absent, and oldest comments yield to the request limit', async (t) => {
  const comments = [
    { user: { login: OWNER }, body: `OLDEST-OWNER-${'a'.repeat(REQUEST_BYTES)}`, created_at: '2026-12-03T01:00:00Z' },
    { user: { login: 'outside-commenter-355' }, body: 'FOREIGN-COMMENT-CONTENT', created_at: '2026-12-03T02:00:00Z' },
    { user: { login: 'github-actions[bot]' }, body: 'ACTIONS-BOT-CONTENT', created_at: '2026-12-03T03:00:00Z' },
    { user: { login: BOT }, body: 'DOCS-BOT-CONTENT', created_at: '2026-12-03T03:30:00Z' },
    { user: { login: OWNER }, body: 'NEWEST-OWNER-APP-COMMENT', performed_via_github_app: { slug: 'synthetic-owner-app' }, created_at: '2026-12-03T04:00:00Z' },
  ];
  const f = fixture(t, { comments });
  await f.run();
  const request = f.state.created[0].environment.sources.find((source) => source.target === '/workspace/task/request.md').content;
  assert.ok(Buffer.byteLength(request) <= REQUEST_BYTES);
  assert.match(request, /NEWEST-OWNER-APP-COMMENT/);
  assert.match(request, /省略|省き|omitt/i);
  for (const forbidden of ['OLDEST-OWNER-', 'outside-commenter-355', 'FOREIGN-COMMENT', 'ACTIONS-BOT-CONTENT', 'DOCS-BOT-CONTENT']) assert.equal(request.includes(forbidden), false, forbidden);
});

test('PR inputs read every scoped base file at the pinned head and keep only newer owner feedback', async (t) => {
  const comments = [
    { user: { login: OWNER }, body: 'OLD-OWNER-FEEDBACK', created_at: '2026-12-03T01:00:00Z' },
    { user: { login: BOT }, body: '<!-- docs-agent:result run=1 outcome=revised -->', created_at: '2026-12-03T02:00:00Z' },
    { user: { login: OWNER }, body: 'CURRENT-OWNER-FEEDBACK', created_at: '2026-12-03T03:00:00Z' },
  ];
  const f = fixture(t, { kind: 'pr', comments, loadPinnedBase: true });
  const result = await f.run();
  assert.equal(result.outcome, 'revised');
  const request = f.state.created[0].environment.sources.find((source) => source.target === '/workspace/task/request.md').content;
  assert.match(request, /LINKED-OWNER-ISSUE/);
  assert.match(request, /CURRENT-OWNER-FEEDBACK/);
  assert.equal(request.includes('OLD-OWNER-FEEDBACK'), false);
  const contents = f.state.ghCalls.filter((path) => path.startsWith('/contents/'));
  assert.ok(contents.length >= BASE.size);
  assert.ok(contents.every((path) => new URL(path, 'https://api.github.com').searchParams.get('ref') === SHA));
});

test('inline per-file and combined size limits stop before creating an interaction', async (t) => {
  for (const baseFiles of [new Map([['README.md', 'a'.repeat(INLINE_FILE_BYTES + 1)]]),
    new Map(Array.from({ length: 3 }, (_, index) => [`docs/guide/input${index}.md`, 'a'.repeat(Math.ceil(INLINE_TOTAL_BYTES / 3))]))]) {
    const f = fixture(t, { baseFiles });
    assert.equal((await f.run()).outcome, 'input_too_large');
    assert.equal(f.state.created.length, 0);
    assert.equal(f.state.deleted.length, 0, 'no sandbox exists before create');
  }
  const pr = fixture(t, { kind: 'pr', loadPinnedBase: true, prOversizeMetadata: true });
  assert.equal((await pr.run()).outcome, 'input_too_large');
  assert.equal(pr.state.created.length, 0, 'oversized PR metadata must be rejected before reading an unavailable body');
});

test('creation quota, server retries and an ambiguous timeout have different retry behavior', async (t) => {
  const quota = fixture(t, { createStatuses: [429] });
  assert.equal((await quota.run()).outcome, 'rate_limited');
  assert.equal(quota.state.created.length, 1);
  const retry = fixture(t, { createStatuses: [503, 503, 200] });
  assert.equal((await retry.run()).outcome, 'pr');
  assert.equal(retry.state.created.length, 3);
  assert.equal(retry.state.sleeps.filter((ms) => ms === 10_000).length, 2);
  const stopped = fixture(t, { createStatuses: [503, 503, 503, 200] });
  assert.equal((await stopped.run()).outcome, 'api_error');
  assert.equal(stopped.state.created.length, 3);
  const timeout = fixture(t, { createThrows: true });
  assert.equal((await timeout.run()).outcome, 'api_error');
  assert.equal(timeout.state.created.length, 1, 'an uncertain create must never be duplicated');
  const connect = fixture(t, { connectFailures: 2 });
  assert.equal((await connect.run()).outcome, 'pr');
  assert.equal(connect.state.created.length, 3, 'a proven pre-connect failure may be retried twice');
  const afterHeaders = fixture(t, { createBodyFailure: true });
  assert.equal((await afterHeaders.run()).outcome, 'api_error');
  assert.equal(afterHeaders.state.created.length, 1, 'a failed response body does not prove that creation failed');
});

test('terminal states skip extraction and every known environment is deleted after failure', async (t) => {
  for (const [terminal, outcome] of [['cancelled', 'cancelled'], ['failed', 'failed'], ['incomplete', 'incomplete'],
    ['requires_action', 'other_status'], ['requires_continuation', 'other_status']]) {
    const f = fixture(t, { terminal });
    assert.equal((await f.run()).outcome, outcome, terminal);
    assert.deepEqual(f.state.deleted, ['env-synthetic']);
    assert.equal(f.state.calls.some((call) => call.url.pathname.includes('/files/')), false);
  }
  const extraction = fixture(t, { downloadFailure: 'README.md' });
  assert.equal((await extraction.run()).outcome, 'api_error');
  assert.deepEqual(extraction.state.deleted, ['env-synthetic']);
});

test('a synthetic clock reaches the thirty minute bound, cancels once and deletes', async (t) => {
  const f = fixture(t, { terminal: 'in_progress', responseExtra: { id: 'unexpected-response-id' } });
  assert.equal((await f.run()).outcome, 'timeout');
  assert.ok(f.state.now - START >= WAIT_MS);
  assert.ok(f.state.now - START <= WAIT_MS + 20_000);
  assert.equal(f.state.cancelled.length, 1);
  assert.deepEqual(f.state.deleted, ['env-synthetic']);
  assert.equal(f.state.calls.some((call) => call.url.pathname.includes('/files/')), false);
});

test('five consecutive poll failures are tolerated, the sixth fails, and a successful poll resets the count', async (t) => {
  const errors = Array.from({ length: 5 }, () => ({ http: 503 }));
  const five = fixture(t, { pollResponses: [...errors, { status: 'completed' }] });
  assert.equal((await five.run()).outcome, 'pr');
  assert.equal(five.state.polls, 6);
  const six = fixture(t, { pollResponses: [...errors, { http: 503 }, { status: 'completed' }] });
  assert.equal((await six.run()).outcome, 'api_error');
  assert.equal(six.state.polls, 6);
  assert.deepEqual(six.state.deleted, ['env-synthetic']);
  const reset = fixture(t, { pollResponses: [...errors, { status: 'in_progress' }, ...errors, { status: 'completed' }] });
  assert.equal((await reset.run()).outcome, 'pr');
  assert.equal(reset.state.polls, 12);
});

test('all listing pages are consumed; a failed later page cannot imply a deletion', async (t) => {
  const entry = (path) => ({ path: `workspace/work/${path}`, type: 'FILE', size_bytes: String(Buffer.byteLength(WORK.get(path))) });
  const pages = [[entry('README.md')], [entry('docs/guide/new.md')], [entry('docs/guide/keep.md')]];
  const good = fixture(t, { listPages: pages });
  assert.equal((await good.run()).outcome, 'pr');
  assert.equal(good.state.calls.filter((call) => call.url.searchParams.get('recursive') === 'true').length, 3);
  const failed = fixture(t, { listPages: pages, listPageFailure: '1' });
  const result = await failed.run();
  assert.equal(result.outcome, 'listing_incomplete');
  assert.equal((result.changes ?? []).some((change) => change.status === 'deleted'), false);
  assert.deepEqual(failed.state.deleted, ['env-synthetic']);
  const malformed = fixture(t, { malformedPage: '' });
  const invalid = await malformed.run();
  assert.equal(invalid.outcome, 'listing_incomplete');
  assert.equal((invalid.changes ?? []).some((change) => change.status === 'deleted'), false);
  assert.equal(malformed.state.calls.some((call) => call.url.searchParams.get('alt') === 'media'), false);
  assert.deepEqual(malformed.state.deleted, ['env-synthetic']);
});

test('out-of-scope listing entries never cause downloads and remain dropped paths only', async (t) => {
  const outside = 'src/OUTSIDE-DO-NOT-GET.rs';
  const f = fixture(t, { listPages: [[
    { path: 'workspace/work/README.md', type: 'FILE', size_bytes: '25' },
    { path: `workspace/work/${outside}`, type: 'FILE', size_bytes: '10' },
    { path: 'workspace/work/docs/guide/../PRIVATE.md', type: 'FILE', size_bytes: '10' },
  ]] });
  const result = await f.run();
  assert.equal(result.outcome, 'pr');
  assert.ok(result.droppedFiles.includes(outside));
  assert.equal(f.state.calls.some((call) => call.url.searchParams.get('alt') === 'media' && call.url.pathname.includes('OUTSIDE-DO-NOT-GET')), false);
  assert.equal(f.state.calls.some((call) => call.url.searchParams.get('alt') === 'media' && call.url.pathname.includes('PRIVATE.md')), false);
});

test('oversize, too many files, invalid UTF-8, NUL and oversize out prose fail output validation', async (t) => {
  const cases = [
    { work: new Map([['README.md', 'a'.repeat(FILE_BYTES + 1)]]) },
    { work: new Map([['README.md', 'a'.repeat(FILE_BYTES + 1)]]), reportedSize: 1 },
    { work: new Map([['README.md', 'a'.repeat(1_100_000)]]), reportedSize: 1 },
    { work: new Map(Array.from({ length: 21 }, (_, index) => [`docs/guide/f${index}.md`, 'text'])) },
    { work: new Map([['README.md', Buffer.from([0xff, 0xfe])]]) },
    { work: new Map([['README.md', 'a\0b']]) },
    { outputs: new Map([['pr.md', 'a'.repeat(OUTPUT_BYTES + 1)]]) },
  ];
  for (const options of cases) {
    const f = fixture(t, options);
    assert.equal((await f.run()).outcome, 'invalid_output');
    assert.deepEqual(f.state.deleted, ['env-synthetic']);
  }
});

test('unchanged issues produce no_change while an unchanged PR with reply is answered', async (t) => {
  const issue = fixture(t, { work: new Map(BASE) });
  assert.equal((await issue.run()).outcome, 'no_change');
  const pr = fixture(t, { kind: 'pr', work: new Map(BASE), outputs: new Map([['reply.md', 'The existing text already covers this.']]) });
  assert.equal((await pr.run()).outcome, 'answered');
  assert.equal(readFileSync(join(pr.outDir, 'out/reply.md'), 'utf8'), 'The existing text already covers this.');
  const noReply = fixture(t, { kind: 'pr', work: new Map(BASE), outputs: new Map() });
  assert.equal((await noReply.run()).outcome, 'no_change');
});

test('secret screening purges every artifact and suppresses secret locations and field names', async (t) => {
  const cases = [
    { work: new Map([['docs/guide/PRIVATE-LOCATION.md', KEY.toUpperCase()]]) },
    { outputs: new Map([['report.md', `AIza${'a'.repeat(35)}`]]) },
    { answer: `ghs_${'a'.repeat(36)}` },
    { responseExtra: { private_sensitive_field: '-----BEGIN RSA PRIVATE KEY-----' } },
    { responseExtra: { steps: [{ type: 'code_execution_call', output: KEY.toUpperCase() }] } },
    { listPages: [[{ path: `workspace/work/src/ghs_${'a'.repeat(36)}.txt`, type: 'FILE', size_bytes: '1' }]] },
    { createStatuses: [400], createErrorMessage: KEY.toUpperCase() },
  ];
  for (const options of cases) {
    const f = fixture(t, options);
    const result = await f.run();
    assert.equal(result.outcome, 'secret');
    assert.deepEqual(Object.keys(result).sort(), ['message', 'outcome']);
    assert.deepEqual(artifacts(f.outDir).map(([path]) => path), ['result.json']);
    const retained = f.content() + readFileSync(f.summaryPath, 'utf8');
    for (const forbidden of [KEY, KEY.toUpperCase(), 'PRIVATE-LOCATION', 'private_sensitive_field', 'PRIVATE KEY', 'AIza', 'ghs_']) assert.equal(retained.includes(forbidden), false, forbidden);
    assert.deepEqual(f.state.deleted, options.createStatuses ? [] : ['env-synthetic']);
  }
});
