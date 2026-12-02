import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import {
  AGENT,
  API_HOST,
  GITHUB_READ,
  MODEL,
  compareTree,
  createApi,
  describeError,
  isInScope,
  outputText,
  parseCheck,
  parseOptions,
  probeDefinitions,
  rateHeaders,
  redact,
  run,
} from './docs-agent-probe.mjs';

const KEY = 'test-key-0123456789';
const REPO = 'owner/openut';
const SHA = 'abcdef1234567890abcdef1234567890abcdef12';
const GUIDE = '# OpenUT について\n\n非公式のソフトウェアです。\n';

const json = (status, body, headers = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...headers } });
const bytes = (text) => new Response(text, { status: 200 });

function makeRepo() {
  const dir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-'));
  mkdirSync(join(dir, 'docs', 'design'), { recursive: true });
  mkdirSync(join(dir, '.git'));
  writeFileSync(join(dir, 'README.md'), 'readme\n');
  writeFileSync(join(dir, 'docs', 'design', 'a.md'), 'design\n');
  writeFileSync(join(dir, '.git', 'HEAD'), 'ref\n');
  return dir;
}

/**
 * A fake of the API. Every interaction is created in_progress, finishes on the
 * second poll with the status the probe is given, and has an environment that
 * holds the repository with docs/guide/about.md added.
 */
function fakeApi({ statusOf = {}, createStatus = {}, files } = {}) {
  const calls = [];
  const created = [];
  const polls = {};
  const listing = files ?? [
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
    { path: 'workspace/openut/docs/design/a.md', type: 'FILE', size_bytes: '7' },
    { path: 'workspace/openut/docs/guide/about.md', type: 'FILE', size_bytes: String(Buffer.byteLength(GUIDE)) },
    { path: 'workspace/openut/.git/HEAD', type: 'FILE', size_bytes: '99' },
    { path: 'workspace/openut/docs', type: 'DIRECTORY' },
  ];
  const check = (head) =>
    `when=2026-12-02T00:00:00Z\nclone_head=${head}\nclone_files=3\nwrite_workspace=ok\nwrite_repo=ok\n` +
    'reach https://github.com/ 200\nreach https://example.com/ 000\ngit_ls_remote=ok\ncredential_like_env=\n';
  const fetchImpl = async (url, init) => {
    const u = new URL(url);
    calls.push({ method: init.method, url: u, headers: init.headers, body: init.body });
    assert.equal(u.host, API_HOST);
    assert.equal(init.headers['x-goog-api-key'], KEY);
    const path = u.pathname.replace('/v1beta/', '');
    if (init.method === 'POST' && path === 'interactions') {
      const body = JSON.parse(init.body);
      const probe = body.generation_config ? 'thinking' : body.input.includes('about.md') ? 'write' : body.input.includes('check.sh') ? 'offline' : 'budget';
      if (createStatus[probe]) return createStatus[probe]();
      const id = `int-${probe}`;
      created.push(probe);
      polls[id] = 0;
      return json(200, { id, status: 'in_progress', environment_id: `env-${probe}`, created: '2026-12-02T00:00:00Z', updated: '2026-12-02T00:00:00Z' });
    }
    let m = /^interactions\/int-(\w+)$/.exec(path);
    if (init.method === 'GET' && m) {
      const id = `int-${m[1]}`;
      polls[id] += 1;
      if (polls[id] < 2) return json(200, { id, status: 'in_progress' });
      return json(200, {
        id,
        status: statusOf[m[1]] ?? 'completed',
        environment_id: `env-${m[1]}`,
        created: '2026-12-02T00:00:00Z',
        updated: '2026-12-02T00:03:05Z',
        usage: { total_tokens: 1234, total_input_tokens: 1000, total_output_tokens: 200, total_cached_tokens: 500 },
        steps: [
          { type: 'code_execution_call' },
          { type: 'model_output', content: [{ type: 'text', text: `done ${m[1]}` }] },
        ],
      }, { 'x-ratelimit-remaining': '9' });
    }
    m = /^environments\/env-(\w+)\/files\/(.*)$/.exec(path);
    if (init.method === 'GET' && m) {
      const [, probe, file] = m;
      if (u.searchParams.get('recursive') === 'true' && u.searchParams.get('alt') !== 'media') return json(200, { files: listing });
      if (file === 'workspace/probe/result.txt') return bytes(check(probe === 'write' ? SHA : 'none'));
      if (file === 'workspace/out/report.md') return bytes('report\n');
      if (file === 'workspace/openut/README.md') return bytes('readme\n');
      if (file === 'workspace/openut/docs/guide/about.md') return bytes(GUIDE);
      return json(404, { error: { code: 404, message: 'not found' } });
    }
    if (init.method === 'DELETE' && path.startsWith('environments/')) return json(200, {});
    return json(500, { error: { code: 500, message: `unexpected ${init.method} ${path}` } });
  };
  return { fetchImpl, calls, created };
}

async function probeRun(api, env = {}) {
  const repoDir = makeRepo();
  const outDir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-out-'));
  const summaryFile = join(outDir, 'step-summary.md');
  let clock = Date.parse('2026-12-02T00:00:00Z');
  try {
    const result = await run({
      env: { GEMINI_API_KEY: KEY, REPO, REPO_DIR: repoDir, OUT_DIR: outDir, GITHUB_STEP_SUMMARY: summaryFile, GITHUB_SHA: SHA, HAS_DOCS_APP_PRIVATE_KEY: 'true', DOCS_APP_ID: '123', ...env },
      fetchImpl: api.fetchImpl,
      sleep: async (ms) => {
        clock += ms;
      },
      now: () => clock,
      log: () => {},
    });
    const files = readdirSync(outDir, { recursive: true }).map(String);
    const everything = files.filter((f) => !f.endsWith('/') && !['extracted', join('extracted', 'docs'), join('extracted', 'docs', 'guide')].includes(f))
      .map((f) => readFileSync(join(outDir, f), 'utf8')).join('\n');
    return { ...result, outDir, files, everything, stepSummary: readFileSync(summaryFile, 'utf8') };
  } finally {
    rmSync(repoDir, { recursive: true, force: true });
  }
}

test('every request is bounded, has no search tool and carries no credential', () => {
  const defs = probeDefinitions({ repo: REPO, writeMaxTotalTokens: 300000, writeMaxMinutes: 25 });
  for (const [name, def] of Object.entries(defs)) {
    const body = def.body;
    assert.equal(body.agent, AGENT, name);
    assert.equal(body.agent_config.type, 'antigravity');
    assert.equal(body.agent_config.model, MODEL);
    assert.ok(body.agent_config.max_total_tokens > 0, name);
    assert.equal(body.background, true);
    assert.deepEqual(body.tools, [{ type: 'code_execution' }]);
    // No environment variables, and no rule that injects a credential or a header.
    assert.deepEqual(Object.keys(body.environment).filter((k) => !['type', 'sources', 'network'].includes(k)), [], name);
    for (const rule of body.environment.network?.allowlist ?? []) assert.deepEqual(Object.keys(rule), ['domain'], name);
    assert.doesNotMatch(JSON.stringify(body), /Authorization|x-goog-api-key|google_search|url_context/);
  }
  assert.equal(defs.write.body.agent_config.max_total_tokens, 300000);
  assert.deepEqual(defs.write.body.environment.network, { allowlist: GITHUB_READ.map((domain) => ({ domain })) });
  assert.equal(defs.offline.body.environment.network, 'disabled');
  assert.equal(defs.budget.body.environment.network, 'disabled');
  assert.equal(defs.thinking.body.environment.network, 'disabled');
  assert.deepEqual(defs.thinking.body.generation_config, { thinking_level: 'high' });
  assert.equal(defs.write.body.environment.sources[0].source, `https://github.com/${REPO}`);
  assert.ok(defs.write.body.environment.sources[1].content.includes('git ls-remote "https://github.com/owner/openut"'));
});

test('options: one probe or all, and bounded numbers', () => {
  assert.deepEqual(parseOptions({}).probes, ['thinking', 'write', 'offline', 'budget']);
  assert.deepEqual(parseOptions({ PROBES: 'budget' }).probes, ['budget']);
  assert.equal(parseOptions({ WRITE_MAX_TOTAL_TOKENS: '' }).writeMaxTotalTokens, 300000);
  assert.throws(() => parseOptions({ PROBES: 'other' }));
  assert.throws(() => parseOptions({ WRITE_MAX_TOTAL_TOKENS: '0' }));
  assert.throws(() => parseOptions({ WRITE_MAX_MINUTES: '120' }));
  assert.equal(parseOptions({ KEEP_ENVIRONMENTS: 'true' }).keep, true);
});

test('only README.md and docs/guide/ are in scope', () => {
  for (const ok of ['README.md', 'docs/guide/about.md', 'docs/guide/setup/pairing.md']) assert.ok(isInScope(ok), ok);
  for (const no of ['readme.md', 'docs/README.md', 'docs/guide', 'docs/guide/', 'docs/guide/../x.md', 'docs/guide/.hidden', 'src/main.rs', '/README.md']) {
    assert.ok(!isInScope(no), no);
  }
});

test('the tree of the sandbox is compared with the checkout', () => {
  const local = new Map([['README.md', 7], ['src/a.rs', 10], ['src/b.rs', 5], ['docs/guide/old.md', 3]]);
  const entries = [
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
    { path: 'workspace/openut/src/a.rs', type: 'FILE', size_bytes: '11' },
    { path: 'workspace/openut/src/new.rs', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/openut/docs/guide/about.md', type: 'FILE', size_bytes: '40' },
    { path: 'workspace/openut/.git/config', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/other/x', type: 'FILE', size_bytes: '1' },
  ];
  const { inScope, outOfScope } = compareTree(entries, local);
  assert.deepEqual(inScope.map((f) => [f.rel, f.state ?? f.path]), [
    ['README.md', 'workspace/openut/README.md'],
    ['docs/guide/about.md', 'workspace/openut/docs/guide/about.md'],
    ['docs/guide/old.md', '削除'],
  ]);
  assert.deepEqual(outOfScope, [
    { rel: 'src/a.rs', state: '変更（大きさが違う）' },
    { rel: 'src/new.rs', state: '追加' },
    { rel: 'src/b.rs', state: '削除' },
  ]);
  // Paths relative to the listed folder are taken as they are.
  const relative = compareTree([{ path: 'README.md', type: 'FILE', size_bytes: '7' }], new Map([['README.md', 7]]));
  assert.deepEqual(relative.inScope, [{ rel: 'README.md', path: 'workspace/openut/README.md', size: 7 }]);
});

test('answers are read without trusting their shape', () => {
  assert.equal(outputText({ steps: [{ type: 'model_output', content: [{ type: 'text', text: 'a' }] }, { type: 'model_output', content: [{ type: 'text', text: 'b' }, { type: 'image' }] }] }), 'b');
  assert.equal(outputText({}), '');
  assert.equal(outputText(null), '');
  const check = parseCheck('clone_files=12\nreach https://example.com/ 000\nwrite_repo=ok\nnoise\n');
  assert.equal(check.values.clone_files, '12');
  assert.deepEqual(check.reach, [{ url: 'https://example.com/', code: '000' }]);
  const headers = new Headers({ 'Retry-After': '30', 'x-ratelimit-remaining': '1', 'content-type': 'x' });
  assert.deepEqual(rateHeaders(headers), { 'retry-after': '30', 'x-ratelimit-remaining': '1' });
  const error = describeError(429, { error: { code: 429, status: 'RESOURCE_EXHAUSTED', message: 'quota', details: [{ '@type': 'type.googleapis.com/google.rpc.RetryInfo', retryDelay: '30s' }] } });
  assert.match(error, /^429 RESOURCE_EXHAUSTED: quota 詳細: .*retryDelay/);
  assert.equal(describeError(502, null, '<html>\n bad </html>'), 'HTTP 502: <html> bad </html>');
  assert.equal(redact(`a ${KEY} b ${KEY}`, KEY), 'a *** b ***');
});

test('the key is sent to the API host only, also across a redirect', async () => {
  const seen = [];
  const api = createApi({
    key: KEY,
    fetchImpl: async (url, init) => {
      seen.push({ host: new URL(url).host, key: init.headers['x-goog-api-key'], redirect: init.redirect });
      if (new URL(url).host === API_HOST) return new Response(null, { status: 302, headers: { location: 'https://storage.example/file' } });
      return new Response('content', { status: 200 });
    },
  });
  const got = await api.download('env-1', '/workspace/out/report.md');
  assert.equal(got.ok, true);
  assert.equal(got.bytes.toString(), 'content');
  assert.deepEqual(seen, [
    { host: API_HOST, key: KEY, redirect: 'manual' },
    { host: 'storage.example', key: undefined, redirect: 'manual' },
  ]);
});

test('a full run: four probes, only the guide is taken out, nothing leaks the key', async () => {
  const api = fakeApi({
    statusOf: { budget: 'incomplete' },
    createStatus: { thinking: () => json(400, { error: { code: 400, status: 'INVALID_ARGUMENT', message: 'thinking_level is not supported' } }) },
  });
  const { results, summary, stepSummary, outDir, files, everything, ok } = await probeRun(api);
  try {
    assert.equal(ok, true);
    assert.deepEqual(api.created, ['write', 'offline', 'budget']);
    assert.equal(results.thinking.create.http, 400);
    assert.equal(results.write.status, 'completed');
    assert.equal(results.budget.status, 'incomplete');
    // Only the new guide was taken out; README.md is unchanged and docs/design is out of scope.
    assert.deepEqual(results.write.files.extracted.map((f) => [f.rel, f.state]), [['docs/guide/about.md', '追加']]);
    assert.deepEqual(results.write.files.outOfScope, []);
    assert.equal(readFileSync(join(outDir, 'extracted', 'docs', 'guide', 'about.md'), 'utf8'), GUIDE);
    assert.ok(files.includes('write.json') && files.includes('summary.md'));
    // Every sandbox is deleted at the end.
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), [
      '/v1beta/environments/env-write',
      '/v1beta/environments/env-offline',
      '/v1beta/environments/env-budget',
    ]);
    // The key goes in a header only.
    for (const call of api.calls) {
      assert.ok(!call.url.toString().includes(KEY));
      assert.ok(!(call.body ?? '').includes(KEY));
    }
    assert.ok(!everything.includes(KEY));
    assert.equal(stepSummary, summary);
    assert.match(summary, /\| 1 \| 無料のキーで Hydrogen のエージェントが動くか \| はい（write: completed/);
    assert.match(summary, /\| 2 \| .* \| はい、断られた（400 INVALID_ARGUMENT: thinking_level is not supported）/);
    assert.match(summary, /GitHub の読み取りだけ: 写せた（3 個、HEAD abcdef1）。書けた。届いた先: github\.com 200、example\.com つながらない/);
    assert.match(summary, /\| 4 \| .* \| 取り出したもの: docs\/guide\/about\.md（追加、\d+ バイト）。範囲の外の変更（大きさで比べた。取り出さない）: なし \|/);
    assert.match(summary, /上限 5000 で止まるか: はい（状態 incomplete、合計 1234）/);
    assert.match(summary, /\| 6 \| .* \| 当たらなかった。上限の情報のヘッダー: write\/get: \{"x-ratelimit-remaining":"9"\}/);
    assert.match(summary, /`DOCS_APP_PRIVATE_KEY` あり、`DOCS_APP_ID` あり（数字）/);
    assert.match(summary, /# OpenUT について/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('after a 429 on creating, the remaining probes are not called', async () => {
  const api = fakeApi({
    createStatus: { write: () => json(429, { error: { code: 429, status: 'RESOURCE_EXHAUSTED', message: 'Quota exceeded' } }, { 'retry-after': '60' }) },
  });
  const { results, summary, outDir } = await probeRun(api, { PROBES: 'all' });
  try {
    assert.equal(results.thinking.status, 'completed');
    assert.equal(results.write.create.http, 429);
    assert.deepEqual(api.created, ['thinking']);
    assert.match(results.offline.skipped, /回数の上限/);
    assert.match(results.budget.skipped, /回数の上限/);
    assert.match(summary, /\| 2 \| .* \| いいえ、受け付けられた（状態 completed）/);
    assert.match(summary, /当たった: write の作成: 429 RESOURCE_EXHAUSTED: Quota exceeded/);
    assert.match(summary, /write\/create: \{"retry-after":"60"\}/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a changed file out of scope is reported and not taken out; a slow run is cancelled', async () => {
  const api = fakeApi({
    files: [
      { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
      { path: 'workspace/openut/docs/design/a.md', type: 'FILE', size_bytes: '8' },
    ],
  });
  const slow = {
    ...api,
    fetchImpl: async (url, init) => {
      const u = new URL(url);
      if (init.method === 'GET' && u.pathname.endsWith('/interactions/int-write')) {
        return json(200, { id: 'int-write', status: 'in_progress', environment_id: 'env-write' });
      }
      if (init.method === 'POST' && /int-write(:|\/)cancel$/.test(u.pathname)) return json(200, {});
      return api.fetchImpl(url, init);
    },
  };
  const { results, summary, outDir } = await probeRun(slow, { PROBES: 'write', WRITE_MAX_MINUTES: '1' });
  try {
    assert.equal(results.write.timedOut, true);
    assert.equal(results.write.cancel, 'ok');
    assert.deepEqual(results.write.files.extracted, []);
    assert.deepEqual(results.write.files.outOfScope, [{ rel: 'docs/design/a.md', state: '変更（大きさが違う）' }]);
    assert.match(summary, /範囲の外の変更（大きさで比べた。取り出さない）: docs\/design\/a\.md（変更（大きさが違う））/);
    assert.match(summary, /待ち切れずに取り消した/);
    assert.ok(!readdirSync(outDir).includes('extracted'));
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('without the key nothing is called and the run fails', async () => {
  const api = fakeApi();
  const { results, summary, ok, outDir } = await probeRun(api, { GEMINI_API_KEY: '' });
  try {
    assert.equal(ok, false);
    assert.equal(api.calls.length, 0);
    assert.match(results.write.skipped, /GEMINI_API_KEY がない/);
    assert.match(summary, /`GEMINI_API_KEY` なし/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});
