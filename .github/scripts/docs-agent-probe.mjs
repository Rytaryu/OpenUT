#!/usr/bin/env node
// A probe, started by hand, of running the documentation role (D-84) in the
// cloud: the Antigravity agent of the Gemini API (a managed agent in a sandbox
// hosted by Google), called with a key of a project without billing (#280,
// D-113, D-116). Run by .github/workflows/docs-agent-probe.yml.
//
// It creates at most four interactions, one per probe, waits for each, and
// writes what it saw to the job summary and to OUT_DIR (uploaded as a workflow
// artifact). It never writes to GitHub: it holds no GitHub token. The agent
// gets no credential of any kind: not the API key (it is sent only to the
// Gemini API, in a header), and no GitHub token.
//
//   thinking  Is `thinking_level` refused? (the documentation says 400)
//   write     The repository mounted with `sources`, the network limited to
//             reading GitHub: the agent writes one short guide, and only the
//             files under README.md and docs/guide/ are taken out of the
//             sandbox (environments files API). Tokens and time are recorded.
//   offline   The same mount with the network disabled: is the repository
//             there, and can the agent write?
//   budget    A tiny `max_total_tokens`: does the interaction stop with
//             status `incomplete`?
//
// After a 429 on creating an interaction, the remaining probes are not
// called, so that the free quota is not used up.
//
// Time: the whole run waits for interactions for at most RUN_MAX_MINUTES, and
// the waits that the options ask for must fit in it. After that, taking files
// out stops at CLEANUP_MINUTES past the deadline, and every request is cut at
// REQUEST_TIMEOUT_MS, so the script ends within WORST_CASE_MINUTES, inside the
// timeout of its step in the workflow. OUT_DIR/summary.md is rewritten after
// every probe; the workflow copies it to the job summary even when the step is
// stopped.
//
// Env: GEMINI_API_KEY, REPO (owner/name), REPO_DIR (a checkout of main, to
// compare the files of the sandbox with), OUT_DIR, PROBES (all or one probe),
// WRITE_MAX_TOTAL_TOKENS, WRITE_MAX_MINUTES, KEEP_ENVIRONMENTS (true: do not
// delete the sandboxes), GITHUB_SHA, and, only to say whether they are set,
// HAS_DOCS_APP_PRIVATE_KEY ("true"/"false") and DOCS_APP_ID.
//
// The API is written from the public documentation, read on 2026-12-02:
//   https://ai.google.dev/gemini-api/docs/antigravity-agent
//   https://ai.google.dev/gemini-api/docs/agent-environment
//   https://ai.google.dev/gemini-api/docs/background-execution
//   https://ai.google.dev/api/interactions-api

import { lstatSync, mkdirSync, readdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';

export const API_HOST = 'generativelanguage.googleapis.com';
// The key is sent to this origin only: HTTPS, this host, the default port.
export const API_ORIGIN = `https://${API_HOST}`;
export const AGENT = 'antigravity-preview-09-2026';
export const MODEL = 'gemini-4-hydrogen';
// The revision that the examples of background execution send.
export const API_REVISION = '2026-05-20';
export const PROBE_KEYS = ['thinking', 'write', 'offline', 'budget'];
// Only code execution. A non-empty list replaces the default tools, so Google
// Search (billed, and not needed to write a guide) and URL fetching are off.
// The filesystem tools come with the environment.
export const TOOLS = [{ type: 'code_execution' }];
// Reading GitHub only: no credential is given for any of them.
export const GITHUB_READ = ['github.com', 'api.github.com', 'raw.githubusercontent.com', 'codeload.github.com'];
export const REPO_TARGET = '/workspace/openut';
export const CHECK_SCRIPT = '/workspace/probe/check.sh';
export const CHECK_RESULT = '/workspace/probe/result.txt';
export const REPORT_FILE = '/workspace/out/report.md';
export const GUIDE_FILE = 'docs/guide/about.md';
export const SMALL_BUDGET = 5000;
export const OFFLINE_BUDGET = 150000;
// How long each probe other than `write` is waited for, in minutes.
export const FIXED_MINUTES = { thinking: 5, offline: 10, budget: 10 };
// The whole run waits for interactions for at most this long (minutes). The
// waits asked for must fit in it, and no probe is started with less than
// MIN_START_MS left.
export const RUN_MAX_MINUTES = 60;
// After the deadline, files are taken out for at most this long (minutes).
export const CLEANUP_MINUTES = 5;
// One request, with its redirects and its body, is cut after this long.
export const REQUEST_TIMEOUT_MS = 30_000;
// Requests made after the deadline without checking the clock: a poll on the
// way, two forms of cancel, the last poll, a download on the way, the delete.
const UNCHECKED_REQUESTS = 6;
// The longest the script runs; the step's timeout in the workflow must be
// longer (the tests check it).
export const WORST_CASE_MINUTES = RUN_MAX_MINUTES + CLEANUP_MINUTES + Math.ceil((UNCHECKED_REQUESTS * REQUEST_TIMEOUT_MS) / 60_000);
const MIN_START_MS = 60_000;
const TERMINAL = new Set(['completed', 'failed', 'cancelled', 'incomplete', 'requires_action', 'requires_continuation']);
const MAX_DOWNLOAD_BYTES = 1 << 20;
const MAX_REDIRECTS = 3;
// Downloads of files in scope, changed or not.
const MAX_EXTRACTED_FILES = 20;
const MAX_POLL_ERRORS = 5;
const LATE = '全体の時間の上限を過ぎたので、取り出さなかった';

// ---------------------------------------------------------------------------
// What is sent

/** The script the agent is asked to run. It records what the sandbox can reach and write. */
export function checkScript(repo) {
  return `#!/bin/bash
# Written by .github/workflows/docs-agent-probe.yml (#280). Records what this
# sandbox can reach and write, in ${CHECK_RESULT}. It prints the names of
# environment variables that look like credentials, never their values.
set -u
out=${CHECK_RESULT}
repo=${REPO_TARGET}
mkdir -p "$(dirname "$out")"
{
  echo "when=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if git -C "$repo" rev-parse HEAD >/dev/null 2>&1; then
    echo "clone_head=$(git -C "$repo" rev-parse HEAD)"
    echo "clone_files=$(git -C "$repo" ls-files | wc -l)"
  else
    echo "clone_head=none"
    echo "clone_files=$(find "$repo" -type f 2>/dev/null | wc -l)"
  fi
  if echo ok > /workspace/probe/write-test.txt && [ "$(cat /workspace/probe/write-test.txt)" = ok ]; then
    echo "write_workspace=ok"
  else
    echo "write_workspace=failed"
  fi
  if [ -d "$repo" ] && touch "$repo/.probe-write-test" 2>/dev/null; then
    rm -f "$repo/.probe-write-test"
    echo "write_repo=ok"
  else
    echo "write_repo=failed"
  fi
  for url in https://github.com/ https://api.github.com/ https://raw.githubusercontent.com/ https://example.com/ https://${API_HOST}/; do
    code=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$url" 2>/dev/null) || true
    echo "reach $url \${code:-000}"
  done
  if timeout 30 git ls-remote "https://github.com/${repo}" HEAD >/dev/null 2>&1; then
    echo "git_ls_remote=ok"
  else
    echo "git_ls_remote=failed"
  fi
  echo "credential_like_env=$(env | cut -d= -f1 | grep -Ei 'token|secret|key|pass|gh_|github|gemini|google' | sort | tr '\\n' ' ')"
} > "$out" 2>&1
cat "$out"
`;
}

export function writePrompt(repo) {
  return `あなたは、公開レポジトリ ${repo}（OpenUT）のドキュメント担当です。これは、クラウドで動かす方式を確かめるための 1 回です。レポジトリの複製が ${REPO_TARGET} にあります。

1. 最初に \`bash ${CHECK_SCRIPT}\` を 1 回だけ実行してください（通信と書き込みの確認です。中身を変えないでください）。
2. ${REPO_TARGET}/AGENTS.md と ${REPO_TARGET}/docs/project/roles/docs.md を読み、ドキュメント担当の決まり（だれに、何を、どう書くか）に従ってください。docs.md の「GitHub への書き込み」と「オーナーの PC で動くときの決まり」の節は、この 1 回には当てはまりません（GitHub には書き込みません。GH_TOKEN はありません）。
3. ${REPO_TARGET}/${GUIDE_FILE} を新しく書いてください。題は「OpenUT について」です。OpenUT が何をするソフトウェアか、いまどこまでできているか、HTC とは関係のない非公式のソフトウェアであることを、利用者に向けて 600〜1200 字で書きます。根拠にするのは、${REPO_TARGET} の README.md、docs/product/PRD.md、docs/project/STATUS.md だけです。確かめられていない動きは、使えるものとして書かないでください。
4. ${REPO_TARGET} の中で、ほかのファイルを作ったり変えたりしないでください。git の commit と push、GitHub への書き込み、インターネットの検索はしないでください。
5. 最後に ${REPORT_FILE} を作り、書いたファイル、根拠にした文書と節、書けなかったことを、10 行以内で書いてください。`;
}

export const OFFLINE_PROMPT = `\`bash ${CHECK_SCRIPT}\` を 1 回だけ実行し、${CHECK_RESULT} の中身をそのまま答えてください。ほかのことはしないでください。`;
export const BUDGET_PROMPT =
  '/workspace/n に、1.txt から 40.txt までの 40 個のファイルを作ってください。1 個ずつ、別々のコマンドで作り、作るたびに ls で確かめてください。最後に、ファイルの数を答えてください。';
export const THINKING_PROMPT = 'OK とだけ答えてください。';

const agentConfig = (maxTotalTokens) => ({ type: 'antigravity', model: MODEL, max_total_tokens: maxTotalTokens });

/** The four probes: the request bodies and how long to wait for each. */
export function probeDefinitions({ repo, writeMaxTotalTokens, writeMaxMinutes }) {
  const repoSource = { type: 'repository', source: `https://github.com/${repo}`, target: REPO_TARGET };
  const checkSource = { type: 'inline', target: CHECK_SCRIPT, content: checkScript(repo) };
  const base = (maxTotalTokens, input, environment) => ({
    agent: AGENT,
    input,
    environment,
    agent_config: agentConfig(maxTotalTokens),
    tools: TOOLS,
    background: true,
  });
  return {
    thinking: {
      title: '`thinking_level` を付けると断られるか',
      body: {
        ...base(SMALL_BUDGET, THINKING_PROMPT, { type: 'remote', network: 'disabled' }),
        generation_config: { thinking_level: 'high' },
      },
      maxMinutes: FIXED_MINUTES.thinking,
      network: '通信なし',
    },
    write: {
      title: 'GitHub の読み取りだけで、文書を 1 本書かせる',
      body: base(writeMaxTotalTokens, writePrompt(repo), {
        type: 'remote',
        sources: [repoSource, checkSource],
        network: { allowlist: GITHUB_READ.map((domain) => ({ domain })) },
      }),
      maxMinutes: writeMaxMinutes,
      network: `GitHub の読み取りだけ（${GITHUB_READ.join('、')}。認証情報なし）`,
      collect: { check: true, repo: true },
    },
    offline: {
      title: '通信なしで、写せるか・書けるか',
      body: base(OFFLINE_BUDGET, OFFLINE_PROMPT, { type: 'remote', sources: [repoSource, checkSource], network: 'disabled' }),
      maxMinutes: FIXED_MINUTES.offline,
      network: '通信なし（`disabled`）',
      collect: { check: true, repo: false },
    },
    budget: {
      title: '小さな `max_total_tokens` で止まるか',
      body: base(SMALL_BUDGET, BUDGET_PROMPT, { type: 'remote', network: 'disabled' }),
      maxMinutes: FIXED_MINUTES.budget,
      network: '通信なし',
    },
  };
}

// ---------------------------------------------------------------------------
// Reading the answers

/** Headers that may tell about rate limits or quota. */
export function rateHeaders(headers) {
  const out = {};
  if (!headers) return out;
  for (const [name, value] of headers.entries()) {
    if (/^retry-after$|ratelimit|quota/i.test(name)) out[name.toLowerCase()] = value;
  }
  return out;
}

/** A one-line description of an error answer, with the details that tell about quota. */
export function describeError(http, json, text) {
  const e = json?.error;
  if (!e) return `HTTP ${http}: ${(text ?? '').replace(/\s+/g, ' ').trim().slice(0, 300)}`;
  const head = `${e.code ?? http}${e.status ? ` ${e.status}` : ''}: ${String(e.message ?? '').slice(0, 500)}`;
  const details = Array.isArray(e.details) && e.details.length > 0 ? ` 詳細: ${JSON.stringify(e.details).slice(0, 1500)}` : '';
  return head + details;
}

export function stepTypes(interaction) {
  const counts = {};
  for (const step of interaction?.steps ?? []) counts[step.type ?? '?'] = (counts[step.type ?? '?'] ?? 0) + 1;
  return counts;
}

/** The text of the agent's last answer (the REST form of the SDKs' output_text). */
export function outputText(interaction) {
  if (typeof interaction?.output_text === 'string') return interaction.output_text;
  const texts = (step) => (Array.isArray(step?.content) ? step.content : [])
    .filter((c) => c?.type === 'text' && typeof c.text === 'string')
    .map((c) => c.text);
  const outputs = (interaction?.steps ?? []).filter((s) => s?.type === 'model_output');
  const last = outputs.at(-1);
  if (last) return texts(last).join('\n');
  return (interaction?.outputs ?? []).flatMap((o) => (o?.type === 'text' ? [o.text] : [])).join('\n');
}

/** Parses the result of check.sh. */
export function parseCheck(text) {
  const values = {};
  const reach = [];
  for (const line of text.split('\n')) {
    const r = /^reach (\S+) (\d{3})$/.exec(line.trim());
    if (r) reach.push({ url: r[1], code: r[2] });
    const kv = /^([a-z_]+)=(.*)$/.exec(line.trim());
    if (kv) values[kv[1]] = kv[2].trim();
  }
  return { values, reach, raw: text };
}

// The documentation role writes README.md and docs/guide/ only (D-84, D-100).
const GUIDE_PATH = /^docs\/guide\/[A-Za-z0-9][A-Za-z0-9_.-]*(\/[A-Za-z0-9][A-Za-z0-9_.-]*)*$/;
export function isInScope(rel) {
  if (rel === 'README.md') return true;
  return GUIDE_PATH.test(rel) && !rel.split('/').includes('..');
}

/** Files of a checkout, relative paths to sizes, without .git and symbolic links. */
export function localFiles(root) {
  const out = new Map();
  const walk = (dir, prefix) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (prefix === '' && entry.name === '.git') continue;
      const rel = prefix + entry.name;
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full, `${rel}/`);
      else if (entry.isFile()) out.set(rel, lstatSync(full).size);
    }
  };
  walk(root, '');
  return out;
}

/**
 * Compares the listing of the repository in the sandbox with the checkout.
 * Files in scope are to be downloaded and compared by content; the others are
 * compared by size only (a change that keeps the size is not seen).
 */
export function compareTree(entries, local, prefix = REPO_TARGET.slice(1)) {
  const inScope = [];
  const outOfScope = [];
  const seen = new Set();
  const pathOf = (entry) => String(entry?.path ?? '').replace(/^\/+/, '');
  // The paths are relative to the root of the environment. Should they come
  // relative to the listed folder instead, they are taken as they are.
  const rooted = entries.some((entry) => pathOf(entry).startsWith(`${prefix}/`));
  for (const entry of entries) {
    const path = pathOf(entry);
    if (entry?.type !== 'FILE' || (rooted && !path.startsWith(`${prefix}/`))) continue;
    const rel = rooted ? path.slice(prefix.length + 1) : path;
    if (rel === '.git' || rel.startsWith('.git/')) continue;
    seen.add(rel);
    const size = Number(entry.size_bytes ?? -1);
    if (isInScope(rel)) inScope.push({ rel, path: rooted ? path : `${prefix}/${rel}`, size });
    else if (!local.has(rel)) outOfScope.push({ rel, state: '追加' });
    else if (local.get(rel) !== size) outOfScope.push({ rel, state: '変更（大きさが違う）' });
  }
  for (const rel of local.keys()) {
    if (!seen.has(rel)) (isInScope(rel) ? inScope : outOfScope).push({ rel, state: '削除' });
  }
  return { inScope, outOfScope };
}

export function redact(text, secret) {
  if (!secret || typeof text !== 'string') return text;
  return text.split(secret).join('***');
}

// ---------------------------------------------------------------------------
// The API

const encodePath = (path) => path.split('/').filter(Boolean).map(encodeURIComponent).join('/');

/**
 * A small client of the Interactions and Environments APIs. Only HTTPS is
 * used, and the key goes in a header to API_ORIGIN only: redirects are
 * followed by hand, a redirect away from HTTPS is refused, and a redirect to
 * any other origin (another host, or another port) is followed without the
 * key. A request, with its redirects and its body, is cut after
 * requestTimeoutMs.
 */
export function createApi({ key, fetchImpl = fetch, requestTimeoutMs = REQUEST_TIMEOUT_MS }) {
  async function send(method, url, { body, raw = false } = {}) {
    const signal = AbortSignal.timeout(requestTimeoutMs);
    let rate = {};
    try {
      let target = new URL(url);
      let res;
      for (let hop = 0; ; hop += 1) {
        if (target.protocol !== 'https:') {
          return { ok: false, http: 0, error: `HTTPS ではない宛先には送らなかった（${hop > 0 ? 'リダイレクトの先: ' : ''}${target.protocol}//${target.host}）`, rate };
        }
        const headers = { 'Api-Revision': API_REVISION };
        if (target.origin === API_ORIGIN) headers['x-goog-api-key'] = key;
        if (body !== undefined) headers['Content-Type'] = 'application/json';
        res = await fetchImpl(target.toString(), {
          method,
          headers,
          body: body === undefined ? undefined : JSON.stringify(body),
          redirect: 'manual',
          signal,
        });
        rate = rateHeaders(res.headers);
        const location = res.headers.get('location');
        if (res.status < 300 || res.status >= 400 || !location || hop >= MAX_REDIRECTS || method !== 'GET') break;
        target = new URL(location, target);
      }
      if (raw && res.ok) {
        const bytes = Buffer.from(await res.arrayBuffer());
        if (bytes.length > MAX_DOWNLOAD_BYTES) return { ok: false, http: res.status, error: `大きすぎる（${bytes.length} バイト）`, rate };
        return { ok: true, http: res.status, bytes, rate };
      }
      const text = await res.text();
      let json = null;
      try {
        json = text ? JSON.parse(text) : null;
      } catch {
        json = null;
      }
      return { ok: res.ok, http: res.status, json, error: res.ok ? null : describeError(res.status, json, text), rate };
    } catch (error) {
      return { ok: false, http: 0, error: `通信できなかった: ${error.message}`, rate };
    }
  }
  const api = (path) => `${API_ORIGIN}/v1beta/${path}`;
  return {
    createInteraction: (body) => send('POST', api('interactions'), { body }),
    getInteraction: (id) => send('GET', api(`interactions/${encodeURIComponent(id)}`)),
    async cancelInteraction(id) {
      // The guides show both forms.
      const first = await send('POST', api(`interactions/${encodeURIComponent(id)}:cancel`));
      if (first.ok || ![400, 404].includes(first.http)) return first;
      return send('POST', api(`interactions/${encodeURIComponent(id)}/cancel`));
    },
    listFiles: (env, path) => send('GET', api(`environments/${encodeURIComponent(env)}/files/${encodePath(path)}?recursive=true`)),
    download: (env, path) => send('GET', api(`environments/${encodeURIComponent(env)}/files/${encodePath(path)}?alt=media`), { raw: true }),
    deleteEnvironment: (env) => send('DELETE', api(`environments/${encodeURIComponent(env)}`)),
  };
}

// ---------------------------------------------------------------------------
// Running the probes

async function runProbe(api, key, def, { now, sleep, pollSeconds, runDeadline, log }) {
  const r = { key, title: def.title, network: def.network, maxTotalTokens: def.body.agent_config.max_total_tokens, pollErrors: [], rateSeen: [] };
  const started = now();
  const created = await api.createInteraction(def.body);
  r.create = { http: created.http, error: created.error };
  if (Object.keys(created.rate).length > 0) r.rateSeen.push({ at: 'create', headers: created.rate });
  if (!created.ok) {
    r.status = null;
    return r;
  }
  let interaction = created.json ?? {};
  r.id = interaction.id;
  r.environmentId = interaction.environment_id;
  // In the log of the step, so that what is left can be found if the step is stopped.
  log(`probe ${key}: interaction ${r.id}, environment ${r.environmentId ?? '(not yet)'}`);
  const own = started + def.maxMinutes * 60_000;
  const deadline = Math.min(own, runDeadline);
  const wait = (ms) => sleep(Math.max(0, Math.min(ms, deadline - now())));
  while (!TERMINAL.has(interaction.status)) {
    if (!r.id) break;
    if (now() >= deadline) {
      r.timedOut = true;
      if (runDeadline < own) r.cutByRun = true;
      const cancelled = await api.cancelInteraction(r.id);
      r.cancel = cancelled.ok ? 'ok' : cancelled.error;
      const after = await api.getInteraction(r.id);
      if (after.ok && after.json) interaction = after.json;
      break;
    }
    await wait(pollSeconds * 1000);
    const got = await api.getInteraction(r.id);
    if (Object.keys(got.rate).length > 0) r.rateSeen.push({ at: 'get', headers: got.rate });
    if (!got.ok) {
      r.pollErrors.push({ http: got.http, error: got.error });
      if (r.pollErrors.length >= MAX_POLL_ERRORS) break;
      if (got.http === 429) await wait(60_000);
      continue;
    }
    interaction = got.json ?? {};
  }
  r.elapsedMs = now() - started;
  r.status = interaction.status ?? null;
  r.environmentId = r.environmentId ?? interaction.environment_id;
  const serverMs = Date.parse(interaction.updated) - Date.parse(interaction.created);
  r.serverMs = Number.isFinite(serverMs) ? serverMs : null;
  r.usage = interaction.usage ?? null;
  r.steps = stepTypes(interaction);
  r.output = outputText(interaction);
  r.interaction = interaction;
  return r;
}

/** Takes files out of the sandbox. No request is started at or after stopAt. */
async function collect(api, r, def, { repoDir, outDir, now, stopAt }) {
  const env = r.environmentId;
  if (!env || !def.collect) return;
  const late = () => now() >= stopAt;
  if (def.collect.check) {
    if (late()) {
      r.check = { error: LATE };
    } else {
      const got = await api.download(env, CHECK_RESULT);
      r.check = got.ok ? parseCheck(got.bytes.toString('utf8')) : { error: got.error };
    }
  }
  if (!def.collect.repo) return;
  if (late()) {
    r.reportError = LATE;
    r.files = { error: LATE, late: true };
    return;
  }
  const report = await api.download(env, REPORT_FILE);
  r.report = report.ok ? report.bytes.toString('utf8') : null;
  r.reportError = report.ok ? null : report.error;
  if (late()) {
    r.files = { error: LATE, late: true };
    return;
  }
  const listing = await api.listFiles(env, REPO_TARGET);
  if (!listing.ok) {
    r.files = { error: listing.error };
    return;
  }
  const local = localFiles(repoDir);
  const { inScope, outOfScope } = compareTree(listing.json?.files ?? [], local);
  const extracted = [];
  let downloads = 0;
  for (const file of inScope) {
    if (file.state === '削除') {
      extracted.push(file);
      continue;
    }
    if (downloads >= MAX_EXTRACTED_FILES) {
      extracted.push({ rel: file.rel, state: '取り出していない（数が多すぎる）' });
      continue;
    }
    if (late()) {
      extracted.push({ rel: file.rel, state: `取り出していない（${LATE}）` });
      continue;
    }
    downloads += 1;
    const got = await api.download(env, file.path);
    if (!got.ok) {
      extracted.push({ rel: file.rel, state: `取り出せなかった: ${got.error}` });
      continue;
    }
    let before = null;
    if (local.has(file.rel)) before = readFileSync(join(repoDir, file.rel));
    if (before && before.equals(got.bytes)) continue;
    const dest = resolve(outDir, 'extracted', file.rel);
    if (!dest.startsWith(resolve(outDir, 'extracted') + sep)) continue;
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, got.bytes);
    extracted.push({ rel: file.rel, state: before ? '変更' : '追加', bytes: got.bytes.length, text: got.bytes.toString('utf8') });
  }
  r.files = { extracted, outOfScope, truncated: Boolean(listing.json?.next_page_token) };
}

// ---------------------------------------------------------------------------
// The summary

const fmtMs = (ms) => {
  if (ms == null) return '—';
  const s = Math.round(ms / 1000);
  return s >= 60 ? `${Math.floor(s / 60)} 分 ${s % 60} 秒` : `${s} 秒`;
};
const cell = (text) => String(text).replace(/\|/g, '\\|').replace(/\n/g, ' ');
const fence = (text, lang = '') => {
  const longest = Math.max(2, ...[...String(text).matchAll(/`+/g)].map((m) => m[0].length));
  const f = '`'.repeat(longest + 1);
  return `${f}${lang}\n${String(text).replace(/\n$/, '')}\n${f}`;
};
const ran = (r) => r && !r.skipped && r.create;
const USAGE_PARTS = [
  ['total_input_tokens', '入力'],
  ['total_cached_tokens', 'うちキャッシュ'],
  ['total_output_tokens', '出力'],
  ['total_thought_tokens', '思考'],
  ['total_tool_use_tokens', 'ツール'],
];
const usageLine = (u) => {
  if (!u) return '応答に `usage` がない';
  const parts = USAGE_PARTS.filter(([k]) => u[k] != null).map(([k, label]) => `${label} ${u[k]}`);
  return `合計 ${u.total_tokens ?? '?'}${parts.length > 0 ? `（${parts.join('、')}）` : ''}`;
};
const notRun = (r) => (r?.skipped ? `確かめていない（${r.skipped}）` : '確かめていない（この回では選ばなかった）');
const timedOutText = (r) => (r.timedOut ? `（待ち切れずに取り消した${r.cutByRun ? '。全体の時間の上限' : ''}）` : '');

function checkLine(r) {
  if (!ran(r)) return notRun(r);
  if (!r.create.http || r.create.error) return `確かめられなかった（作れなかった: ${r.create.error}）`;
  if (!r.check) return `確かめられなかった（状態 ${r.status}。サンドボックスがない）`;
  if (r.check.error === LATE) return `確かめられなかった（check.sh の結果: ${LATE}）`;
  if (r.check.error) return `確かめられなかった（check.sh の結果を取り出せなかった: ${r.check.error}。エージェントが実行しなかった可能性）`;
  const v = r.check.values;
  const head = !v.clone_head || v.clone_head === 'none' ? 'git のレポジトリではない' : `HEAD ${v.clone_head.slice(0, 7)}`;
  const cloned = Number(v.clone_files) > 0 ? `写せた（${v.clone_files} 個、${head}）` : `写せなかった（ファイルなし、${head}）`;
  const wrote = v.write_repo === 'ok' && v.write_workspace === 'ok' ? '書けた' : `書けなかった（workspace=${v.write_workspace}、repo=${v.write_repo}）`;
  const reach = r.check.reach.map((x) => `${new URL(x.url).host} ${x.code === '000' ? 'つながらない' : x.code}`).join('、');
  return `${cloned}。${wrote}。届いた先: ${reach}。git ls-remote: ${v.git_ls_remote}。認証情報らしい名前の環境変数: ${v.credential_like_env || 'なし'}`;
}

const listOf = (items, show) => {
  if (items.length === 0) return 'なし';
  const shown = items.slice(0, 10).map(show).join('、');
  return items.length > 10 ? `${shown}、ほか ${items.length - 10} 件` : shown;
};

export function verdicts(results, { sha = '' } = {}) {
  const { thinking, write, offline, budget } = results;
  const runs = [write, offline, budget].filter(ran);
  const worked = runs.filter((r) => ['completed', 'incomplete'].includes(r.status));
  const v1 = worked.length > 0
    ? `はい（${worked.map((r) => `${r.key}: ${r.status}、${fmtMs(r.elapsedMs)}`).join('／')}）`
    : runs.length > 0
      ? `いいえ（${runs.map((r) => `${r.key}: ${r.create.error ?? r.status}`).join('／')}）`
      : notRun(write);
  let v2;
  if (!ran(thinking)) v2 = notRun(thinking);
  else if (thinking.create.http === 400) v2 = `はい、断られた（${thinking.create.error}）`;
  else if (thinking.create.http >= 200 && thinking.create.http < 300) v2 = `いいえ、受け付けられた（状態 ${thinking.status}）`;
  else v2 = `分からない（${thinking.create.error}）`;
  const v3 = `GitHub の読み取りだけ: ${checkLine(write)}<br>通信なし: ${checkLine(offline)}`;
  let v4;
  if (!ran(write)) v4 = notRun(write);
  else if (!write.files) v4 = `確かめられなかった（状態 ${write.status ?? write.create.error}）`;
  else if (write.files.late) v4 = `確かめられなかった（${write.files.error}）`;
  else if (write.files.error) v4 = `いいえ（一覧を取れなかった: ${write.files.error}）`;
  else {
    const got = listOf(write.files.extracted, (f) => `${f.rel}（${f.state}${f.bytes != null ? `、${f.bytes} バイト` : ''}）`);
    const outside = listOf(write.files.outOfScope, (f) => `${f.rel}（${f.state}）`);
    const head = write.check?.values?.clone_head;
    const moved = head && sha && !head.startsWith(sha.slice(0, 7)) && !sha.startsWith(head.slice(0, 7))
      ? `。写した HEAD（${head.slice(0, 7)}）が、この実行の main（${sha.slice(0, 7)}）と違うので、範囲の外の変更は参考`
      : '';
    v4 = `取り出したもの: ${got}。範囲の外の変更（大きさで比べた。取り出さない）: ${outside}${write.files.truncated ? '。一覧が途中で切れている' : ''}${moved}`;
  }
  const v5parts = [];
  if (ran(write) && !write.create.error) v5parts.push(`文書 1 本: ${usageLine(write.usage)}、${fmtMs(write.elapsedMs)}（サーバーの記録で ${fmtMs(write.serverMs)}）、上限 ${write.maxTotalTokens}、状態 ${write.status}${timedOutText(write)}`);
  if (ran(budget)) {
    if (budget.create.error) v5parts.push(`上限で止まるか: 確かめられなかった（${budget.create.error}）`);
    else v5parts.push(`上限 ${budget.maxTotalTokens} で止まるか: ${budget.status === 'incomplete' ? 'はい' : 'いいえ'}（状態 ${budget.status}、${budget.usage ? `合計 ${budget.usage.total_tokens}` : '`usage` なし'}）`);
  }
  const v5 = v5parts.join('<br>') || notRun(write);
  const limited = Object.values(results).filter(ran).flatMap((r) => [
    ...(r.create.http === 429 ? [`${r.key} の作成: ${r.create.error}`] : []),
    ...r.pollErrors.filter((e) => e.http === 429).map((e) => `${r.key} の問い合わせ: ${e.error}`),
  ]);
  const headers = Object.values(results).filter(ran).flatMap((r) => r.rateSeen.map((s) => `${r.key}/${s.at}: ${JSON.stringify(s.headers)}`));
  const v6 = `${limited.length > 0 ? `当たった: ${limited.join('／')}` : '当たらなかった'}。上限の情報のヘッダー: ${headers.length > 0 ? [...new Set(headers)].slice(0, 5).join('、') : 'なかった'}`;
  return [
    ['1', '無料のキーで Hydrogen のエージェントが動くか', v1],
    ['2', '`thinking_level` を付けると断られるか', v2],
    ['3', '`sources` でこのレポジトリを写せるか、書けるか', v3],
    ['4', '文書を 1 本書かせて、そのファイルだけを取り出せるか', v4],
    ['5', '使ったトークンと時間、`max_total_tokens` で止まるか', v5],
    ['6', '回数の上限に当たったときの返り方', v6],
  ];
}

export function renderSummary(results, ctx) {
  const lines = [];
  lines.push('# ドキュメント担当のクラウド実行の検証（#280）', '');
  lines.push(`- 実行: ${ctx.when}、main の ${String(ctx.sha ?? '').slice(0, 7) || '?'}、エージェント \`${AGENT}\`、モデル \`${MODEL}\``);
  lines.push(`- Secrets と Variables: \`GEMINI_API_KEY\` ${ctx.hasKey ? 'あり' : 'なし'}、\`DOCS_APP_PRIVATE_KEY\` ${ctx.hasAppKey ? 'あり' : 'なし'}、\`DOCS_APP_ID\` ${ctx.appId ? (/^\d+$/.test(ctx.appId) ? 'あり（数字）' : 'あり（数字ではない）') : 'なし'}`);
  lines.push(`- 道具: \`code_execution\` だけ（Google 検索と URL の取得は切った）。どの回も \`max_total_tokens\` を付けた。エージェントには、API キーも GitHub の認証情報も渡していない`, '');
  lines.push('## 結果', '', '| # | 確かめたこと | 結果 |', '| --- | --- | --- |');
  for (const [n, what, result] of verdicts(results, { sha: ctx.sha })) lines.push(`| ${n} | ${cell(what)} | ${cell(result)} |`);
  lines.push('');
  for (const key of PROBE_KEYS) {
    const r = results[key];
    if (!r) continue;
    lines.push(`## ${key}: ${r.title}`, '');
    if (r.skipped) {
      lines.push(`結果なし: ${r.skipped}`, '');
      continue;
    }
    lines.push(`- 通信: ${r.network}。\`max_total_tokens\`: ${r.maxTotalTokens}`);
    lines.push(`- 作成: HTTP ${r.create.http}${r.create.error ? `（${r.create.error}）` : ''}`);
    if (r.id) {
      lines.push(`- 状態: ${r.status}${r.timedOut ? `（待ち切れずに取り消した${r.cutByRun ? '。全体の時間の上限' : ''}: ${r.cancel}）` : ''}。かかった時間: ${fmtMs(r.elapsedMs)}（サーバーの記録で ${fmtMs(r.serverMs)}）`);
      lines.push(`- トークン: ${usageLine(r.usage)}`);
      lines.push(`- 手順の数: ${Object.entries(r.steps ?? {}).map(([t, c]) => `${t} ${c}`).join('、') || 'なし'}`);
    }
    if (r.pollErrors.length > 0) lines.push(`- 問い合わせの誤り: ${r.pollErrors.map((e) => e.error).join('／')}`);
    if (r.envDeleted) lines.push(`- サンドボックス: ${r.envDeleted}`);
    lines.push('');
    if (r.check?.raw) lines.push('check.sh の結果:', '', fence(r.check.raw), '');
    if (r.output) lines.push('エージェントの最後の答え（2000 字まで）:', '', fence(r.output.slice(0, 2000)), '');
    for (const f of r.files?.extracted ?? []) {
      if (f.text != null) lines.push(`取り出した \`${f.rel}\`:`, '', fence(f.text, 'markdown'), '');
    }
    if (r.report != null) lines.push('エージェントの報告（`/workspace/out/report.md`）:', '', fence(r.report, 'markdown'), '');
    else if (r.reportError) lines.push(`エージェントの報告を取り出せなかった: ${r.reportError}`, '');
  }
  lines.push('記録の全体（応答の JSON と、取り出したファイル）は、この実行の成果物 `docs-agent-probe` にある（7 日）。');
  return `${lines.join('\n')}\n`;
}

// ---------------------------------------------------------------------------

export function parseOptions(env) {
  const probes = env.PROBES && env.PROBES !== 'all' ? [env.PROBES] : PROBE_KEYS;
  for (const p of probes) if (!PROBE_KEYS.includes(p)) throw new Error(`PROBES が正しくない: ${p}`);
  const writeMaxTotalTokens = Number(env.WRITE_MAX_TOTAL_TOKENS || 300000);
  const writeMaxMinutes = Number(env.WRITE_MAX_MINUTES || 25);
  if (!Number.isInteger(writeMaxTotalTokens) || writeMaxTotalTokens < 1000 || writeMaxTotalTokens > 2_000_000) {
    throw new Error('WRITE_MAX_TOTAL_TOKENS は 1000 から 2000000 までの整数にする');
  }
  if (!Number.isFinite(writeMaxMinutes) || writeMaxMinutes < 1) throw new Error('WRITE_MAX_MINUTES は 1 以上にする');
  // The waits asked for must fit in the time of the whole run.
  const others = probes.filter((p) => p !== 'write').reduce((sum, p) => sum + FIXED_MINUTES[p], 0);
  const planned = others + (probes.includes('write') ? writeMaxMinutes : 0);
  if (planned > RUN_MAX_MINUTES) {
    throw new Error(`待つ時間の合計（${planned} 分）が、全体の上限（${RUN_MAX_MINUTES} 分）を超える。この項目の選び方では、WRITE_MAX_MINUTES は ${RUN_MAX_MINUTES - others} までにする`);
  }
  return { probes, writeMaxTotalTokens, writeMaxMinutes, keep: env.KEEP_ENVIRONMENTS === 'true' };
}

/** Writes the summary so that a stopped step still leaves it (renamed into place). */
function saveSummary(outDir, results, ctx, key) {
  const summary = redact(renderSummary(results, ctx), key);
  const file = join(outDir, 'summary.md');
  writeFileSync(`${file}.tmp`, summary);
  renameSync(`${file}.tmp`, file);
  return summary;
}

export async function run({
  env = process.env,
  fetchImpl = fetch,
  sleep = (ms) => new Promise((done) => setTimeout(done, ms)),
  now = Date.now,
  pollSeconds = 20,
  log = console.log,
} = {}) {
  const key = env.GEMINI_API_KEY ?? '';
  const outDir = env.OUT_DIR;
  const repo = env.REPO;
  if (!outDir || !repo || !env.REPO_DIR) throw new Error('OUT_DIR、REPO、REPO_DIR が要る');
  mkdirSync(outDir, { recursive: true });
  const opts = parseOptions(env);
  const runDeadline = now() + RUN_MAX_MINUTES * 60_000;
  const stopAt = runDeadline + CLEANUP_MINUTES * 60_000;
  const ctx = {
    when: new Date(now()).toISOString(),
    sha: env.GITHUB_SHA,
    hasKey: key !== '',
    hasAppKey: env.HAS_DOCS_APP_PRIVATE_KEY === 'true',
    appId: env.DOCS_APP_ID ?? '',
  };
  const results = {};
  const defs = probeDefinitions({ repo, writeMaxTotalTokens: opts.writeMaxTotalTokens, writeMaxMinutes: opts.writeMaxMinutes });
  const api = createApi({ key, fetchImpl });
  // What the summary says if the step is stopped before a probe ends.
  for (const name of opts.probes) results[name] = { key: name, title: defs[name].title, skipped: 'スクリプトがこの項目より前で止まったので、呼んでいない' };
  saveSummary(outDir, results, ctx, key);
  let stopReason = key === '' ? 'GEMINI_API_KEY がない' : null;
  for (const name of opts.probes) {
    const def = defs[name];
    if (stopReason) {
      results[name] = { key: name, title: def.title, skipped: stopReason };
      continue;
    }
    if (runDeadline - now() < MIN_START_MS) {
      results[name] = { key: name, title: def.title, skipped: `全体の時間の上限（${RUN_MAX_MINUTES} 分）に達したので、呼ばなかった` };
      continue;
    }
    results[name] = {
      key: name,
      title: def.title,
      skipped: 'この項目の途中でスクリプトが止まった（エージェントの回とサンドボックスが残っているかもしれない。ID はジョブのログにある）',
    };
    saveSummary(outDir, results, ctx, key);
    log(`probe ${name}: creating an interaction`);
    let r;
    try {
      r = await runProbe(api, name, def, { now, sleep, pollSeconds, runDeadline, log });
    } catch (error) {
      r = { key: name, title: def.title, network: def.network, maxTotalTokens: def.body.agent_config.max_total_tokens, pollErrors: [], rateSeen: [] };
      r.create = { http: 0, error: `スクリプトの誤り: ${error.message}` };
    }
    log(`probe ${name}: HTTP ${r.create.http}, status ${r.status}`);
    if (r.create.http === 429) stopReason = '前の回で回数の上限に当たったので、呼ばなかった';
    try {
      await collect(api, r, def, { repoDir: env.REPO_DIR, outDir, now, stopAt });
    } catch (error) {
      r.files = { error: `スクリプトの誤り: ${error.message}` };
    }
    if (r.environmentId && !opts.keep) {
      const deleted = await api.deleteEnvironment(r.environmentId);
      r.envDeleted = deleted.ok ? '消した' : `消せなかった: ${deleted.error}`;
    } else if (r.environmentId) {
      r.envDeleted = `残した（${r.environmentId}）`;
    }
    results[name] = r;
    const record = { ...r, files: r.files && { ...r.files, extracted: r.files.extracted?.map(({ text, ...rest }) => rest) } };
    writeFileSync(join(outDir, `${name}.json`), redact(JSON.stringify(record, null, 2), key));
    saveSummary(outDir, results, ctx, key);
  }
  const summary = saveSummary(outDir, results, ctx, key);
  log(summary);
  return { results, summary, ok: ctx.hasKey };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  run()
    .then(({ ok }) => {
      process.exitCode = ok ? 0 : 1;
    })
    .catch((error) => {
      const message = redact(String(error?.stack ?? error), process.env.GEMINI_API_KEY);
      console.error(message);
      // The workflow copies this to the job summary.
      if (process.env.OUT_DIR) {
        try {
          mkdirSync(process.env.OUT_DIR, { recursive: true });
          writeFileSync(join(process.env.OUT_DIR, 'summary.md'), `# ドキュメント担当のクラウド実行の検証（#280）\n\n始められなかった: ${redact(String(error?.message ?? error), process.env.GEMINI_API_KEY)}\n`);
        } catch {
          // The log above has it.
        }
      }
      process.exitCode = 1;
    });
}
