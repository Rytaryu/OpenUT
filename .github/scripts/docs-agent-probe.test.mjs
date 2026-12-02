import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative } from 'node:path';
import test from 'node:test';
import {
  AGENT,
  API_HOST,
  CHECK_SCRIPT,
  CLEANUP_MINUTES,
  ENV_MACS,
  LIST_PAGE_SIZE,
  MODEL,
  README_DEFAULTS,
  REQUEST_TIMEOUT_MS,
  RUN_MAX_MINUTES,
  WORST_CASE_MINUTES,
  applyCheck,
  badEntry,
  checkScript,
  compareEnvMacs,
  compareTree,
  createApi,
  describeError,
  diffStat,
  hmacHex,
  isInScope,
  listAll,
  outputText,
  parseCheck,
  parseOptions,
  parseStatus,
  probeDefinitions,
  rateHeaders,
  redact,
  resolveBase,
  run,
  secretSet,
  unsafeTarget,
} from './docs-agent-probe.mjs';

const KEY = 'test-key-0123456789';
const NONCE = 'ab'.repeat(32);
const REPO = 'owner/openut';
const OLD_README = 'readme\n';
const NEW_README = '# OpenUT\n\n非公式のソフトウェアです。\n';
const BASE_FILES = { 'README.md': OLD_README, 'docs/design/a.md': 'design\n', 'src/main.rs': 'fn main() {}\n' };

const json = (status, body, headers = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...headers } });
const bytes = (text) => new Response(text, { status: 200 });

const git = (dir, ...args) =>
  execFileSync('git', ['-c', 'user.name=probe-test', '-c', 'user.email=probe-test@example.invalid', '-c', 'init.defaultBranch=main', ...args], {
    cwd: dir,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();

/** A git repository with one commit of `files`; links are symbolic links. */
function makeRepo(files = BASE_FILES, links = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-'));
  git(dir, 'init', '-q');
  for (const [rel, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, rel)), { recursive: true });
    writeFileSync(join(dir, rel), text);
  }
  for (const [rel, target] of Object.entries(links)) symlinkSync(target, join(dir, rel));
  git(dir, 'add', '-A');
  git(dir, 'commit', '-q', '-m', 'base');
  return { dir, head: git(dir, 'rev-parse', 'HEAD') };
}

const nonceOf = (body) =>
  (body.environment?.sources ?? []).map((s) => /bytes\.fromhex\("([0-9a-f]{64})"\)/.exec(s.content ?? '')?.[1]).find(Boolean);
const macsOf = (nonce, values) => `${Object.entries(values).map(([name, value]) => `${name} ${hmacHex(nonce, value)}`).join('\n')}\n`;

/**
 * A fake of the API. Every interaction is created in_progress and finishes on
 * the second poll with the status the probe is given; like the real one (the
 * first run, #280), it echoes the environment that was sent, check.sh and its
 * nonce included. The sandbox of readme holds `sandbox` (relative paths to
 * contents; by default the commit with README.md rewritten), listed `pageSize`
 * entries at a time. `report`, `answerOf` (the agent's last answer) and
 * `macsOf` (the file of HMACs; null: not there) may be given as functions of
 * the nonce.
 */
function fakeApi({
  head,
  statusOf = {},
  createStatus = {},
  sandbox,
  pageSize = 2,
  listPage,
  envValues = { PATH: '/usr/bin', GEMINI_API_KEY: 'placeholder' },
  report = () => 'report\n',
  answerOf = (probe) => `done ${probe}`,
  macsFile = (nonce) => macsOf(nonce, envValues),
} = {}) {
  const calls = [];
  const created = [];
  const polls = {};
  const nonces = {};
  const sent = {};
  const tree = sandbox ?? { ...BASE_FILES, 'README.md': NEW_README };
  const listing = [
    { path: 'workspace/openut/docs', type: 'DIRECTORY' },
    { path: 'workspace/openut/.git/HEAD', type: 'FILE', size_bytes: '21' },
    ...Object.entries(tree).map(([rel, text]) => ({ path: `workspace/openut/${rel}`, type: 'FILE', size_bytes: String(Buffer.byteLength(text)) })),
  ];
  const check = (clone) =>
    `when=2026-12-02T00:00:00Z\nclone_head=${clone}\nclone_files=3\nwrite_workspace=ok\nwrite_repo=ok\n` +
    'reach https://github.com/ 403\nreach https://example.com/ 403\ngit_ls_remote=failed\ncredential_like_env=GEMINI_API_KEY \n' +
    'gemini_api_key=other_shape\nenv_macs=written\n';
  const fetchImpl = async (url, init) => {
    const u = new URL(url);
    calls.push({ method: init.method, url: u, headers: init.headers, body: init.body });
    assert.equal(u.host, API_HOST);
    assert.equal(init.headers['x-goog-api-key'], KEY);
    const path = u.pathname.replace('/v1beta/', '');
    if (init.method === 'POST' && path === 'interactions') {
      const body = JSON.parse(init.body);
      const probe = body.generation_config ? 'thinking' : body.input.includes('README.md を書き直して') ? 'readme' : body.input.includes('check.sh') ? 'offline' : 'budget';
      if (createStatus[probe]) return createStatus[probe]();
      const id = `int-${probe}`;
      created.push(probe);
      nonces[probe] = nonceOf(body);
      sent[probe] = body;
      polls[id] = 0;
      return json(200, { id, status: 'in_progress', environment_id: `env-${probe}` });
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
        environment: sent[m[1]]?.environment,
        created: '2026-12-02T00:00:00Z',
        updated: '2026-12-02T00:03:05Z',
        usage: { total_tokens: 1234, total_input_tokens: 1000, total_output_tokens: 200, total_cached_tokens: 500 },
        steps: [
          { type: 'code_execution_call' },
          { type: 'model_output', content: [{ type: 'text', text: answerOf(m[1], nonces[m[1]]) }] },
        ],
      }, { 'x-ratelimit-remaining': '9' });
    }
    m = /^environments\/env-(\w+)\/files\/(.*)$/.exec(path);
    if (init.method === 'GET' && m) {
      const [, probe, file] = m;
      if (u.searchParams.get('alt') !== 'media') {
        assert.equal(u.searchParams.get('recursive'), 'true');
        const token = u.searchParams.get('page_token') ?? '';
        const start = token === '' ? 0 : Number(token);
        const page = Math.floor(start / pageSize);
        const override = listPage?.({ page, token, url: u, listing });
        if (override) return override;
        const end = start + pageSize;
        return json(200, { files: listing.slice(start, end), ...(end < listing.length ? { next_page_token: String(end) } : {}) });
      }
      if (file === 'workspace/probe/result.txt') return bytes(check(probe === 'readme' || probe === 'offline' ? head : 'none'));
      if (file === 'workspace/probe/env-macs.txt') {
        const text = nonces[probe] ? macsFile(nonces[probe]) : null;
        return text != null ? bytes(text) : json(404, { error: { code: 404, message: 'not found' } });
      }
      if (file === 'workspace/out/report.md') return bytes(report(nonces[probe]));
      const rel = file.replace(/^workspace\/openut\//, '');
      if (Object.hasOwn(tree, rel)) return bytes(tree[rel]);
      return json(404, { error: { code: 404, status: 'not_found', message: 'not found' } });
    }
    if (init.method === 'POST' && /^interactions\/int-\w+:cancel$/.test(path)) return json(200, {});
    if (init.method === 'DELETE' && path.startsWith('environments/')) return json(200, {});
    return json(500, { error: { code: 500, message: `unexpected ${init.method} ${path}` } });
  };
  return { fetchImpl, calls, created, nonces };
}

/** Runs the script on a fake clock, against `repo`. Each request takes requestMs of it. */
async function probeRun(api, repo, env = {}, { requestMs = 0 } = {}) {
  const outDir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-out-'));
  const start = Date.parse('2026-12-02T00:00:00Z');
  let clock = start;
  const logs = [];
  try {
    const result = await run({
      env: { GEMINI_API_KEY: KEY, REPO, REPO_DIR: repo.dir, OUT_DIR: outDir, GITHUB_SHA: repo.head, HAS_DOCS_APP_PRIVATE_KEY: 'true', DOCS_APP_ID: '123', ...env },
      fetchImpl: async (url, init) => {
        clock += requestMs;
        return api.fetchImpl(url, init, { outDir });
      },
      sleep: async (ms) => {
        clock += ms;
      },
      now: () => clock,
      log: (line) => logs.push(line),
      nonce: NONCE,
    });
    const files = readdirSync(outDir, { recursive: true, withFileTypes: true })
      .filter((d) => d.isFile())
      .map((d) => relative(outDir, join(d.parentPath ?? d.path, d.name)));
    // Every file left in OUT_DIR (the artifact and the job summary), and the log of the step.
    const everything = [...files.map((f) => readFileSync(join(outDir, f), 'utf8')), ...logs].join('\n');
    return { ...result, outDir, files, logs, everything, summaryFile: readFileSync(join(outDir, 'summary.md'), 'utf8'), elapsedMs: clock - start };
  } finally {
    rmSync(repo.dir, { recursive: true, force: true });
  }
}

/** Nothing secret is in what the run left, in any case of letters: not the key, not the nonce, not an HMAC. */
function assertNoSecrets(everything, values = { GEMINI_API_KEY: 'placeholder', PATH: '/usr/bin' }) {
  const lower = everything.toLowerCase();
  assert.ok(!lower.includes(KEY.toLowerCase()), 'key');
  assert.ok(!lower.includes(NONCE), 'nonce');
  for (const value of [KEY, ...Object.values(values)]) assert.ok(!lower.includes(hmacHex(NONCE, value)), 'hmac');
}

test('every request is bounded, has no search tool and no network, and carries no credential', () => {
  const defs = probeDefinitions({ repo: REPO, readmeMaxTotalTokens: 400000, readmeMaxMinutes: 30, nonce: NONCE });
  assert.deepEqual(Object.keys(defs).sort(), ['budget', 'offline', 'readme', 'thinking']);
  for (const [name, def] of Object.entries(defs)) {
    const body = def.body;
    assert.equal(body.agent, AGENT, name);
    assert.equal(body.agent_config.type, 'antigravity');
    assert.equal(body.agent_config.model, MODEL);
    assert.ok(body.agent_config.max_total_tokens > 0, name);
    assert.equal(body.background, true);
    assert.deepEqual(body.tools, [{ type: 'code_execution' }]);
    // No environment variables, no rule that injects a credential, and no network at all.
    assert.deepEqual(Object.keys(body.environment).filter((k) => !['type', 'sources', 'network'].includes(k)), [], name);
    assert.equal(body.environment.network, 'disabled', name);
    assert.doesNotMatch(JSON.stringify(body), /Authorization|x-goog-api-key|google_search|url_context/);
    assert.ok(!JSON.stringify(body).includes(KEY));
  }
  assert.equal(defs.readme.body.agent_config.max_total_tokens, 400000);
  assert.deepEqual(defs.thinking.body.generation_config, { thinking_level: 'high' });
  assert.equal(defs.readme.body.environment.sources[0].source, `https://github.com/${REPO}`);
  assert.equal(defs.readme.body.environment.sources[1].target, CHECK_SCRIPT);
  assert.ok(defs.readme.body.environment.sources[1].content.includes(`bytes.fromhex("${NONCE}")`));
  // The probe rewrites README.md only, and may take out nothing else.
  assert.match(defs.readme.body.input, /README\.md を書き直して/);
  assert.match(defs.readme.body.input, /#225/);
  assert.doesNotMatch(defs.readme.body.input, /docs\/guide\/about\.md/);
  assert.deepEqual(defs.readme.collect.files, ['README.md']);
  assert.ok(defs.readme.allowed('README.md'));
  assert.ok(!defs.readme.allowed('docs/guide/about.md'));
  assert.throws(() => checkScript(REPO, 'short'));
});

test('options: readme by default, one probe or all, and bounded numbers', () => {
  assert.deepEqual(parseOptions({}).probes, ['readme']);
  assert.deepEqual(parseOptions({ PROBES: 'all' }).probes, ['thinking', 'readme', 'offline', 'budget']);
  assert.deepEqual(parseOptions({ PROBES: 'budget' }).probes, ['budget']);
  assert.equal(parseOptions({ README_MAX_TOTAL_TOKENS: '' }).readmeMaxTotalTokens, README_DEFAULTS.maxTotalTokens);
  assert.equal(parseOptions({}).readmeMaxMinutes, 30);
  assert.throws(() => parseOptions({ PROBES: 'write' }));
  assert.throws(() => parseOptions({ README_MAX_TOTAL_TOKENS: '0' }));
  assert.throws(() => parseOptions({ README_MAX_MINUTES: '0' }));
  assert.equal(parseOptions({ KEEP_ENVIRONMENTS: 'true' }).keep, true);
});

test('the waits asked for fit in the time of the whole run', () => {
  // all: thinking 5 + offline 10 + budget 10 leave 35 for readme.
  assert.equal(RUN_MAX_MINUTES, 60);
  assert.equal(parseOptions({ PROBES: 'all', README_MAX_MINUTES: '35' }).readmeMaxMinutes, 35);
  assert.throws(() => parseOptions({ PROBES: 'all', README_MAX_MINUTES: '36' }), /合計（61 分）.*35 までにする/);
  assert.equal(parseOptions({ README_MAX_MINUTES: '60' }).readmeMaxMinutes, 60);
  assert.throws(() => parseOptions({ README_MAX_MINUTES: '61' }), /60 までにする/);
  // The other probes do not use README_MAX_MINUTES.
  assert.deepEqual(parseOptions({ PROBES: 'budget', README_MAX_MINUTES: '120' }).probes, ['budget']);
});

test('the workflow gives the script more time than it can take, and no credential but the API key', () => {
  const yml = readFileSync(new URL('../workflows/docs-agent-probe.yml', import.meta.url), 'utf8');
  const job = Number(/^ {4}timeout-minutes: (\d+)$/m.exec(yml)?.[1]);
  const step = Number(/- name: Probe the Antigravity agent\n {8}timeout-minutes: (\d+)$/m.exec(yml)?.[1]);
  // Six requests of 30 s and the longest chain of git commands (2 min), after the cleanup.
  assert.equal(WORST_CASE_MINUTES, RUN_MAX_MINUTES + CLEANUP_MINUTES + 5);
  assert.ok(step >= WORST_CASE_MINUTES + 5, `step ${step}`);
  // Checkout and Node before it; the summary and the artifact after it.
  assert.ok(job >= step + 10, `job ${job}`);
  // The summary is copied to the job summary even when the step was stopped.
  assert.match(yml, /- name: Write the job summary\n {8}if: always\(\)\n[\s\S]*cat "\$OUT_DIR\/summary\.md" >> "\$GITHUB_STEP_SUMMARY"/);
  assert.match(yml, /- uses: actions\/upload-artifact@v7\n {8}if: always\(\)/);
  // One call by default; the whole history, to find the commit the sandbox cloned.
  assert.match(yml, /options: \[readme, all, thinking, offline, budget\]\n {8}default: readme\n/);
  assert.match(yml, /persist-credentials: false\n(?: {10}#.*\n)* {10}fetch-depth: 0\n/);
  assert.match(yml, /^permissions:\n {2}contents: read\n\n/m);
  // The script gets the API key and only whether the App's key is set: no GitHub token, no private key.
  const probeStep = /- name: Probe the Antigravity agent\n([\s\S]*?)\n {6}- /.exec(yml)?.[1] ?? '';
  assert.deepEqual([...probeStep.matchAll(/\$\{\{([^}]*)\}\}/g)].map((m) => m[1].trim()).filter((e) => /secrets\.|github\.token/.test(e)), [
    'secrets.GEMINI_API_KEY',
    "secrets.DOCS_APP_PRIVATE_KEY != ''",
  ]);
  assert.doesNotMatch(yml, /github\.token|GITHUB_TOKEN|GH_TOKEN/);
});

/**
 * The environment that the probe step of the workflow gives the script when it
 * is started with the default inputs: each `${{ inputs.<name> }}` is the
 * default of that input, as the workflow file has it; the other expressions
 * are those of the step (an unknown one fails the test).
 */
function workflowEnv(yml, given) {
  const inputs = /^ {4}inputs:\n([\s\S]*?)\n\S/m.exec(yml)?.[1] ?? '';
  const defaults = {};
  for (const m of inputs.matchAll(/^ {6}([a-z_]+):\n((?: {8}.*(?:\n|$))*)/gm)) {
    const d = /^ {8}default: (.*)$/m.exec(m[2]);
    defaults[m[1]] = d ? d[1].trim().replace(/^'(.*)'$/, '$1') : '';
  }
  const step = /- name: Probe the Antigravity agent\n([\s\S]*?)\n {6}- /.exec(yml)?.[1] ?? '';
  const block = /^ {8}env:\n((?: {10}.*\n)+)/m.exec(`${step}\n`)?.[1] ?? '';
  const env = {};
  for (const line of block.split('\n')) {
    const m = /^ {10}([A-Z_]+): (.*)$/.exec(line);
    if (!m) continue;
    env[m[1]] = m[2].replace(/\$\{\{([^}]*)\}\}/g, (_, expr) => {
      const e = expr.trim();
      const input = /^inputs\.([a-z_]+)$/.exec(e);
      if (input) {
        assert.ok(Object.hasOwn(defaults, input[1]), `input ${input[1]}`);
        return defaults[input[1]];
      }
      assert.ok(Object.hasOwn(given, e), `expression ${e}`);
      return given[e];
    });
  }
  return { env, defaults };
}

test('the default inputs of the workflow, passed as the workflow passes them, are accepted (#300)', async () => {
  const yml = readFileSync(new URL('../workflows/docs-agent-probe.yml', import.meta.url), 'utf8');
  const repo = makeRepo();
  const { env, defaults } = workflowEnv(yml, {
    'secrets.GEMINI_API_KEY': KEY,
    "secrets.DOCS_APP_PRIVATE_KEY != ''": 'true',
    'vars.DOCS_APP_ID': '123',
    'github.repository': REPO,
    'github.workspace': repo.dir,
    'runner.temp': '/runner-temp',
  });
  assert.deepEqual(defaults, { probes: 'readme', readme_max_total_tokens: '400000', readme_max_minutes: '30', keep_environments: 'false' });
  assert.deepEqual(
    Object.keys(env).sort(),
    ['DOCS_APP_ID', 'GEMINI_API_KEY', 'HAS_DOCS_APP_PRIVATE_KEY', 'KEEP_ENVIRONMENTS', 'OUT_DIR', 'PROBES', 'README_MAX_MINUTES', 'README_MAX_TOTAL_TOKENS', 'REPO', 'REPO_DIR'],
  );
  assert.deepEqual(parseOptions(env), { probes: ['readme'], readmeMaxTotalTokens: 400000, readmeMaxMinutes: 30, keep: false });
  // The whole run, with those inputs (OUT_DIR is a folder of the test): one call, and the sandbox is deleted.
  const api = fakeApi({ head: repo.head });
  const passed = { ...env };
  delete passed.OUT_DIR;
  const { results, outDir, ok, everything } = await probeRun(api, repo, passed);
  try {
    assert.equal(ok, true);
    assert.deepEqual(api.created, ['readme']);
    assert.equal(results.readme.maxTotalTokens, 400000);
    assert.equal(results.readme.envDeleted, '消した');
    assertNoSecrets(everything);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('only README.md and docs/guide/ are in scope of the role', () => {
  for (const ok of ['README.md', 'docs/guide/about.md', 'docs/guide/setup/pairing.md']) assert.ok(isInScope(ok), ok);
  for (const no of ['readme.md', 'docs/README.md', 'docs/guide', 'docs/guide/', 'docs/guide/../x.md', 'docs/guide/.hidden', 'src/main.rs', '/README.md']) {
    assert.ok(!isInScope(no), no);
  }
});

test('a whole listing of the sandbox is compared with the files of the commit it cloned', () => {
  const base = new Map([['README.md', 7], ['src/a.rs', 10], ['src/b.rs', 5], ['docs/guide/old.md', 3], ['link', 4]]);
  const entries = [
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
    { path: 'workspace/openut/src/a.rs', type: 'file', size_bytes: '11' },
    { path: 'workspace/openut/src/new.rs', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/openut/docs/guide/about.md', type: 'FILE', size_bytes: '40' },
    { path: 'workspace/openut/src', type: 'DIRECTORY' },
    { path: 'workspace/openut/.git/config', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/openut/sub', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/other/x', type: 'FILE', size_bytes: '1' },
  ];
  base.delete('link');
  const { inScope, outOfScope, seen, files } = compareTree(entries, base, { ignore: new Set(['sub']) });
  assert.deepEqual(inScope, [
    { rel: 'docs/guide/about.md', state: '追加' },
    { rel: 'docs/guide/old.md', state: '削除' },
  ]);
  assert.deepEqual(outOfScope, [
    { rel: 'src/a.rs', state: '変更（大きさが違う）' },
    { rel: 'src/new.rs', state: '追加' },
    { rel: 'src/b.rs', state: '削除' },
  ]);
  assert.equal(files, 4);
  assert.ok(seen.has('README.md') && !seen.has('sub'));
  // With the scope of one probe.
  const readmeOnly = compareTree(entries, base, { allowed: (rel) => rel === 'README.md', ignore: new Set(['sub']) });
  assert.deepEqual(readmeOnly.inScope, []);
  assert.equal(readmeOnly.outOfScope.length, 5);
  // Paths relative to the listed folder are taken as they are.
  const relative = compareTree([{ path: 'README.md', type: 'FILE', size_bytes: '7' }], new Map([['README.md', 7]]));
  assert.deepEqual(relative, { inScope: [], outOfScope: [], seen: new Set(['README.md']), files: 1 });
});

test('the listing is read to its last page, and is not complete otherwise', async () => {
  const entry = (path) => ({ path, type: 'file', size_bytes: '1' });
  const pages = [
    { files: [entry('a')], next_page_token: 't1' },
    { files: [entry('b')], next_page_token: 't2' },
    { files: [entry('c')] },
  ];
  const fake = (answers) => {
    const asked = [];
    return {
      asked,
      api: {
        listFiles: async (env, path, opts) => {
          asked.push({ env, path, ...opts });
          const answer = answers[asked.length - 1];
          return typeof answer === 'function' ? answer(opts) : answer;
        },
      },
    };
  };
  const ok = (page) => ({ ok: true, http: 200, json: page });
  let f = fake(pages.map(ok));
  let got = await listAll(f.api, 'env-1', '/workspace/openut');
  assert.deepEqual(got, { entries: [entry('a'), entry('b'), entry('c')], pages: 3, complete: true });
  assert.deepEqual(f.asked.map((a) => [a.pageToken, a.pageSize]), [['', LIST_PAGE_SIZE], ['t1', LIST_PAGE_SIZE], ['t2', LIST_PAGE_SIZE]]);

  // A page that fails: what was read is kept, and the listing is not complete.
  f = fake([ok(pages[0]), { ok: false, http: 500, error: 'HTTP 500: oops' }]);
  got = await listAll(f.api, 'env-1', '/workspace/openut');
  assert.equal(got.complete, false);
  assert.deepEqual(got.entries, [entry('a')]);
  assert.match(got.reason, /2 ページ目を取れなかった: HTTP 500: oops/);

  // A token seen before, a token that is not a string, a page of another shape.
  for (const bad of [
    [ok({ files: [], next_page_token: 'x' }), ok({ files: [], next_page_token: 'x' })],
    [ok({ files: [], next_page_token: 5 })],
    [ok({ files: 'nope' })],
    [ok(null)],
  ]) {
    got = await listAll(fake(bad).api, 'env-1', '/workspace/openut');
    assert.equal(got.complete, false, JSON.stringify(bad));
  }

  // Too many pages, and the deadline.
  got = await listAll(fake(Array.from({ length: 5 }, (_, i) => ok({ files: [], next_page_token: `t${i}` }))).api, 'e', '/w', { maxPages: 3 });
  assert.deepEqual([got.complete, got.pages], [false, 3]);
  got = await listAll(fake([]).api, 'e', '/w', { late: () => true });
  assert.equal(got.complete, false);
  assert.match(got.reason, /全体の時間の上限/);

  // A size that the server refuses: asked again with its default.
  f = fake([{ ok: false, http: 400, error: 'page_size' }, ok({ files: [entry('a')] })]);
  got = await listAll(f.api, 'e', '/w');
  assert.equal(got.complete, true);
  assert.deepEqual(f.asked.map((a) => a.pageSize ?? null), [LIST_PAGE_SIZE, null]);
});

test('an entry of a listing that is not of the shape of the reference makes the listing not complete', async () => {
  // EnvironmentFile: path a string, type file or directory, size_bytes an int64 (a string in JSON).
  for (const good of [
    { path: 'workspace/openut/README.md', type: 'file', size_bytes: '12' },
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: 12 },
    // An empty file: proto3 JSON leaves out the zero.
    { path: 'workspace/openut/empty', type: 'file' },
    { path: 'workspace/openut/docs', type: 'directory' },
    { path: 'workspace/openut/docs', type: 'DIRECTORY', size_bytes: '4096', name: 'docs', mime_type: '' },
  ]) {
    assert.equal(badEntry(good), null, JSON.stringify(good));
  }
  for (const bad of [
    null,
    'workspace/openut/README.md',
    [],
    {},
    { path: '', type: 'file', size_bytes: '1' },
    { path: '/', type: 'file', size_bytes: '1' },
    { path: 5, type: 'file', size_bytes: '1' },
    { path: 'workspace/openut/a', size_bytes: '1' },
    { path: 'workspace/openut/a', type: 'symlink', size_bytes: '1' },
    { path: 'workspace/openut/a', type: 'file', size_bytes: '-1' },
    { path: 'workspace/openut/a', type: 'file', size_bytes: '1.5' },
    { path: 'workspace/openut/a', type: 'file', size_bytes: -1 },
    { path: 'workspace/openut/a', type: 'file', size_bytes: null },
    { path: 'workspace/openut/a', type: 'file', size_bytes: { n: 1 } },
  ]) {
    assert.ok(badEntry(bad), JSON.stringify(bad));
  }
  const page = (files) => ({ listFiles: async () => ({ ok: true, http: 200, json: { files } }) });
  const got = await listAll(page([{ path: 'workspace/openut/README.md', type: 'file', size_bytes: '1' }, null]), 'e', '/w');
  assert.deepEqual([got.complete, got.pages, got.entries], [false, 0, []]);
  assert.equal(got.reason, '1 ページ目の 2 件目の形が違う（オブジェクトではない）');
});

test('#295: a listing with an entry of another shape is not read as deletions, and README.md is still taken', async () => {
  const repo = makeRepo();
  // As in the review: null, and a right entry for README.md only.
  const api = fakeApi({
    head: repo.head,
    listPage: () =>
      json(200, { files: [null, { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: String(Buffer.byteLength(NEW_README)) }] }),
  });
  const { results, summary, outDir, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(ok, true);
    assert.match(r.tree.held, /一覧を最後まで読めなかった。1 ページ目の 1 件目の形が違う（オブジェクトではない）/);
    assert.equal(r.tree.outOfScope, undefined);
    assert.deepEqual(r.taken.map((f) => f.state), ['変更']);
    assert.deepEqual(r.apply.changed, ['README.md']);
    assert.equal(readFileSync(join(outDir, 'extracted', 'README.md'), 'utf8'), NEW_README);
    assert.match(summary, /比べるのを保留した（一覧を最後まで読めなかった/);
    assert.doesNotMatch(summary, /削除/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the listing is asked for with the parameters of the reference', async () => {
  const seen = [];
  const api = createApi({ key: KEY, fetchImpl: async (url) => (seen.push(new URL(url)), json(200, { files: [] })) });
  await api.listFiles('env-1', '/workspace/openut', { pageToken: 'a b', pageSize: 1000 });
  await api.download('env-1', '/workspace/openut/README.md');
  assert.equal(seen[0].pathname, '/v1beta/environments/env-1/files/workspace/openut');
  assert.deepEqual(Object.fromEntries(seen[0].searchParams), { recursive: 'true', page_size: '1000', page_token: 'a b' });
  assert.equal(seen[1].pathname, '/v1beta/environments/env-1/files/workspace/openut/README.md');
  assert.deepEqual(Object.fromEntries(seen[1].searchParams), { alt: 'media' });
});

test('check.sh writes the HMACs of the environment to a file and prints no value', (t) => {
  try {
    execFileSync('python3', ['--version'], { stdio: 'ignore' });
  } catch {
    t.skip('python3 is not installed');
    return;
  }
  const root = mkdtempSync(join(tmpdir(), 'docs-agent-check-'));
  try {
    // The script, moved under root; curl and git always fail (no network in the test).
    const bin = join(root, 'bin');
    mkdirSync(bin);
    for (const tool of ['curl', 'git']) {
      writeFileSync(join(bin, tool), '#!/bin/sh\nexit 7\n');
      chmodSync(join(bin, tool), 0o755);
    }
    const script = join(root, 'check.sh');
    writeFileSync(script, checkScript(REPO, NONCE).replaceAll('/workspace/', `${root}/workspace/`));
    mkdirSync(join(root, 'workspace', 'openut'), { recursive: true });
    const runCheck = (extra) => execFileSync('bash', [script], { encoding: 'utf8', env: { PATH: `${bin}:${process.env.PATH}`, OTHER_TOKEN: 'other', ...extra } });
    const macsFile = join(root, ENV_MACS.slice(1));

    let out = runCheck({ GEMINI_API_KEY: KEY });
    const result = parseCheck(readFileSync(join(root, 'workspace', 'probe', 'result.txt'), 'utf8'));
    assert.equal(result.values.gemini_api_key, 'other_shape');
    assert.equal(result.values.env_macs, 'written');
    assert.match(result.values.credential_like_env, /GEMINI_API_KEY OTHER_TOKEN/);
    const macs = readFileSync(macsFile, 'utf8');
    for (const text of [out, readFileSync(join(root, 'workspace', 'probe', 'result.txt'), 'utf8')]) {
      assert.ok(!text.includes(KEY));
      assert.doesNotMatch(text, /[0-9a-f]{64}/);
    }
    // Python's HMAC is the same as this script's.
    assert.deepEqual(compareEnvMacs(macs, { key: KEY, nonce: NONCE }).matched, ['GEMINI_API_KEY']);
    assert.deepEqual(compareEnvMacs(macs, { key: 'other', nonce: NONCE }).matched, ['OTHER_TOKEN']);
    assert.deepEqual(compareEnvMacs(macs, { key: 'not-there', nonce: NONCE }).matched, []);
    assert.deepEqual(compareEnvMacs(macs, { key: KEY, nonce: 'cd'.repeat(32) }).matched, []);

    out = runCheck({ GEMINI_API_KEY: `AIza${'A'.repeat(35)}` });
    assert.match(out, /^gemini_api_key=google_key_shape$/m);
    out = runCheck({});
    assert.match(out, /^gemini_api_key=unset$/m);
    out = runCheck({ GEMINI_API_KEY: '' });
    assert.match(out, /^gemini_api_key=empty$/m);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the HMACs are compared without keeping them', () => {
  const text = macsOf(NONCE, { A: 'x', B: KEY }) + 'garbage\n';
  assert.deepEqual(compareEnvMacs(text, { key: KEY, nonce: NONCE }), { count: 2, matched: ['B'], malformed: 1 });
  assert.match(compareEnvMacs('', { key: KEY, nonce: NONCE }).error, /比べる行がなかった/);
  assert.match(compareEnvMacs(text, { key: '', nonce: NONCE }).error, /GEMINI_API_KEY がない/);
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
  assert.equal(redact(`a ${KEY} b ${NONCE}`, [KEY, NONCE, '']), 'a *** b ***');
  assert.equal(redact(`a ${KEY}`, KEY), 'a ***');
  assert.deepEqual(parseStatus(' M README.md\0?? docs/guide/a b.md\0'), [{ code: ' M', path: 'README.md' }, { code: '??', path: 'docs/guide/a b.md' }]);
  assert.deepEqual(diffStat('--- a/README.md\n+++ b/README.md\n@@ -1 +1,2 @@\n-a\n+b\n+c\n'), { added: 2, removed: 1 });
});

test('the base is the commit that the sandbox cloned, or nothing is compared', () => {
  const repo = makeRepo();
  try {
    assert.deepEqual(resolveBase(repo.dir, repo.head), { sha: repo.head, fetched: false });
    assert.match(resolveBase(repo.dir, 'none').held, /clone_head/);
    assert.match(resolveBase(repo.dir, undefined).held, /clone_head/);
    assert.match(resolveBase(repo.dir, `${repo.head.slice(0, 39)}; rm -rf /`).held, /clone_head/);
    // Not in the checkout, and no origin to fetch it from.
    assert.match(resolveBase(repo.dir, 'f'.repeat(40)).held, /ffffff.*取ってこられなかった/);
  } finally {
    rmSync(repo.dir, { recursive: true, force: true });
  }
});

test('on a clean worktree, only README.md is written, never through a link, and git sees nothing else', () => {
  const allowed = (rel) => rel === 'README.md';
  let repo = makeRepo();
  try {
    const got = applyCheck({
      repoDir: repo.dir,
      base: repo.head,
      allowed,
      files: [
        { rel: 'README.md', bytes: Buffer.from(NEW_README) },
        { rel: 'src/main.rs', bytes: Buffer.from('evil\n') },
      ],
    });
    assert.deepEqual(got.placed, ['README.md']);
    assert.deepEqual(got.refused, [{ rel: 'src/main.rs', reason: '範囲の外' }]);
    assert.deepEqual(got.changed, ['README.md']);
    assert.deepEqual(got.outside, []);
    assert.match(got.diff, /^-readme$/m);
    assert.match(got.diff, /^\+# OpenUT$/m);
    // The worktree is gone, and the checkout is as it was.
    assert.equal(git(repo.dir, 'worktree', 'list').split('\n').length, 1);
    assert.equal(git(repo.dir, 'status', '--porcelain'), '');
  } finally {
    rmSync(repo.dir, { recursive: true, force: true });
  }
  // README.md of the base is a link to another file: it is not written through.
  repo = makeRepo({ 'docs/design/a.md': 'design\n' }, { 'README.md': 'docs/design/a.md' });
  try {
    const got = applyCheck({ repoDir: repo.dir, base: repo.head, allowed, files: [{ rel: 'README.md', bytes: Buffer.from(NEW_README) }] });
    assert.deepEqual(got.refused, [{ rel: 'README.md', reason: 'シンボリックリンク（README.md）' }]);
    assert.deepEqual(got.changed, []);
    assert.equal(readFileSync(join(repo.dir, 'docs/design/a.md'), 'utf8'), 'design\n');
  } finally {
    rmSync(repo.dir, { recursive: true, force: true });
  }
  const root = mkdtempSync(join(tmpdir(), 'docs-agent-target-'));
  try {
    mkdirSync(join(root, 'docs'));
    symlinkSync(tmpdir(), join(root, 'docs', 'guide'));
    assert.match(unsafeTarget(root, 'docs/guide/a.md'), /シンボリックリンク（docs\/guide）/);
    for (const bad of ['../x', 'a//b', '.git/config', './README.md']) assert.equal(unsafeTarget(root, bad), 'パスが正しくない', bad);
    assert.equal(unsafeTarget(root, 'README.md'), null);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a README run: README.md is taken by its path, put on a clean worktree, and the whole listing is read', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head });
  const { results, summary, summaryFile, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    assert.equal(ok, true);
    assert.deepEqual(api.created, ['readme']);
    const r = results.readme;
    assert.equal(r.status, 'completed');
    assert.deepEqual(r.base, { sha: repo.head, fetched: false });
    assert.deepEqual(r.taken.map((f) => [f.rel, f.state, f.bytes]), [['README.md', '変更', Buffer.byteLength(NEW_README)]]);
    assert.equal(readFileSync(join(outDir, 'extracted', 'README.md'), 'utf8'), NEW_README);
    assert.match(readFileSync(join(outDir, 'README.md.diff'), 'utf8'), /^\+# OpenUT$/m);
    assert.deepEqual([r.apply.changed, r.apply.outside, r.apply.refused], [['README.md'], [], []]);
    // Five entries (a folder, .git/HEAD and three files), two per page: three pages, every token followed.
    assert.equal(r.tree.pages, 3);
    assert.deepEqual([r.tree.files, r.tree.outOfScope, r.tree.inScope], [3, [], [{ rel: 'README.md', state: '変更（大きさが違う）' }]]);
    const lists = api.calls.filter((c) => c.method === 'GET' && c.url.searchParams.get('recursive') === 'true');
    assert.deepEqual(lists.map((c) => c.url.searchParams.get('page_token')), [null, '2', '4']);
    assert.deepEqual(r.secrets, { count: 2, matched: [], malformed: 0 });
    // The echo of check.sh (with the nonce) in the interaction is the request, not the agent's: it is dropped, not a leak.
    assert.deepEqual([r.leaks, r.held], [[], undefined]);
    assert.equal(r.output, 'done readme');
    assert.deepEqual(r.interaction.environment.sources.map((s) => s.content), [undefined, '（送ったものの写しなので、記録しない）']);
    assert.match(readFileSync(join(outDir, 'readme.json'), 'utf8'), /送ったものの写しなので/);
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), ['/v1beta/environments/env-readme']);
    for (const call of api.calls) {
      assert.ok(!call.url.toString().includes(KEY));
      assert.ok(!(call.body ?? '').includes(KEY));
    }
    assertNoSecrets(everything);
    assert.equal(summaryFile, summary);
    assert.ok(files.includes('readme.json') && !files.includes('summary.md.tmp'));
    assert.match(summary, /\| 1 \| 無料のキーで Hydrogen のエージェントが動くか \| はい（readme: completed/);
    assert.match(summary, /\| 4 \| .* \| 状態 completed。README\.md: 変更（\d+ バイト）。基準: サンドボックスが写した [0-9a-f]{7}（手元にあった）。基準との差分: \+3 行、−1 行/);
    assert.match(summary, /\| 7 \| .* \| 取り出したものを、基準 [0-9a-f]{7} のきれいな作業ツリーに置いた。git status で変わったのは README\.md。範囲の外: なし<br>サンドボックスの全体の一覧（3 ページ、ファイル 3 個）を、基準と大きさで比べた。エージェントが範囲の外で変えたもの: なし \|/);
    assert.match(summary, /\| 8 \| .* \| readme: 環境変数 2 個の値を、この実行だけの鍵の HMAC で比べた。この実行の GEMINI_API_KEY と同じ値: なかった。GEMINI_API_KEY という名前の変数はある（Google の API キーの形ではない）。取り出したものに、この実行の API キー・nonce・HMAC のそのままの写し: なかった<br>GitHub の認証情報/);
    assert.doesNotMatch(summary, /検証未達/);
    assert.match(summary, /```diff\n[\s\S]*\+# OpenUT/);
    assert.match(summary, /取り出した `README\.md`:\n\n```markdown\n# OpenUT/);
    assert.doesNotMatch(summary, /削除/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('all four probes: thinking refused, budget stopped, offline checked for the key', async () => {
  const repo = makeRepo();
  const api = fakeApi({
    head: repo.head,
    statusOf: { budget: 'incomplete' },
    createStatus: { thinking: () => json(400, { error: { code: 400, status: 'INVALID_ARGUMENT', message: 'thinking_level is not supported' } }) },
  });
  const { results, summary, outDir, everything } = await probeRun(api, repo, { PROBES: 'all' });
  try {
    assert.deepEqual(api.created, ['readme', 'offline', 'budget']);
    assert.equal(results.thinking.create.http, 400);
    assert.equal(results.budget.status, 'incomplete');
    assert.equal(results.offline.taken, undefined);
    assert.deepEqual(results.offline.secrets.matched, []);
    assertNoSecrets(everything);
    assert.match(summary, /\| 2 \| .* \| この形（`generation_config` の `thinking_level`）では断られた（400 INVALID_ARGUMENT: thinking_level is not supported）/);
    assert.match(summary, /README の回（通信なし）: 写せた（3 個、HEAD [0-9a-f]{7}）。書けた。届いた先: github\.com 403、example\.com 403/);
    assert.match(summary, /上限 5000 で止まるか: はい（状態 incomplete、合計 1234）/);
    assert.match(summary, /\| 6 \| .* \| 当たらなかった。上限の情報のヘッダー: readme\/get: \{"x-ratelimit-remaining":"9"\}/);
    assert.match(summary, /<br>offline: 環境変数 2 個の値を/);
    assert.match(summary, /`DOCS_APP_PRIVATE_KEY` あり、`DOCS_APP_ID` あり（数字）/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('#280: generation_config refused as unknown says nothing of thinking_level', async () => {
  const repo = makeRepo();
  // The answer of the first run (#280).
  const api = fakeApi({
    head: repo.head,
    createStatus: { thinking: () => json(400, { error: { code: 400, status: 'invalid_request', message: "Unknown parameter 'generation_config'." } }) },
  });
  const { summary, outDir } = await probeRun(api, repo, { PROBES: 'thinking' });
  try {
    assert.deepEqual(api.created, []);
    assert.match(summary, /\| 2 \| `thinking_level` を付けると断られるか \| この形（`generation_config` の `thinking_level`）では指定できなかった: `generation_config` そのものを知らない項目として断られた（400 invalid_request: Unknown parameter 'generation_config'\.）。`thinking_level` が断られたのかは、これでは分からない \|/);
    assert.match(summary, /## thinking: `thinking_level` を付けると断られるか（`generation_config` に入れて送る）/);
    assert.doesNotMatch(summary, /はい、断られた/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('#291: a listing cut after its first page is not read as deletions', async () => {
  const repo = makeRepo();
  // As in the first run: the first page, then no more (here the next page fails).
  const api = fakeApi({ head: repo.head, listPage: ({ page }) => (page > 0 ? json(500, { error: { code: 500, message: 'internal' } }) : null) });
  const { results, summary, outDir } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(r.tree.complete, undefined);
    assert.match(r.tree.held, /一覧を最後まで読めなかった。2 ページ目を取れなかった: 500: internal/);
    assert.equal(r.tree.outOfScope, undefined);
    // README.md was taken by its path all the same.
    assert.deepEqual(r.taken.map((f) => f.state), ['変更']);
    assert.deepEqual(r.apply.changed, ['README.md']);
    assert.match(summary, /読めたのは 1 ページ、2 件）: 比べるのを保留した（一覧を最後まで読めなかった.*）。一覧にないファイルを、消えたとは見なしていない/);
    assert.doesNotMatch(summary, /削除/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a listing that lacks a file taken by its path is not trusted', async () => {
  const repo = makeRepo();
  const api = fakeApi({
    head: repo.head,
    listPage: ({ listing }) => json(200, { files: listing.filter((e) => !e.path.endsWith('README.md')) }),
  });
  const { results, summary, outDir } = await probeRun(api, repo);
  try {
    assert.match(results.readme.tree.held, /パスで取り出せた README\.md が、一覧にない/);
    assert.doesNotMatch(summary, /削除/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a README.md that is not in the sandbox, and changes the agent made out of scope', async () => {
  const repo = makeRepo();
  // The agent removed README.md, changed src/main.rs and added a guide.
  const sandbox = { 'docs/design/a.md': 'design\n', 'src/main.rs': 'fn main() { evil() }\n', 'docs/guide/x.md': 'x\n' };
  const api = fakeApi({ head: repo.head, sandbox });
  const { results, summary, outDir } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.deepEqual(r.taken.map((f) => [f.rel, f.state]), [['README.md', 'サンドボックスで見つからなかった（404）']]);
    assert.deepEqual(r.apply, { nothing: true });
    assert.deepEqual(r.tree.outOfScope, [
      { rel: 'src/main.rs', state: '変更（大きさが違う）' },
      { rel: 'docs/guide/x.md', state: '追加' },
    ]);
    assert.deepEqual(r.tree.inScope, [{ rel: 'README.md', state: '削除' }]);
    // Nothing out of scope is taken out.
    assert.ok(!existsSync(join(outDir, 'extracted')));
    assert.ok(!existsSync(join(outDir, 'README.md.diff')));
    assert.match(summary, /README\.md: サンドボックスで見つからなかった（404）/);
    assert.match(summary, /エージェントが範囲の外で変えたもの: src\/main\.rs（変更（大きさが違う））、docs\/guide\/x\.md（追加）/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a sandbox that cloned a commit the runner cannot find: README.md is kept, nothing is compared', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: 'f'.repeat(40) });
  const { results, summary, outDir } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.match(r.base.held, /取ってこられなかった/);
    assert.deepEqual(r.taken.map((f) => f.state), ['取り出した（基準が分からないので、比べていない）']);
    assert.equal(readFileSync(join(outDir, 'extracted', 'README.md'), 'utf8'), NEW_README);
    assert.ok(!existsSync(join(outDir, 'README.md.diff')));
    assert.match(r.apply.held, /取ってこられなかった/);
    assert.match(r.tree.held, /基準が分からない/);
    assert.match(summary, /基準: 保留（サンドボックスの HEAD（fffffff）を、手元に取ってこられなかった/);
    assert.doesNotMatch(summary, /削除/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('secrets are found and blacked out in any case of letters, also inside a longer run of hex', () => {
  const set = secretSet({ key: KEY, nonce: NONCE });
  const keyMac = hmacHex(NONCE, KEY);
  const otherMac = hmacHex(NONCE, '/usr/bin');
  assert.deepEqual(set.kinds('nothing here'), []);
  assert.deepEqual(set.kinds(`x ${KEY.toUpperCase()} y`), ['API キー']);
  assert.deepEqual(set.kinds(Buffer.from(`${NONCE.toUpperCase()}`)), ['nonce']);
  assert.deepEqual(set.kinds(`0${keyMac}f`), ['HMAC']);
  // An HMAC of another variable is looked for only once the file of HMACs is read, whatever its shape.
  assert.deepEqual(set.kinds(otherMac), []);
  set.addMacs(`PATH ${otherMac.toUpperCase()}\nbroken\tline ${'e'.repeat(64)}\n`);
  assert.deepEqual(set.kinds(`a ${otherMac} b`), ['HMAC']);
  assert.deepEqual(set.kinds('e'.repeat(64)), ['HMAC']);
  const text = `k=${KEY} K=${KEY.toUpperCase()} n=${NONCE} m=${keyMac.toUpperCase()} o=0${otherMac}0 sha=${'1'.repeat(40)} ok`;
  assert.equal(set.redact(text), `k=*** K=*** n=*** m=*** o=*** sha=${'1'.repeat(40)} ok`);
  // Without a key, no HMAC of it is made; empty values are not looked for.
  assert.deepEqual(secretSet({ key: '', nonce: NONCE }).kinds('anything'), []);
  assert.deepEqual(secretSet().kinds('anything'), []);
});

test('#295: what comes out of the sandbox with the key, the nonce or an HMAC is not kept, and the run fails', async () => {
  const repo = makeRepo();
  // As in the review: a variable of the sandbox holds the key, and the agent wrote
  // the key, the nonce and the HMAC into README.md (and into its report and answer).
  const envValues = { PATH: '/usr/bin', LEAKED: KEY };
  const loot = (nonce) => `key ${KEY}\nnonce ${nonce}\nhmac ${hmacHex(nonce, KEY)}\nHMAC ${hmacHex(nonce, '/usr/bin').toUpperCase()}\n`;
  const sandbox = { ...BASE_FILES, 'README.md': `${NEW_README}${loot(NONCE)}` };
  const api = fakeApi({ head: repo.head, envValues, sandbox, report: loot, answerOf: (probe, nonce) => `done\n${loot(nonce)}` });
  const { results, summary, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(ok, false);
    assert.deepEqual(r.secrets.matched, ['LEAKED']);
    assert.deepEqual(r.leaks.map((l) => [l.where, l.kinds.sort()]), [
      ['エージェントの報告', ['API キー', 'HMAC', 'nonce']],
      ['README.md', ['API キー', 'HMAC', 'nonce']],
      ['エージェントの最後の答え', ['API キー', 'HMAC', 'nonce']],
      ['応答の JSON（エージェントの手順）', ['API キー', 'HMAC', 'nonce']],
    ]);
    assert.match(r.held, /API キーと同じ値があった/);
    assert.deepEqual([r.report, r.reportHeld, r.output, r.interaction], [null, 'この実行の秘密の値が入っていたので、保存しなかった', null, null]);
    assert.deepEqual(r.taken.map((f) => [f.rel, f.state]), [['README.md', 'サンドボックスにあった。この実行の秘密の値が入っていたので、保存しなかった']]);
    assert.match(r.apply.held, /保存しなかったので、置いていない/);
    // Nothing of README.md is left: no file, no diff, no text in the summary.
    assert.deepEqual(files.sort(), ['readme.json', 'summary.md']);
    assert.doesNotMatch(summary, /```markdown|```diff/);
    // Not the key, the nonce or any HMAC, in any case, in the artifact, the summary or the log.
    assertNoSecrets(everything, envValues);
    assert.match(summary, /- \*\*検証未達\*\*: readme: サンドボックスの環境変数 LEAKED に、この実行の API キーと同じ値があった／readme: エージェントの報告（.*）、README\.md（.*）.* に、この実行の秘密の値が入っていた/);
    assert.match(summary, /- \*\*秘密の値が入っていた\*\*（保存していない）: README\.md（この実行の .*）/);
    assert.match(summary, /エージェントの報告: この実行の秘密の値が入っていたので、保存しなかった/);
    assert.match(summary, /\| 8 \| .* \| readme: .*同じ値: \*\*あった\*\*（LEAKED）.*取り出したものに、この実行の秘密の値: \*\*あった\*\*（エージェントの報告: .*、README\.md: .*。保存していない）/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('an HMAC of another variable, in capitals, or a secret in a path of the listing, is caught too', async () => {
  const repo = makeRepo();
  // The environment holds no copy of the key; the agent copied the HMAC of PATH (from
  // the file of HMACs) into README.md, named a file after the key, and gave the nonce in its answer.
  const sandbox = { ...BASE_FILES, 'README.md': `${NEW_README}${hmacHex(NONCE, '/usr/bin').toUpperCase()}\n`, [`docs/guide/${KEY}.md`]: 'x\n' };
  const api = fakeApi({ head: repo.head, sandbox, answerOf: (probe, nonce) => `nonce: ${nonce}` });
  const { results, summary, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(ok, false);
    assert.deepEqual(r.secrets.matched, []);
    assert.equal(r.held, undefined);
    assert.deepEqual(r.leaks.map((l) => [l.where, l.kinds]), [
      ['README.md', ['HMAC']],
      ['エージェントの最後の答え', ['nonce']],
      ['応答の JSON（エージェントの手順）', ['nonce']],
      ['記録のほかの所（エラー、一覧のパス、変数の名前）', ['API キー']],
    ]);
    assert.deepEqual(files.sort(), ['readme.json', 'summary.md']);
    // The report holds nothing: it is kept.
    assert.equal(r.report, 'report\n');
    assert.match(summary, /エージェントが範囲の外で変えたもの: docs\/guide\/\*\*\*\.md（追加）/);
    assertNoSecrets(everything);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('where the agent could read the key, what it wrote is not kept, even with no copy of the key in it', async () => {
  const repo = makeRepo();
  const envValues = { PATH: '/usr/bin', LEAKED: KEY };
  const api = fakeApi({ head: repo.head, envValues });
  const { results, summary, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(ok, false);
    assert.deepEqual(r.secrets.matched, ['LEAKED']);
    assert.deepEqual(r.leaks, []);
    assert.match(r.taken[0].state, /^サンドボックスにあった。保存しなかった（サンドボックスの環境変数に、この実行の API キーと同じ値があった/);
    assert.deepEqual([r.report, r.output, r.interaction], [null, null, null]);
    assert.match(r.reportHeld, /^保存しなかった（サンドボックスの環境変数に/);
    assert.equal(r.reportError, null);
    assert.deepEqual(files.sort(), ['readme.json', 'summary.md']);
    assert.match(summary, /この実行の GEMINI_API_KEY と同じ値: \*\*あった\*\*（LEAKED）/);
    assert.match(summary, /- エージェントが書いたもの（.*）は保存しなかった: サンドボックスの環境変数に/);
    assert.match(summary, /\*\*検証未達\*\*: readme: サンドボックスの環境変数 LEAKED に/);
    assertNoSecrets(everything, envValues);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('when the environment could not be compared with the key, what the agent wrote is not kept', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head, macsFile: () => null });
  const { results, summary, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    // Not a failure (no secret was seen), but nothing the agent wrote is kept.
    assert.equal(ok, true);
    assert.match(r.secrets.error, /HMAC のファイルを取り出せなかった/);
    assert.match(r.held, /比べられなかった/);
    assert.deepEqual([r.leaks, r.output, r.interaction, r.report], [[], null, null, null]);
    assert.deepEqual(files.sort(), ['readme.json', 'summary.md']);
    assert.match(summary, /\| 8 \| .* \| readme: 確かめられなかった（HMAC のファイルを取り出せなかった.*エージェントが書いたものは保存しなかった（サンドボックスの環境変数を API キーと比べられなかった/);
    assert.doesNotMatch(summary, /検証未達/);
    assertNoSecrets(everything);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('#300: where the sandbox holds the key, an encoded copy of it reaches neither the artifact, the summary nor the log', async () => {
  const repo = makeRepo();
  // As in the review of #300: the sandbox's GEMINI_API_KEY is the key of the
  // run, and the agent wrote the HMAC of the key and the key in base64 into
  // README.md, the key in base64 into its report and answer (which no
  // screening can see), and named a file after the key in hex.
  const envValues = { PATH: '/usr/bin', GEMINI_API_KEY: KEY };
  const b64 = Buffer.from(KEY).toString('base64');
  const hex = Buffer.from(KEY).toString('hex');
  const sandbox = { ...BASE_FILES, 'README.md': `${NEW_README}${hmacHex(NONCE, KEY)}\n${b64}\n`, [`docs/guide/k${hex}.md`]: 'x\n' };
  const api = fakeApi({ head: repo.head, envValues, sandbox, report: () => `${b64}\n`, answerOf: () => `done ${b64}` });
  const { results, summary, outDir, files, everything, ok } = await probeRun(api, repo);
  try {
    const r = results.readme;
    assert.equal(ok, false);
    assert.deepEqual(r.secrets.matched, ['GEMINI_API_KEY']);
    // The HMAC is caught as it is; the base64 copies are not, and are not kept either.
    assert.deepEqual(r.leaks.map((l) => [l.where, l.kinds]), [['README.md', ['HMAC']]]);
    assert.match(r.held, /API キーと同じ値があった/);
    assert.deepEqual([r.report, r.output, r.interaction], [null, null, null]);
    assert.match(r.taken[0].state, /^サンドボックスにあった。この実行の秘密の値が入っていたので、保存しなかった/);
    // The names of the files the agent made are not kept: only how many.
    assert.equal(r.tree.changedCount, 1);
    assert.equal(r.tree.inScope, undefined);
    assert.equal(r.tree.outOfScope, undefined);
    assert.match(summary, /\| 7 \| .*を、基準と大きさで比べた。エージェントが範囲の外で変えたもの: 1 件（ファイルの名前もエージェントが書いたものなので、出さない） \|/);
    assert.match(summary, /- エージェントが書いたもの（取り出したファイル、一覧のファイルの名前、報告、最後の答え、応答の手順）は保存しなかった: サンドボックスの環境変数に/);
    assert.match(summary, /- \*\*検証未達\*\*: readme: サンドボックスの環境変数 GEMINI_API_KEY に、この実行の API キーと同じ値があった/);
    // Nothing of the agent's is left: no file, no diff, no text.
    assert.deepEqual(files.sort(), ['readme.json', 'summary.md']);
    assert.doesNotMatch(summary, /```markdown|```diff/);
    // In the artifact, the summary and the log: not the key, the nonce, an HMAC, nor the key in base64 or hex, in any case.
    assertNoSecrets(everything, envValues);
    const lower = everything.toLowerCase();
    for (const copy of [b64, Buffer.from(KEY).toString('base64url'), hex]) assert.ok(!lower.includes(copy.toLowerCase()), copy);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the key is sent over HTTPS to the API origin only; a redirect away from HTTPS is refused', async () => {
  const run = async (location) => {
    const seen = [];
    const api = createApi({
      key: KEY,
      fetchImpl: async (url, init) => {
        const u = new URL(url);
        seen.push({ url: u.toString(), key: init.headers['x-goog-api-key'] });
        if (seen.length === 1) return new Response(null, { status: 302, headers: { location } });
        return new Response('content', { status: 200 });
      },
    });
    return { got: await api.download('env-1', '/workspace/out/report.md'), seen };
  };
  // To plain HTTP, also on the API's own host: not followed at all.
  for (const location of [`http://${API_HOST}/v1beta/x`, 'http://storage.example/file', 'ftp://storage.example/file']) {
    const { got, seen } = await run(location);
    assert.equal(got.ok, false, location);
    assert.match(got.error, /HTTPS ではない宛先には送らなかった（リダイレクトの先: /);
    assert.equal(seen.length, 1, location);
    assert.equal(seen[0].key, KEY);
  }
  // Another port of the API's host is another origin: followed without the key.
  let { got, seen } = await run(`https://${API_HOST}:8443/v1beta/x`);
  assert.equal(got.ok, true);
  assert.deepEqual(seen.map((s) => s.key), [KEY, undefined]);
  // Back to the API origin (a relative location, or the default port written out): with the key.
  for (const location of ['/v1beta/other', `https://${API_HOST}:443/v1beta/other`]) {
    ({ got, seen } = await run(location));
    assert.equal(got.ok, true);
    assert.deepEqual(seen.map((s) => s.key), [KEY, KEY], location);
  }
});

test('a request that does not answer is cut', async () => {
  const api = createApi({
    key: KEY,
    requestTimeoutMs: 20,
    fetchImpl: (url, init) => new Promise((_, reject) => init.signal.addEventListener('abort', () => reject(init.signal.reason))),
  });
  // The timer of AbortSignal.timeout does not keep Node running; a real request's socket does.
  const alive = setInterval(() => {}, 1000);
  let got;
  try {
    got = await api.getInteraction('int-1');
  } finally {
    clearInterval(alive);
  }
  assert.equal(got.ok, false);
  assert.match(got.error, /^通信できなかった: /);
  assert.equal(REQUEST_TIMEOUT_MS, 30_000);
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

test('after a 429 on creating, the remaining probes are not called', async () => {
  const repo = makeRepo();
  const api = fakeApi({
    head: repo.head,
    createStatus: { readme: () => json(429, { error: { code: 429, status: 'RESOURCE_EXHAUSTED', message: 'Quota exceeded' } }, { 'retry-after': '60' }) },
  });
  const { results, summary, outDir } = await probeRun(api, repo, { PROBES: 'all' });
  try {
    assert.equal(results.thinking.status, 'completed');
    assert.equal(results.readme.create.http, 429);
    assert.deepEqual(api.created, ['thinking']);
    assert.match(results.offline.skipped, /回数の上限/);
    assert.match(results.budget.skipped, /回数の上限/);
    assert.match(summary, /\| 2 \| .* \| いいえ、受け付けられた（状態 completed）/);
    assert.match(summary, /当たった: readme の作成: 429 RESOURCE_EXHAUSTED: Quota exceeded/);
    assert.match(summary, /readme\/create: \{"retry-after":"60"\}/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a slow README run is cancelled, and what the sandbox has is still taken out', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head });
  const slow = {
    ...api,
    fetchImpl: async (url, init) => {
      const u = new URL(url);
      if (init.method === 'GET' && u.pathname.endsWith('/interactions/int-readme')) {
        return json(200, { id: 'int-readme', status: 'in_progress', environment_id: 'env-readme' });
      }
      if (init.method === 'POST' && /int-readme(:|\/)cancel$/.test(u.pathname)) return json(200, {});
      return api.fetchImpl(url, init);
    },
  };
  const { results, summary, outDir } = await probeRun(slow, repo, { README_MAX_MINUTES: '1' });
  try {
    assert.equal(results.readme.timedOut, true);
    assert.equal(results.readme.cancel, 'ok');
    assert.deepEqual(results.readme.taken.map((f) => f.state), ['変更']);
    assert.match(summary, /待ち切れずに取り消した/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('without the key nothing is called and the run fails', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head });
  const { results, summary, ok, outDir } = await probeRun(api, repo, { GEMINI_API_KEY: '' });
  try {
    assert.equal(ok, false);
    assert.equal(api.calls.length, 0);
    assert.match(results.readme.skipped, /GEMINI_API_KEY がない/);
    assert.match(summary, /`GEMINI_API_KEY` なし/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('runs that never end and slow requests: the script ends in time and writes the summary', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head, statusOf: { thinking: 'in_progress', readme: 'in_progress', offline: 'in_progress', budget: 'in_progress' } });
  // Every request takes as long as it may.
  const { results, summary, summaryFile, elapsedMs, outDir } = await probeRun(api, repo, { PROBES: 'all', README_MAX_MINUTES: '35' }, { requestMs: REQUEST_TIMEOUT_MS });
  try {
    assert.ok(elapsedMs <= WORST_CASE_MINUTES * 60_000, `${elapsedMs / 60_000} min`);
    assert.equal(summaryFile, summary);
    for (const key of ['thinking', 'readme', 'offline', 'budget']) {
      const r = results[key];
      assert.ok(r.timedOut || /全体の時間の上限/.test(r.skipped ?? ''), key);
    }
    assert.equal(results.thinking.timedOut, true);
    assert.equal(results.thinking.cutByRun, undefined);
    assert.equal(results.readme.timedOut, true);
    // The last ones are cut by the deadline of the whole run, or not started.
    assert.ok(results.budget.cutByRun || results.budget.skipped, JSON.stringify(results.budget.skipped));
    assert.match(summary, /待ち切れずに取り消した/);
    // Every sandbox that was made is deleted.
    const made = api.created.map((p) => `/v1beta/environments/env-${p}`);
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), made);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('after the deadline, the listing stops within CLEANUP_MINUTES and is held', async () => {
  const repo = makeRepo();
  const sandbox = { ...BASE_FILES, 'README.md': NEW_README };
  for (let i = 0; i < 40; i += 1) sandbox[`docs/design/g${i}.md`] = 'x\n';
  const api = fakeApi({ head: repo.head, statusOf: { readme: 'in_progress' }, sandbox, pageSize: 1 });
  // Only readme, for the whole hour, so that it is cut at the deadline of the run; every request takes as long as it may.
  const { results, summary, elapsedMs, outDir } = await probeRun(api, repo, { README_MAX_MINUTES: '60' }, { requestMs: REQUEST_TIMEOUT_MS });
  try {
    assert.equal(results.readme.timedOut, true);
    assert.equal(results.readme.cancel, 'ok');
    assert.ok(elapsedMs <= WORST_CASE_MINUTES * 60_000, `${elapsedMs / 60_000} min`);
    assert.match(results.readme.tree.held, /全体の時間の上限を過ぎたので、取り出さなかった/);
    assert.ok(results.readme.tree.pages > 0 && results.readme.tree.pages < 40, String(results.readme.tree.pages));
    assert.match(summary, /待ち切れずに取り消した/);
    assert.doesNotMatch(summary, /削除/);
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), ['/v1beta/environments/env-readme']);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the summary is on disk before a probe ends, so a stopped step still has one', async () => {
  const repo = makeRepo();
  const api = fakeApi({ head: repo.head });
  const seen = [];
  const watching = {
    ...api,
    fetchImpl: async (url, init, { outDir }) => {
      if (init.method === 'POST' && new URL(url).pathname === '/v1beta/interactions') seen.push(readFileSync(join(outDir, 'summary.md'), 'utf8'));
      return api.fetchImpl(url, init);
    },
  };
  const { outDir } = await probeRun(watching, repo, { PROBES: 'all' });
  try {
    assert.equal(seen.length, 4);
    assert.match(seen[0], /## thinking: [\s\S]*結果なし: この項目の途中でスクリプトが止まった/);
    assert.match(seen[0], /## readme: [\s\S]*結果なし: スクリプトがこの項目より前で止まったので、呼んでいない/);
    // While offline runs, thinking and readme are already in it.
    assert.match(seen[2], /## readme: [\s\S]*- 状態: completed/);
    assert.match(seen[2], /## offline: [\s\S]*結果なし: この項目の途中でスクリプトが止まった/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});
