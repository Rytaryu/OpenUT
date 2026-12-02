import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import {
  AGENT,
  API_HOST,
  CLEANUP_MINUTES,
  GITHUB_READ,
  KEY_DIGEST_FILE,
  MAX_LIST_PAGES,
  MODEL,
  REQUEST_TIMEOUT_MS,
  RUN_MAX_MINUTES,
  WORST_CASE_MINUTES,
  checkScript,
  compareTree,
  createApi,
  describeError,
  isInScope,
  keyCheck,
  keyDigest,
  listAll,
  listedFiles,
  outputText,
  parseCheck,
  parseOptions,
  parseTar,
  probeDefinitions,
  rateHeaders,
  redact,
  run,
  sandboxKeyLine,
  tarRelatives,
  verdicts,
} from './docs-agent-probe.mjs';

const KEY = 'test-key-0123456789';
const OTHER_KEY = `AIza${'x'.repeat(35)}`;
const REPO = 'owner/openut';
const SHA = 'abcdef1234567890abcdef1234567890abcdef12';
const SALT = '0123456789abcdef0123456789abcdef';
const GUIDE = '# OpenUT について\n\n非公式のソフトウェアです。\n';
// What the first run's thinking probe got (#280).
const GENERATION_CONFIG_400 = { error: { code: 400, status: 'invalid_request', message: "Unknown parameter 'generation_config'." } };

const json = (status, body, headers = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...headers } });
const bytes = (data) => new Response(data, { status: 200 });

/** A POSIX tar archive (ustar). An entry is { name, data, type }; type 'x' makes a pax header. */
function makeTar(entries) {
  const blocks = [];
  for (const { name, data = '', type = '0', linkname = '' } of entries) {
    const body = Buffer.from(data);
    const h = Buffer.alloc(512);
    h.write(name.slice(0, 100), 0, 'utf8');
    h.write('0000644\0', 100);
    h.write('0000000\0', 108);
    h.write('0000000\0', 116);
    h.write(`${body.length.toString(8).padStart(11, '0')}\0`, 124);
    h.write('00000000000\0', 136);
    h.write('        ', 148);
    h.write(type, 156);
    h.write(linkname, 157);
    h.write('ustar\0', 257);
    h.write('00', 263);
    let sum = 0;
    for (const b of h) sum += b;
    h.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148);
    blocks.push(h, body, Buffer.alloc((512 - (body.length % 512)) % 512));
  }
  blocks.push(Buffer.alloc(1024));
  return Buffer.concat(blocks);
}

/** A pax record: "<length> path=<value>\n", the length counting itself. */
function paxPath(value) {
  const rest = ` path=${value}\n`;
  let n = Buffer.byteLength(rest) + 1;
  while (String(n).length + Buffer.byteLength(rest) !== n) n += 1;
  return `${n}${rest}`;
}

function makeRepo() {
  const dir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-'));
  mkdirSync(join(dir, 'docs', 'design'), { recursive: true });
  mkdirSync(join(dir, '.git'));
  writeFileSync(join(dir, 'README.md'), 'readme\n');
  writeFileSync(join(dir, 'docs', 'design', 'a.md'), 'design\n');
  writeFileSync(join(dir, '.git', 'HEAD'), 'ref\n');
  return dir;
}

const DEFAULT_LISTING = [
  { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
  { path: 'workspace/openut/docs/design/a.md', type: 'FILE', size_bytes: '7' },
  { path: 'workspace/openut/docs/guide/about.md', type: 'FILE', size_bytes: String(Buffer.byteLength(GUIDE)) },
  { path: 'workspace/openut/.git/HEAD', type: 'FILE', size_bytes: '99' },
  { path: 'workspace/openut/docs', type: 'DIRECTORY' },
];

/**
 * A fake of the API. Every interaction is created in_progress, finishes on the
 * second poll with the status the probe is given, and has an environment that
 * holds the repository with the files of `guide` under docs/guide/.
 *
 * listing: the entries of the whole tree, answered `pageSize` at a time (a
 * listing of a folder answers the entries below it). ignorePageToken: every
 * page is the first one. guide: name → content (null: no docs/guide/).
 * tarStatus: the answer to the tar archive, instead of the archive.
 * sandboxKey: the GEMINI_API_KEY of the sandbox (undefined: not set).
 */
function fakeApi({
  statusOf = {},
  createStatus = {},
  listing = DEFAULT_LISTING,
  pageSize = 2,
  ignorePageToken = false,
  guide = { 'about.md': GUIDE },
  tarStatus,
  sandboxKey,
  digestText,
  report = 'report\n',
} = {}) {
  const calls = [];
  const created = [];
  const polls = {};
  const salts = {};
  const keyLines = () => {
    if (sandboxKey === undefined) return 'gemini_api_key=unset\n';
    if (sandboxKey === '') return 'gemini_api_key=empty\n';
    const form = sandboxKey.startsWith('AIza') && sandboxKey.length === 39 ? 'google_api_key' : 'other';
    return `gemini_api_key=set\ngemini_api_key_length=${sandboxKey.length}\ngemini_api_key_form=${form}\n`;
  };
  const check = (head) =>
    `when=2026-12-02T00:00:00Z\nclone_head=${head}\nclone_files=3\nwrite_workspace=ok\nwrite_repo=ok\n` +
    `reach https://github.com/ 200\nreach https://example.com/ 000\ngit_ls_remote=ok\ncredential_like_env=${sandboxKey === undefined ? '' : 'GEMINI_API_KEY '}\n${keyLines()}`;
  const page = (dir, token) => {
    const below = listing.filter((e) => e.path.startsWith(`${dir}/`));
    const from = ignorePageToken ? 0 : Number(token ?? 0);
    const files = below.slice(from, from + pageSize);
    const next = from + pageSize < below.length ? String(from + pageSize) : undefined;
    return json(200, { files, ...(next ? { next_page_token: next } : {}) });
  };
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
      const script = body.environment.sources?.find((s) => s.type === 'inline')?.content ?? '';
      salts[probe] = /^salt=([0-9a-f]+)$/m.exec(script)?.[1];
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
      const media = u.searchParams.get('alt') === 'media';
      const recursive = u.searchParams.get('recursive') === 'true';
      if (recursive && !media) return page(file, u.searchParams.get('page_token'));
      if (recursive && media && file === 'workspace/openut/docs/guide') {
        if (tarStatus) return tarStatus();
        if (!guide) return json(404, { error: { code: 404, message: 'not found' } });
        const names = Object.keys(guide).map((n) => `workspace/openut/docs/guide/${n}`);
        return bytes(makeTar([{ name: 'workspace/openut/docs/guide/', type: '5' }, ...names.map((name, i) => ({ name, data: Object.values(guide)[i] }))]));
      }
      if (file === 'workspace/probe/result.txt') return bytes(check(probe === 'write' ? SHA : 'none'));
      if (file === KEY_DIGEST_FILE.slice(1)) {
        if (digestText !== undefined) return bytes(digestText);
        return bytes(sandboxKey ? `${keyDigest(salts[probe], sandboxKey)}\n` : 'unset\n');
      }
      if (file === 'workspace/out/report.md') return bytes(report);
      if (file === 'workspace/openut/README.md') return bytes('readme\n');
      const g = /^workspace\/openut\/docs\/guide\/(.+)$/.exec(file);
      if (g && guide?.[g[1]] != null) return bytes(guide[g[1]]);
      return json(404, { error: { code: 404, message: 'not found' } });
    }
    if (init.method === 'POST' && /^interactions\/int-\w+:cancel$/.test(path)) return json(200, {});
    if (init.method === 'DELETE' && path.startsWith('environments/')) return json(200, {});
    return json(500, { error: { code: 500, message: `unexpected ${init.method} ${path}` } });
  };
  return { fetchImpl, calls, created, salts };
}

/** Runs the script on a fake clock. Each request takes requestMs of it. */
async function probeRun(api, env = {}, { requestMs = 0 } = {}) {
  const repoDir = makeRepo();
  const outDir = mkdtempSync(join(tmpdir(), 'docs-agent-probe-out-'));
  const start = Date.parse('2026-12-02T00:00:00Z');
  let clock = start;
  try {
    const result = await run({
      env: { GEMINI_API_KEY: KEY, REPO, REPO_DIR: repoDir, OUT_DIR: outDir, GITHUB_SHA: SHA, HAS_DOCS_APP_PRIVATE_KEY: 'true', DOCS_APP_ID: '123', ...env },
      fetchImpl: async (url, init) => {
        clock += requestMs;
        return api.fetchImpl(url, init, { outDir });
      },
      sleep: async (ms) => {
        clock += ms;
      },
      now: () => clock,
      log: () => {},
    });
    const files = readdirSync(outDir, { recursive: true }).map(String).filter((f) => statSync(join(outDir, f)).isFile());
    const everything = files.map((f) => readFileSync(join(outDir, f), 'utf8')).join('\n');
    return { ...result, outDir, files, everything, summaryFile: readFileSync(join(outDir, 'summary.md'), 'utf8'), elapsedMs: clock - start };
  } finally {
    rmSync(repoDir, { recursive: true, force: true });
  }
}

test('every request is bounded, has no search tool and carries no credential', () => {
  const defs = probeDefinitions({ repo: REPO, writeMaxTotalTokens: 300000, writeMaxMinutes: 25, salt: SALT });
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

test('check.sh hashes the sandbox key with the salt into a file it does not print', () => {
  const script = checkScript(REPO, SALT);
  assert.match(script, new RegExp(`^salt=${SALT}$`, 'm'));
  assert.match(script, /printf '%s' "\$salt\$GEMINI_API_KEY" \| digest > \/workspace\/probe\/key-digest\.txt/);
  // Only the result file is printed, and the value is never echoed.
  assert.deepEqual([...script.matchAll(/^\s*cat .*$/gm)].map((m) => m[0].trim()), ['cat "$out"']);
  assert.doesNotMatch(script, /echo [^\n]*\$GEMINI_API_KEY/);
  assert.doesNotMatch(script, /key-digest\.txt[^\n]*>> "\$out"|cat [^\n]*key-digest/);
  assert.match(script, /echo "gemini_api_key_length=\$\{#GEMINI_API_KEY\}"/);
  assert.match(script, /__GEMINI_CRED_\*__\) form=placeholder/);
  for (const bad of [undefined, '', 'xyz', 'ABCDEF0123456789', `${SALT}'; rm -rf /`]) assert.throws(() => checkScript(REPO, bad), String(bad));
});

test('the hash of the key: only whether it is the same is kept', () => {
  assert.equal(keyDigest(SALT, KEY).length, 16);
  assert.notEqual(keyDigest(SALT, KEY), keyDigest('ff'.repeat(16), KEY));
  const expected = keyDigest(SALT, KEY);
  const set = { gemini_api_key: 'set', gemini_api_key_length: '39', gemini_api_key_form: 'google_api_key' };
  assert.deepEqual(keyCheck(set, `${expected}\n`, expected), { state: 'set', length: '39', form: 'google_api_key', match: 'same' });
  assert.equal(keyCheck(set, keyDigest(SALT, OTHER_KEY), expected).match, 'different');
  assert.equal(keyCheck(set, 'no_tool\n', expected).match, 'no_tool');
  assert.equal(keyCheck(set, '<html>', expected).match, 'unknown');
  assert.equal(keyCheck(set, null, expected).match, 'unknown');
  assert.deepEqual(keyCheck({ gemini_api_key: 'unset' }, null, expected), { state: 'unset', length: null, form: null });
  const r = { key: 'write', create: { http: 200 }, check: { values: set }, sandboxKey: keyCheck(set, expected, expected) };
  assert.equal(sandboxKeyLine(r), '**こちらのキーと同じ値**（長さ 39、Google の API キーの形（AIza で始まる 39 字））');
  assert.ok(!sandboxKeyLine(r).includes(expected));
  assert.equal(sandboxKeyLine({ ...r, sandboxKey: { state: 'unset' } }), 'ない');
  assert.equal(sandboxKeyLine({ ...r, sandboxKey: { state: 'empty' } }), 'あるが、空');
  assert.match(sandboxKeyLine({ ...r, sandboxKey: { ...r.sandboxKey, match: 'different', form: 'placeholder' } }), /^こちらのキーとは違う値（長さ 39、置き換え用の印/);
});

test('options: one probe or all, and bounded numbers', () => {
  assert.deepEqual(parseOptions({}).probes, ['thinking', 'write', 'offline', 'budget']);
  assert.deepEqual(parseOptions({ PROBES: 'budget' }).probes, ['budget']);
  assert.equal(parseOptions({ WRITE_MAX_TOTAL_TOKENS: '' }).writeMaxTotalTokens, 300000);
  assert.equal(parseOptions({}).writeMaxMinutes, 25);
  assert.throws(() => parseOptions({ PROBES: 'other' }));
  assert.throws(() => parseOptions({ WRITE_MAX_TOTAL_TOKENS: '0' }));
  assert.throws(() => parseOptions({ WRITE_MAX_MINUTES: '0' }));
  assert.equal(parseOptions({ KEEP_ENVIRONMENTS: 'true' }).keep, true);
});

test('the waits asked for fit in the time of the whole run', () => {
  // all: thinking 5 + offline 10 + budget 10 leave 35 for write.
  assert.equal(RUN_MAX_MINUTES, 60);
  assert.equal(parseOptions({ WRITE_MAX_MINUTES: '35' }).writeMaxMinutes, 35);
  assert.throws(() => parseOptions({ WRITE_MAX_MINUTES: '36' }), /合計（61 分）.*35 までにする/);
  assert.throws(() => parseOptions({ WRITE_MAX_MINUTES: '50' }));
  assert.equal(parseOptions({ PROBES: 'write', WRITE_MAX_MINUTES: '60' }).writeMaxMinutes, 60);
  assert.throws(() => parseOptions({ PROBES: 'write', WRITE_MAX_MINUTES: '61' }), /60 までにする/);
  // The other probes do not use WRITE_MAX_MINUTES.
  assert.deepEqual(parseOptions({ PROBES: 'budget', WRITE_MAX_MINUTES: '120' }).probes, ['budget']);
});

test('the workflow gives the script more time than it can take', () => {
  const yml = readFileSync(new URL('../workflows/docs-agent-probe.yml', import.meta.url), 'utf8');
  const job = Number(/^ {4}timeout-minutes: (\d+)$/m.exec(yml)?.[1]);
  const step = Number(/- name: Probe the Antigravity agent\n {8}timeout-minutes: (\d+)$/m.exec(yml)?.[1]);
  assert.equal(WORST_CASE_MINUTES, RUN_MAX_MINUTES + CLEANUP_MINUTES + 3);
  assert.ok(step >= WORST_CASE_MINUTES + 5, `step ${step}`);
  // Checkout and Node before it; the summary and the artifact after it.
  assert.ok(job >= step + 10, `job ${job}`);
  // The summary is copied to the job summary even when the step was stopped.
  assert.match(yml, /- name: Write the job summary\n {8}if: always\(\)\n[\s\S]*cat "\$OUT_DIR\/summary\.md" >> "\$GITHUB_STEP_SUMMARY"/);
  assert.match(yml, /- uses: actions\/upload-artifact@v7\n {8}if: always\(\)/);
});

test('only README.md and docs/guide/ are in scope', () => {
  for (const ok of ['README.md', 'docs/guide/about.md', 'docs/guide/setup/pairing.md']) assert.ok(isInScope(ok), ok);
  for (const no of ['readme.md', 'docs/README.md', 'docs/guide', 'docs/guide/', 'docs/guide/../x.md', 'docs/guide/.hidden', 'src/main.rs', '/README.md']) {
    assert.ok(!isInScope(no), no);
  }
});

test('the tree of the sandbox is compared with the checkout, out of scope only', () => {
  const local = new Map([['README.md', 7], ['src/a.rs', 10], ['src/b.rs', 5], ['docs/guide/old.md', 3]]);
  const entries = [
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '8' },
    { path: 'workspace/openut/src/a.rs', type: 'FILE', size_bytes: '11' },
    { path: 'workspace/openut/src/new.rs', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/openut/docs/guide/about.md', type: 'FILE', size_bytes: '40' },
    { path: 'workspace/openut/.git/config', type: 'FILE', size_bytes: '1' },
    { path: 'workspace/other/x', type: 'FILE', size_bytes: '1' },
  ];
  // The files in scope are taken out by themselves, so they are not here.
  assert.deepEqual(compareTree(entries, local).outOfScope, [
    { rel: 'src/a.rs', state: '変更（大きさが違う）' },
    { rel: 'src/new.rs', state: '追加' },
    { rel: 'src/b.rs', state: '削除' },
  ]);
  // A listing not read to the end calls nothing deleted (the first run, #280).
  assert.deepEqual(compareTree(entries, local, { complete: false }).outOfScope, [
    { rel: 'src/a.rs', state: '変更（大きさが違う）' },
    { rel: 'src/new.rs', state: '追加' },
  ]);
  assert.equal(compareTree(entries, local).seen, 4);
});

test('the paths of a listing are made relative to the repository', () => {
  const rooted = [
    { path: 'workspace/openut/docs/guide/a.md', type: 'FILE', size_bytes: '1' },
    { path: '/workspace/openut/docs/guide/sub/b.md', type: 'FILE', size_bytes: '2' },
    { path: 'workspace/openut/docs/guide/sub', type: 'DIRECTORY' },
  ];
  assert.deepEqual(listedFiles(rooted, 'docs/guide'), [
    { rel: 'docs/guide/a.md', path: 'workspace/openut/docs/guide/a.md', size: 1 },
    { rel: 'docs/guide/sub/b.md', path: 'workspace/openut/docs/guide/sub/b.md', size: 2 },
  ]);
  // Paths relative to the listed folder are taken as they are.
  assert.deepEqual(listedFiles([{ path: 'a.md', type: 'FILE', size_bytes: '1' }], 'docs/guide'), [
    { rel: 'docs/guide/a.md', path: 'workspace/openut/docs/guide/a.md', size: 1 },
  ]);
  assert.deepEqual(listedFiles([{ path: 'README.md', type: 'FILE', size_bytes: '7' }]), [{ rel: 'README.md', path: 'workspace/openut/README.md', size: 7 }]);
});

test('a listing is read to the end, and a page_token that does not work is noticed', async () => {
  const entries = Array.from({ length: 5 }, (_, i) => ({ path: `workspace/openut/f${i}`, type: 'FILE', size_bytes: '1' }));
  const lister = (answer) => {
    const asked = [];
    return { asked, api: { listFiles: async (env, path, token) => { asked.push(token ?? null); return answer(token); } } };
  };
  const pages = (token) => {
    const from = Number(token ?? 0);
    return { ok: true, http: 200, json: { files: entries.slice(from, from + 2), ...(from + 2 < 5 ? { next_page_token: String(from + 2) } : {}) } };
  };
  let { api, asked } = lister(pages);
  let got = await listAll(api, 'env', '/workspace/openut', () => false);
  assert.equal(got.complete, true);
  assert.equal(got.entries.length, 5);
  assert.deepEqual(asked, [null, '2', '4']);
  assert.deepEqual(got.pageSizes, [2, 2, 1]);
  // The token is not taken: the same page, with the same token or a new one.
  ({ api } = lister(() => ({ ok: true, http: 200, json: { files: entries.slice(0, 2), next_page_token: 'same' } })));
  got = await listAll(api, 'env', '/workspace/openut', () => false);
  assert.equal(got.complete, false);
  assert.equal(got.entries.length, 2);
  assert.match(got.error, /page_token/);
  let n = 0;
  ({ api } = lister(() => ({ ok: true, http: 200, json: { files: entries.slice(0, 2), next_page_token: `t${(n += 1)}` } })));
  got = await listAll(api, 'env', '/workspace/openut', () => false);
  assert.equal(got.complete, false);
  assert.equal(got.pages, 2);
  // An error, too many pages, and the deadline.
  ({ api } = lister((token) => (token ? { ok: false, http: 400, error: '400: Unknown parameter page_token' } : pages(token))));
  got = await listAll(api, 'env', '/workspace/openut', () => false);
  assert.deepEqual([got.complete, got.http, got.entries.length], [false, 400, 2]);
  let k = 0;
  ({ api } = lister(() => {
    k += 1;
    return { ok: true, http: 200, json: { files: [{ path: `p${k}`, type: 'FILE' }], next_page_token: `t${k}` } };
  }));
  got = await listAll(api, 'env', '/workspace/openut', () => false);
  assert.deepEqual([got.complete, got.pages], [false, MAX_LIST_PAGES]);
  ({ api, asked } = lister(pages));
  got = await listAll(api, 'env', '/workspace/openut', () => true);
  assert.deepEqual([got.complete, asked.length], [false, 0]);
});

test('a tar archive is read: ustar, pax and GNU long names, links and folders', () => {
  const long = `workspace/openut/docs/guide/${'n'.repeat(120)}.md`;
  const tar = makeTar([
    { name: 'workspace/openut/docs/guide/', type: '5' },
    { name: 'workspace/openut/docs/guide/about.md', data: GUIDE },
    { name: 'PaxHeaders/x', type: 'x', data: paxPath(long) },
    { name: 'workspace/openut/docs/guide/nnnn', data: 'long' },
    { name: '././@LongLink', type: 'L', data: `${long.replace('.md', '2.md')}\0` },
    { name: 'cut', data: 'gnu' },
    { name: 'workspace/openut/docs/guide/link.md', type: '2', linkname: '/etc/passwd' },
  ]);
  const { entries, error } = parseTar(tar);
  assert.equal(error, undefined);
  assert.deepEqual(entries.map((e) => [e.name, e.kind, e.data?.toString() ?? null]), [
    ['workspace/openut/docs/guide/', 'dir', null],
    ['workspace/openut/docs/guide/about.md', 'file', GUIDE],
    [long, 'file', 'long'],
    [long.replace('.md', '2.md'), 'file', 'gnu'],
    ['workspace/openut/docs/guide/link.md', 'link', null],
  ]);
  // Not a tar archive, cut short, or without its end.
  assert.match(parseTar(Buffer.from(JSON.stringify({ error: { code: 500 } }).padEnd(600, ' '))).error, /見出しが正しくない/);
  assert.match(parseTar(tar.subarray(0, 1030)).error, /途中で切れている/);
  assert.match(parseTar(tar.subarray(0, tar.length - 1024)).error, /終わりの印がない/);
  assert.deepEqual(parseTar(Buffer.alloc(1024)), { entries: [] });
});

test('the names of a tar archive are made relative to the repository', () => {
  const dir = 'docs/guide';
  assert.deepEqual(tarRelatives(['workspace/openut/docs/guide/', 'workspace/openut/docs/guide/a.md', '/workspace/openut/docs/guide/s/b.md'], dir), [null, 'docs/guide/a.md', 'docs/guide/s/b.md']);
  assert.deepEqual(tarRelatives(['docs/guide/a.md'], dir), ['docs/guide/a.md']);
  assert.deepEqual(tarRelatives(['guide/', 'guide/a.md'], dir), [null, 'docs/guide/a.md']);
  assert.deepEqual(tarRelatives(['./', './a.md', 'b.md'], dir), [null, 'docs/guide/a.md', 'docs/guide/b.md']);
  // A name that climbs out stays out of scope.
  const [up] = tarRelatives(['../../src/main.rs'], dir);
  assert.ok(!isInScope(up), up);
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
  assert.equal(redact(`a ${KEY} b ${SALT}`, KEY, SALT, ''), 'a *** b ***');
});

test('the record of thinking says what was refused', () => {
  const thinking = (http, error) => ({ thinking: { key: 'thinking', create: { http, error }, pollErrors: [], rateSeen: [] } });
  const row2 = (results) => verdicts(results).find(([n]) => n === '2')[2];
  assert.match(row2(thinking(400, describeError(400, GENERATION_CONFIG_400))), /^この形（`generation_config` の `thinking_level`）では指定できなかった: `generation_config` そのものを知らない項目として断られた（.*）。`thinking_level` が断られたのかは、これでは分からない$/);
  assert.equal(row2(thinking(400, '400: thinking_level is not supported')), 'この形（`generation_config` の `thinking_level`）では断られた（400: thinking_level is not supported）');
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

test('a full run: four probes, only the guide is taken out, nothing leaks the key or its hash', async () => {
  const api = fakeApi({
    statusOf: { budget: 'incomplete' },
    createStatus: { thinking: () => json(400, GENERATION_CONFIG_400) },
    sandboxKey: OTHER_KEY,
  });
  const { results, summary, summaryFile, outDir, files, everything, ok } = await probeRun(api);
  try {
    assert.equal(ok, true);
    assert.deepEqual(api.created, ['write', 'offline', 'budget']);
    assert.equal(results.thinking.create.http, 400);
    assert.equal(results.write.status, 'completed');
    assert.equal(results.budget.status, 'incomplete');
    // Only the new guide was taken out, from the tar archive; README.md is unchanged and docs/design is out of scope.
    assert.deepEqual(results.write.files.extracted.map((f) => [f.rel, f.state]), [['docs/guide/about.md', '追加']]);
    assert.deepEqual(results.write.files.outOfScope, []);
    assert.equal(results.write.files.guide.method, 'tar');
    assert.equal(results.write.files.guide.fallback, undefined);
    assert.equal(readFileSync(join(outDir, 'extracted', 'docs', 'guide', 'about.md'), 'utf8'), GUIDE);
    // The listing was read to the end, page by page.
    assert.deepEqual(results.write.files.listing, { pages: 3, pageSizes: [2, 2, 1], entries: 5, files: 3, complete: true, error: undefined });
    const pageTokens = api.calls.filter((c) => c.url.pathname.endsWith('/env-write/files/workspace/openut') && !c.url.searchParams.has('alt')).map((c) => c.url.searchParams.get('page_token'));
    assert.deepEqual(pageTokens, [null, '2', '4']);
    assert.ok(files.includes('write.json') && files.includes('summary.md'));
    // Every sandbox is deleted at the end.
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), [
      '/v1beta/environments/env-write',
      '/v1beta/environments/env-offline',
      '/v1beta/environments/env-budget',
    ]);
    // The key goes in a header only; neither it nor the hashes are written anywhere.
    for (const call of api.calls) {
      assert.ok(!call.url.toString().includes(KEY));
      assert.ok(!(call.body ?? '').includes(KEY));
    }
    assert.ok(!everything.includes(KEY));
    for (const probe of ['write', 'offline']) {
      assert.match(api.salts[probe], /^[0-9a-f]{32}$/);
      assert.ok(!everything.includes(keyDigest(api.salts[probe], OTHER_KEY)), probe);
      assert.ok(!everything.includes(keyDigest(api.salts[probe], KEY)), probe);
    }
    // One salt for the whole run.
    assert.equal(api.salts.write, api.salts.offline);
    assert.equal(summaryFile, summary);
    assert.ok(!files.includes('summary.md.tmp'));
    assert.match(summary, /\| 1 \| 無料のキーで Hydrogen のエージェントが動くか \| はい（write: completed/);
    assert.match(summary, /\| 2 \| .* \| この形（`generation_config` の `thinking_level`）では指定できなかった: .*Unknown parameter 'generation_config'/);
    assert.match(summary, /GitHub の読み取りだけ: 写せた（3 個、HEAD abcdef1）。書けた。届いた先: github\.com 200、example\.com つながらない/);
    assert.match(summary, /\| 4 \| .* \| README\.md は 1 本だけ、docs\/guide\/ は tar で取り出した（\d+ バイト、2 項目。tar の項目名の例: `workspace\/openut\/docs\/guide\/`、`workspace\/openut\/docs\/guide\/about\.md`）。取り出したもの: docs\/guide\/about\.md（追加、\d+ バイト）。範囲の外の変更（大きさで比べた。取り出さない）: なし（一覧は最後まで読んだ: 3 ページ、ファイル 3 個） \|/);
    assert.match(summary, /上限 5000 で止まるか: はい（状態 incomplete、合計 1234）/);
    assert.match(summary, /\| 6 \| .* \| 当たらなかった。上限の情報のヘッダー: write\/get: \{"x-ratelimit-remaining":"9"\}/);
    assert.match(summary, /\| 7 \| .* \| GitHub の読み取りだけ: こちらのキーとは違う値（長さ 39、Google の API キーの形（AIza で始まる 39 字））<br>通信なし: こちらのキーとは違う値（.*）<br>取り出したファイルにキーの値: 含まれていなかった（変わったファイル 1 本を調べた） \|/);
    assert.match(summary, /`DOCS_APP_PRIVATE_KEY` あり、`DOCS_APP_ID` あり（数字）/);
    assert.match(summary, /# OpenUT について/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the key in the sandbox is ours: said so, and a guide that holds it is dropped', async () => {
  const api = fakeApi({ sandboxKey: KEY, guide: { 'about.md': GUIDE, 'leak.md': `key: ${KEY}\n` }, report: `used ${KEY}\n` });
  const { results, summary, everything, outDir } = await probeRun(api, { PROBES: 'write' });
  try {
    assert.deepEqual(results.write.sandboxKey, { state: 'set', length: String(KEY.length), form: 'other', match: 'same' });
    assert.deepEqual(results.write.files.extracted.map((f) => [f.rel, f.state]), [
      ['docs/guide/about.md', '追加'],
      ['docs/guide/leak.md', 'キーの値が含まれていたので、捨てた'],
    ]);
    assert.deepEqual(readdirSync(join(outDir, 'extracted', 'docs', 'guide')), ['about.md']);
    assert.equal(results.write.keyInReport, true);
    assert.ok(!everything.includes(KEY));
    assert.ok(!everything.includes(keyDigest(api.salts.write, KEY)));
    assert.match(summary, /\| 7 \| .* \| GitHub の読み取りだけ: \*\*こちらのキーと同じ値\*\*（長さ 19、ほかの形）<br>通信なし: 確かめていない（この回では選ばなかった）<br>取り出したファイルにキーの値: \*\*含まれていた\*\*: docs\/guide\/leak\.md（捨てた）。エージェントの報告（report\.md）に含まれていた（要約では伏せた） \|/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('a sandbox that cannot hash, and one without the variable', async () => {
  let api = fakeApi({ sandboxKey: OTHER_KEY, digestText: 'no_tool\n' });
  let { summary, outDir } = await probeRun(api, { PROBES: 'write' });
  rmSync(outDir, { recursive: true, force: true });
  assert.match(summary, /GitHub の読み取りだけ: こちらのキーと比べられなかった（サンドボックスにハッシュを取る道具がない）（長さ 39/);
  api = fakeApi();
  ({ summary, outDir } = await probeRun(api, { PROBES: 'write' }));
  rmSync(outDir, { recursive: true, force: true });
  assert.match(summary, /\| 7 \| .* \| GitHub の読み取りだけ: ない<br>/);
  // The hash is not asked for when there is no variable.
  assert.ok(!api.calls.some((c) => c.url.pathname.endsWith('key-digest.txt')));
});

test('a listing whose page_token is not taken: the files not seen are not called deleted', async () => {
  // As in the first run (#280): the first page only, README.md not in it.
  const listing = [
    { path: 'workspace/openut/docs/design/a.md', type: 'FILE', size_bytes: '7' },
    { path: 'workspace/openut/.git/HEAD', type: 'FILE', size_bytes: '99' },
    { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
  ];
  const api = fakeApi({ listing, pageSize: 2, ignorePageToken: true });
  const { results, summary, outDir } = await probeRun(api, { PROBES: 'write' });
  try {
    assert.deepEqual(results.write.files.extracted.map((f) => [f.rel, f.state]), [['docs/guide/about.md', '追加']]);
    assert.deepEqual(results.write.files.outOfScope, []);
    assert.equal(results.write.files.listing.complete, false);
    assert.match(summary, /範囲の外の変更（大きさで比べた。取り出さない）: なし（一覧は途中まで: 2 ページ、ファイル 1 個。前のページと同じ中身が返ったので、続きを読めない（`page_token` が効いていない）。一覧にないファイルを削除とは言わない）/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the tar archive cannot be had: docs/guide/ is taken from its listing, one file at a time', async () => {
  const guide = { 'about.md': GUIDE, 'setup/pairing.md': '# ペアリング\n' };
  const listing = [
    ...DEFAULT_LISTING,
    { path: 'workspace/openut/docs/guide/setup/pairing.md', type: 'FILE', size_bytes: '17' },
  ];
  const api = fakeApi({ guide, listing, pageSize: 10, tarStatus: () => json(400, { error: { code: 400, message: 'recursive download is not supported' } }) });
  const { results, summary, outDir } = await probeRun(api, { PROBES: 'write' });
  try {
    assert.deepEqual(results.write.files.extracted.map((f) => [f.rel, f.state]), [
      ['docs/guide/about.md', '追加'],
      ['docs/guide/setup/pairing.md', '追加'],
    ]);
    assert.equal(results.write.files.guide.fallback, true);
    assert.equal(results.write.files.guide.complete, true);
    assert.equal(readFileSync(join(outDir, 'extracted', 'docs', 'guide', 'setup', 'pairing.md'), 'utf8'), '# ペアリング\n');
    assert.match(summary, /docs\/guide\/ は tar では取り出せなかった（400: recursive download is not supported）。代わりに、一覧から 1 本ずつ取り出した。/);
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
    listing: [
      { path: 'workspace/openut/README.md', type: 'FILE', size_bytes: '7' },
      { path: 'workspace/openut/docs/design/a.md', type: 'FILE', size_bytes: '8' },
    ],
    guide: null,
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
    assert.equal(results.write.files.guide.missing, true);
    assert.deepEqual(results.write.files.outOfScope, [{ rel: 'docs/design/a.md', state: '変更（大きさが違う）' }]);
    assert.match(summary, /docs\/guide\/ は ない（tar を頼んで 404）。取り出したもの: なし。範囲の外の変更（大きさで比べた。取り出さない）: docs\/design\/a\.md（変更（大きさが違う））/);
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

test('runs that never end and slow requests: the script ends in time and writes the summary', async () => {
  const api = fakeApi({ statusOf: { thinking: 'in_progress', write: 'in_progress', offline: 'in_progress', budget: 'in_progress' }, sandboxKey: OTHER_KEY });
  // Every request takes as long as it may.
  const { results, summary, summaryFile, elapsedMs, outDir } = await probeRun(api, { WRITE_MAX_MINUTES: '35' }, { requestMs: REQUEST_TIMEOUT_MS });
  try {
    assert.ok(elapsedMs <= WORST_CASE_MINUTES * 60_000, `${elapsedMs / 60_000} min`);
    assert.equal(summaryFile, summary);
    for (const key of ['thinking', 'write', 'offline', 'budget']) {
      const r = results[key];
      assert.ok(r.timedOut || /全体の時間の上限/.test(r.skipped ?? ''), key);
    }
    assert.equal(results.thinking.timedOut, true);
    assert.equal(results.thinking.cutByRun, undefined);
    assert.equal(results.write.timedOut, true);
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

test('after the deadline, files are taken out for CLEANUP_MINUTES at most', async () => {
  // No tar archive, so docs/guide/ is taken out one file at a time.
  const names = Array.from({ length: 15 }, (_, i) => `g${i}.md`);
  const guide = Object.fromEntries(names.map((n) => [n, 'guide']));
  const listing = names.map((n) => ({ path: `workspace/openut/docs/guide/${n}`, type: 'FILE', size_bytes: '5' }));
  const api = fakeApi({ statusOf: { write: 'in_progress' }, guide, listing, pageSize: 100, sandboxKey: OTHER_KEY, tarStatus: () => json(500, { error: { code: 500, message: 'tar failed' } }) });
  // Only write, for the whole hour, so that it is cut at the deadline of the run; every request takes as long as it may.
  const { results, summary, elapsedMs, outDir } = await probeRun(api, { PROBES: 'write', WRITE_MAX_MINUTES: '60' }, { requestMs: REQUEST_TIMEOUT_MS });
  try {
    assert.equal(results.write.timedOut, true);
    assert.equal(results.write.cancel, 'ok');
    assert.ok(elapsedMs <= WORST_CASE_MINUTES * 60_000, `${elapsedMs / 60_000} min`);
    const states = results.write.files.extracted.map((f) => f.state);
    const skipped = states.filter((x) => x === '取り出していない（全体の時間の上限を過ぎたので、取り出さなかった）');
    assert.ok(skipped.length > 0 && skipped.length < names.length, states.join(' / '));
    // Not all of docs/guide/ was seen, so nothing in it is called deleted, and the listing of the whole tree is not started.
    assert.equal(results.write.files.guide.complete, false);
    assert.equal(results.write.files.listing.complete, false);
    assert.equal(results.write.files.listing.pages, 0);
    assert.match(summary, /待ち切れずに取り消した/);
    assert.match(summary, /取り出していない（全体の時間の上限を過ぎたので、取り出さなかった）/);
    assert.match(summary, /一覧から 1 本ずつ取り出そうとしたが、そろわなかった/);
    assert.deepEqual(api.calls.filter((c) => c.method === 'DELETE').map((c) => c.url.pathname), ['/v1beta/environments/env-write']);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test('the summary is on disk before a probe ends, so a stopped step still has one', async () => {
  const api = fakeApi();
  const seen = [];
  const watching = {
    ...api,
    fetchImpl: async (url, init, { outDir }) => {
      if (init.method === 'POST' && new URL(url).pathname === '/v1beta/interactions') seen.push(readFileSync(join(outDir, 'summary.md'), 'utf8'));
      return api.fetchImpl(url, init);
    },
  };
  const { outDir } = await probeRun(watching, { PROBES: 'all' });
  try {
    assert.equal(seen.length, 4);
    assert.match(seen[0], /## thinking: [\s\S]*結果なし: この項目の途中でスクリプトが止まった/);
    assert.match(seen[0], /## write: [\s\S]*結果なし: スクリプトがこの項目より前で止まったので、呼んでいない/);
    // While offline runs, thinking and write are already in it.
    assert.match(seen[2], /## write: [\s\S]*- 状態: completed/);
    assert.match(seen[2], /## offline: [\s\S]*結果なし: この項目の途中でスクリプトが止まった/);
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});
