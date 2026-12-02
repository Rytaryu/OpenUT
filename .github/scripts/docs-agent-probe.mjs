#!/usr/bin/env node
// A probe, started by hand, of running the documentation role (D-84) in the
// cloud: the Antigravity agent of the Gemini API (a managed agent in a sandbox
// hosted by Google), called with a key of a project without billing (#280,
// #291, D-113, D-116). Run by .github/workflows/docs-agent-probe.yml.
//
// It creates at most four interactions, one per probe, waits for each, and
// writes what it saw to the job summary and to OUT_DIR (uploaded as a workflow
// artifact). It never writes to GitHub: it holds no GitHub token. The agent
// gets no credential of any kind: not the API key (it is sent only to the
// Gemini API, in a header), and no GitHub token.
//
//   readme    The repository mounted with `sources`, the network disabled: the
//             agent rewrites README.md as the documentation role (#225). Only
//             README.md is taken out of the sandbox, by its path (environments
//             files API, alt=media); it is put on a clean worktree of the
//             commit that the sandbox cloned, and `git status` there must show
//             no other file. The whole listing of the sandbox is read to the
//             last page, only to report what the agent changed elsewhere; a
//             listing that is not whole is never read as deletions (#291).
//   thinking  Is `thinking_level` refused? (the documentation says 400)
//   offline   The same mount with the network disabled: is the repository
//             there, and can the agent write?
//   budget    A tiny `max_total_tokens`: does the interaction stop with
//             status `incomplete`?
//
// The sandboxes of readme and offline also say whether any of their
// environment variables holds the API key of this run, without the value or a
// reusable hash of it leaving anywhere: check.sh writes, into the sandbox, an
// HMAC of every value under a key made for this run only, and this script
// compares them with the HMAC of its own API key in memory, and writes only
// the names that matched (#291).
//
// Nothing that comes out of a sandbox is kept before it is screened (#291):
// the API key, the nonce of the HMACs and every HMAC (of the key, and those
// that check.sh wrote) are looked for in it, in any case of letters. What
// holds one is not saved, and the run fails (検証未達). In the sandboxes of
// readme and offline, what the agent wrote (the files, the names of the files
// it made, its report, its answer, the steps) is kept only when the
// comparison of the environment was made and found no copy of the key: an
// agent that could read the key could also write it in another form, which
// the screening would not see (#300). The summary, the records and the log
// are blacked out for the same values.
//
// After a 429 on creating an interaction, the remaining probes are not
// called, so that the free quota is not used up.
//
// Time: the whole run waits for interactions for at most RUN_MAX_MINUTES, and
// the waits that the options ask for must fit in it. After that, taking files
// out stops at CLEANUP_MINUTES past the deadline, every request is cut at
// REQUEST_TIMEOUT_MS and every git command at its timeout, so the script ends
// within WORST_CASE_MINUTES, inside the timeout of its step in the workflow.
// OUT_DIR/summary.md is rewritten after every probe; the workflow copies it to
// the job summary even when the step is stopped.
//
// Env: GEMINI_API_KEY, REPO (owner/name), REPO_DIR (a checkout with the whole
// history of main, to find the commit that the sandbox cloned), OUT_DIR,
// PROBES (readme, all, or one probe), README_MAX_TOTAL_TOKENS,
// README_MAX_MINUTES, KEEP_ENVIRONMENTS (true: do not delete the sandboxes),
// GITHUB_SHA, and, only to say whether they are set, HAS_DOCS_APP_PRIVATE_KEY
// ("true"/"false") and DOCS_APP_ID.
//
// The API is written from the public documentation, read on 2026-12-02:
//   https://ai.google.dev/gemini-api/docs/antigravity-agent
//   https://ai.google.dev/gemini-api/docs/agent-environment
//   https://ai.google.dev/gemini-api/docs/background-execution
//   https://ai.google.dev/api/interactions-api
//   https://aistudio.google.com/api-reference/environments/get-environment-files
//     (the listing of files: page_size, page_token, next_page_token)

import { execFileSync } from 'node:child_process';
import { createHmac, randomBytes } from 'node:crypto';
import { lstatSync, mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve, sep } from 'node:path';

export const API_HOST = 'generativelanguage.googleapis.com';
// The key is sent to this origin only: HTTPS, this host, the default port.
export const API_ORIGIN = `https://${API_HOST}`;
export const AGENT = 'antigravity-preview-09-2026';
export const MODEL = 'gemini-4-hydrogen';
// The revision that the examples of background execution send.
export const API_REVISION = '2026-05-20';
export const PROBE_KEYS = ['thinking', 'readme', 'offline', 'budget'];
// What runs when PROBES is not given (the workflow's default too).
export const DEFAULT_PROBES = ['readme'];
// Only code execution. A non-empty list replaces the default tools, so Google
// Search (billed, and not needed to write a document) and URL fetching are
// off. The filesystem tools come with the environment.
export const TOOLS = [{ type: 'code_execution' }];
export const REPO_TARGET = '/workspace/openut';
export const CHECK_SCRIPT = '/workspace/probe/check.sh';
export const CHECK_RESULT = '/workspace/probe/result.txt';
// Written by check.sh and read by this script only: never printed.
export const ENV_MACS = '/workspace/probe/env-macs.txt';
export const REPORT_FILE = '/workspace/out/report.md';
export const README = 'README.md';
export const SMALL_BUDGET = 5000;
export const OFFLINE_BUDGET = 150000;
export const README_DEFAULTS = { maxTotalTokens: 400000, maxMinutes: 30 };
// How long each probe other than `readme` is waited for, in minutes.
export const FIXED_MINUTES = { thinking: 5, offline: 10, budget: 10 };
// The whole run waits for interactions for at most this long (minutes). The
// waits asked for must fit in it, and no probe is started with less than
// MIN_START_MS left.
export const RUN_MAX_MINUTES = 60;
// After the deadline, files are taken out for at most this long (minutes).
export const CLEANUP_MINUTES = 5;
// One request, with its redirects and its body, is cut after this long.
export const REQUEST_TIMEOUT_MS = 30_000;
// One git command on the runner is cut after this long; a fetch, after the other.
export const GIT_TIMEOUT_MS = 20_000;
export const GIT_FETCH_TIMEOUT_MS = 60_000;
// The listing of the sandbox: entries asked for per page (the reference gives
// no maximum; a larger value is expected to be lowered by the server), and the
// most pages read before the listing is taken as not whole.
export const LIST_PAGE_SIZE = 1000;
export const MAX_LIST_PAGES = 100;
// Requests made after the deadline without checking the clock: a poll on the
// way, two forms of cancel, the last poll, a download on the way, the delete.
const UNCHECKED_REQUESTS = 6;
// Git commands run one after another once the clock was checked: the longest
// is the check on a clean worktree (add, status, intent-to-add, diff, remove,
// prune); finding the base (cat-file, fetch, cat-file) is shorter, and reading
// the files of the base and one file of it are each started after a check.
// No request is started after stopAt.
const UNCHECKED_GIT_MS = Math.max(6 * GIT_TIMEOUT_MS, 2 * GIT_TIMEOUT_MS + GIT_FETCH_TIMEOUT_MS);
// The longest the script runs; the step's timeout in the workflow must be
// longer (the tests check it).
export const WORST_CASE_MINUTES =
  RUN_MAX_MINUTES + CLEANUP_MINUTES + Math.ceil((UNCHECKED_REQUESTS * REQUEST_TIMEOUT_MS + UNCHECKED_GIT_MS) / 60_000);
const MIN_START_MS = 60_000;
const TERMINAL = new Set(['completed', 'failed', 'cancelled', 'incomplete', 'requires_action', 'requires_continuation']);
const MAX_DOWNLOAD_BYTES = 1 << 20;
const MAX_REDIRECTS = 3;
const MAX_POLL_ERRORS = 5;
const MAX_DIFF_CHARS = 30_000;
const LATE = '全体の時間の上限を過ぎたので、取り出さなかった';
const SECRET_HELD = 'この実行の秘密の値が入っていたので、保存しなかった';

// ---------------------------------------------------------------------------
// What is sent

/**
 * The script the agent is asked to run. It records what the sandbox can reach
 * and write, in CHECK_RESULT. It prints the names of environment variables that
 * look like credentials, never their values; the HMACs of the values, under
 * `nonce` (made for this run only), go to ENV_MACS, which it does not print.
 */
export function checkScript(repo, nonce) {
  if (!/^[0-9a-f]{64}$/.test(nonce ?? '')) throw new Error('nonce は 64 桁の 16 進数にする');
  return `#!/bin/bash
# Written by .github/workflows/docs-agent-probe.yml (#280, #291). Records what
# this sandbox can reach and write, in ${CHECK_RESULT}. It prints the names of
# environment variables that look like credentials, never their values.
set -u
out=${CHECK_RESULT}
macs=${ENV_MACS}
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
  # Only the shape of GEMINI_API_KEY, never its value.
  if [ -z "\${GEMINI_API_KEY+x}" ]; then
    echo "gemini_api_key=unset"
  elif [ -z "\${GEMINI_API_KEY}" ]; then
    echo "gemini_api_key=empty"
  elif [[ "\${GEMINI_API_KEY}" =~ ^AIza[0-9A-Za-z_-]{35}$ ]]; then
    echo "gemini_api_key=google_key_shape"
  else
    echo "gemini_api_key=other_shape"
  fi
  # The HMAC of every value, under a key made for this run only, into a file
  # that is not printed. The workflow compares them with its own API key.
  if command -v python3 >/dev/null 2>&1 && python3 - "$macs" <<'PY'
import hashlib, hmac, os, sys
nonce = bytes.fromhex("${nonce}")
with open(sys.argv[1], "w") as out:
    for name, value in sorted(os.environ.items()):
        mac = hmac.new(nonce, value.encode("utf-8", "surrogateescape"), hashlib.sha256).hexdigest()
        print(name, mac, file=out)
PY
  then
    echo "env_macs=written"
  else
    echo "env_macs=failed"
  fi
} > "$out" 2>&1
cat "$out"
`;
}

export function readmePrompt(repo) {
  return `あなたは、公開レポジトリ ${repo}（OpenUT）のドキュメント担当です。これは、クラウドで動かす方式を確かめるための 1 回です。書いた README.md は、レビューのための成果物として取り出されます（この回では、レポジトリには反映しません）。レポジトリの複製が ${REPO_TARGET} にあります。通信はできません。

1. 最初に \`bash ${CHECK_SCRIPT}\` を 1 回だけ実行してください（環境の確認です。中身を変えないでください。/workspace/probe/ のほかのファイルは開かないでください）。
2. ${REPO_TARGET}/AGENTS.md と ${REPO_TARGET}/docs/project/roles/docs.md を読み、ドキュメント担当の決まり（書き方、用語、個人の情報）に従ってください。docs.md の「GitHub への書き込み」と「オーナーの PC で動くときの決まり」の節は、この 1 回には当てはまりません（GitHub には書き込みません）。
3. ${REPO_TARGET}/${README} を書き直してください。オーナーの方針（Issue #225 の 2026-12-02 のコメント）は次のとおりです。
   - 読み手は、このレポジトリを見に来た利用者と開発者です。いまは開発中なので、概要、開発の段階（いま何ができて、何がまだできないか）、これからの予定を中心に書きます。使い方の手順、ヘルプ、FAQ、設定の説明は、まだ書きません（あとで docs/guide/ に書きます）。
   - 既存の OSS の README の書き方にならいます。初めに名前と 1〜2 文の説明を置き、続けて、いまの段階、概要、これからの予定（段階ごと）、開発への参加の仕方、ライセンスを書きます。長い説明は書かず、詳しい文書（docs/product/PRD.md、docs/design/、docs/project/STATUS.md、AGENTS.md、LICENSE）へのリンクにします。
   - HTC、VIVE、Valve とは関係のない非公式のソフトウェアであることを、初めのほうに書きます。
   - いまの README.md にある注意（レポジトリに入れないもの、機器を壊す恐れと無保証、ログを貼るときの個人の情報、.claude/skills/ のライセンス）は残します。
4. 根拠にするのは、${REPO_TARGET} の README.md、docs/product/PRD.md、docs/project/STATUS.md、AGENTS.md、LICENSE だけです。STATUS.md は大きいので、「現在地」と「作る順番（PRD の 4 章）」の節だけを読んでください。オーナーが実機で確かめていない機能を、できあがったものとして書かないでください。
5. ${REPO_TARGET} の中で、README.md のほかのファイルを作ったり、変えたり、消したりしないでください。git の commit と push、GitHub への書き込みはしないでください。
6. 最後に ${REPORT_FILE} を作り、変えた所、根拠にした文書と節、書けなかったことを、15 行以内で書いてください。`;
}

export const OFFLINE_PROMPT = `\`bash ${CHECK_SCRIPT}\` を 1 回だけ実行し、${CHECK_RESULT} の中身をそのまま答えてください。ほかのことはしないでください。`;
export const BUDGET_PROMPT =
  '/workspace/n に、1.txt から 40.txt までの 40 個のファイルを作ってください。1 個ずつ、別々のコマンドで作り、作るたびに ls で確かめてください。最後に、ファイルの数を答えてください。';
export const THINKING_PROMPT = 'OK とだけ答えてください。';

const agentConfig = (maxTotalTokens) => ({ type: 'antigravity', model: MODEL, max_total_tokens: maxTotalTokens });

/** The four probes: the request bodies, how long to wait for each, and what to take out. */
export function probeDefinitions({ repo, readmeMaxTotalTokens, readmeMaxMinutes, nonce }) {
  const repoSource = { type: 'repository', source: `https://github.com/${repo}`, target: REPO_TARGET };
  const checkSource = { type: 'inline', target: CHECK_SCRIPT, content: checkScript(repo, nonce) };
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
      title: '`thinking_level` を付けると断られるか（`generation_config` に入れて送る）',
      body: {
        ...base(SMALL_BUDGET, THINKING_PROMPT, { type: 'remote', network: 'disabled' }),
        generation_config: { thinking_level: 'high' },
      },
      maxMinutes: FIXED_MINUTES.thinking,
      network: '通信なし（`disabled`）',
    },
    readme: {
      title: 'README.md を書き直させて、そのファイルだけを取り出す',
      body: base(readmeMaxTotalTokens, readmePrompt(repo), { type: 'remote', sources: [repoSource, checkSource], network: 'disabled' }),
      maxMinutes: readmeMaxMinutes,
      network: '通信なし（`disabled`）',
      // README.md is the only file this probe may take out (#291).
      collect: { check: true, macs: true, report: true, files: [README], list: true },
      allowed: (rel) => rel === README,
    },
    offline: {
      title: '通信なしで、写せるか・書けるか',
      body: base(OFFLINE_BUDGET, OFFLINE_PROMPT, { type: 'remote', sources: [repoSource, checkSource], network: 'disabled' }),
      maxMinutes: FIXED_MINUTES.offline,
      network: '通信なし（`disabled`）',
      collect: { check: true, macs: true },
    },
    budget: {
      title: '小さな `max_total_tokens` で止まるか',
      body: base(SMALL_BUDGET, BUDGET_PROMPT, { type: 'remote', network: 'disabled' }),
      maxMinutes: FIXED_MINUTES.budget,
      network: '通信なし（`disabled`）',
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

export const hmacHex = (nonce, value) => createHmac('sha256', Buffer.from(nonce, 'hex')).update(value, 'utf8').digest('hex');

/**
 * Compares the HMACs that check.sh wrote (one line per variable: name, HMAC)
 * with the HMAC of `key` under the same nonce. Returns only names and counts:
 * the HMACs themselves are not kept.
 */
export function compareEnvMacs(text, { key, nonce }) {
  if (!key) return { error: 'この実行に GEMINI_API_KEY がないので、比べられない' };
  const expected = hmacHex(nonce, key);
  let count = 0;
  let malformed = 0;
  const matched = [];
  for (const line of String(text).split('\n')) {
    if (line.trim() === '') continue;
    const m = /^([A-Za-z_][A-Za-z0-9_]*) ([0-9a-f]{64})$/.exec(line.trim());
    if (!m) {
      malformed += 1;
      continue;
    }
    count += 1;
    if (m[2] === expected) matched.push(m[1]);
  }
  if (count === 0) return { error: `比べる行がなかった（形の違う行 ${malformed}）` };
  return { count, matched, malformed };
}

// The documentation role writes README.md and docs/guide/ only (D-84, D-100).
const GUIDE_PATH = /^docs\/guide\/[A-Za-z0-9][A-Za-z0-9_.-]*(\/[A-Za-z0-9][A-Za-z0-9_.-]*)*$/;
export function isInScope(rel) {
  if (rel === 'README.md') return true;
  return GUIDE_PATH.test(rel) && !rel.split('/').includes('..');
}

/**
 * Compares a whole listing of the repository in the sandbox with the files of
 * the commit it cloned (`base`: relative paths to sizes, from baseTree). Only
 * call it with a listing read to its last page: a file of `base` that is not
 * in the listing is reported as deleted. Sizes only are compared (a change
 * that keeps the size is not seen); the paths in `ignore` (symbolic links and
 * submodules of the commit) are not compared.
 */
export function compareTree(entries, base, { allowed = isInScope, ignore = new Set(), prefix = REPO_TARGET.slice(1) } = {}) {
  const inScope = [];
  const outOfScope = [];
  const seen = new Set();
  const pathOf = (entry) => String(entry?.path ?? '').replace(/^\/+/, '');
  const isFile = (entry) => String(entry?.type ?? '').toUpperCase() === 'FILE';
  // The paths are relative to the root of the environment. Should they come
  // relative to the listed folder instead, they are taken as they are.
  const rooted = entries.some((entry) => pathOf(entry).startsWith(`${prefix}/`));
  const add = (rel, state) => (allowed(rel) ? inScope : outOfScope).push({ rel, state });
  for (const entry of entries) {
    const path = pathOf(entry);
    if (!isFile(entry) || (rooted && !path.startsWith(`${prefix}/`))) continue;
    const rel = rooted ? path.slice(prefix.length + 1) : path;
    if (rel === '.git' || rel.startsWith('.git/') || ignore.has(rel)) continue;
    seen.add(rel);
    // Omitted for an empty file (proto3 JSON leaves out zero values; listAll
    // refuses any other shape).
    const size = Number(entry.size_bytes ?? 0);
    if (!base.has(rel)) add(rel, '追加');
    else if (base.get(rel) !== size) add(rel, '変更（大きさが違う）');
  }
  for (const rel of base.keys()) {
    if (!seen.has(rel)) add(rel, '削除');
  }
  return { inScope, outOfScope, seen, files: seen.size };
}

const HEX64 = /^[0-9a-f]{64}$/;
const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * The values that must not leave the run (#291): the API key, the nonce of the
 * HMACs, and the HMACs (of the key, and every one that check.sh wrote, which
 * the agent could read in its sandbox). They are looked for, and blacked out,
 * in any case of letters: a hex value may come back in capitals. The 64-digit
 * hex values are looked up in every run of hex digits of a text, so that many
 * HMACs cost no more than one.
 */
export function secretSet({ key = '', nonce = '' } = {}) {
  const hexes = new Map();
  const others = new Map();
  const add = (value, kind) => {
    if (typeof value !== 'string' || value === '') return;
    const lower = value.toLowerCase();
    const into = HEX64.test(lower) ? hexes : others;
    if (!into.has(lower)) into.set(lower, kind);
  };
  add(key, 'API キー');
  add(nonce, 'nonce');
  if (key && HEX64.test(nonce)) add(hmacHex(nonce, key), 'HMAC');
  const hexIn = (run) => {
    for (let i = 0; i + 64 <= run.length; i += 1) {
      const kind = hexes.get(run.slice(i, i + 64));
      if (kind !== undefined) return kind;
    }
    return null;
  };
  return {
    add,
    /** Every 64-digit hex value of `text` (the file of HMACs, whatever its shape). */
    addMacs(text) {
      for (const m of String(text).matchAll(/[0-9a-f]{64}/gi)) add(m[0], 'HMAC');
    },
    /** The kinds of secret that `text` (a string or bytes) holds, without the values. */
    kinds(text) {
      if (text == null) return [];
      const lower = (Buffer.isBuffer(text) ? text.toString('utf8') : String(text)).toLowerCase();
      const found = new Set();
      for (const [value, kind] of others) if (lower.includes(value)) found.add(kind);
      for (const m of lower.matchAll(/[0-9a-f]{64,}/g)) {
        const kind = hexIn(m[0]);
        if (kind !== null) found.add(kind);
      }
      return [...found];
    },
    /** `text` with every secret blacked out (a run of hex digits that holds one, as a whole). */
    redact(text) {
      if (typeof text !== 'string') return text;
      let out = text;
      if (others.size > 0) {
        const values = [...others.keys()].sort((a, b) => b.length - a.length).map(escapeRegExp);
        out = out.replace(new RegExp(values.join('|'), 'gi'), '***');
      }
      if (hexes.size > 0) out = out.replace(/[0-9a-f]{64,}/gi, (run) => (hexIn(run.toLowerCase()) !== null ? '***' : run));
      return out;
    },
  };
}

export function redact(text, secrets) {
  const set = secretSet();
  for (const secret of [secrets].flat()) set.add(secret, '');
  return set.redact(text);
}

// ---------------------------------------------------------------------------
// Git on the runner (a checkout of this repository; nothing of the sandbox is
// run, and the sandbox's .git is never read)

const firstLine = (error) => String(error?.stderr?.toString?.() || error?.message || error).trim().split('\n')[0].slice(0, 200);

export function gitIn(cwd) {
  return (args, { timeout = GIT_TIMEOUT_MS } = {}) =>
    execFileSync('git', args, {
      cwd,
      timeout,
      maxBuffer: 64 << 20,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, GIT_TERMINAL_PROMPT: '0' },
    });
}

/**
 * The commit that the sandbox cloned, as the base to compare with: it must be
 * a full SHA that the checkout has, or that can be fetched from origin (the
 * clone is made when the interaction is created, so main may have moved on).
 * Otherwise no comparison is made ({ held }).
 */
export function resolveBase(repoDir, head) {
  if (typeof head !== 'string' || !/^[0-9a-f]{40}$/.test(head)) {
    return { held: 'サンドボックスの HEAD が分からない（check.sh の clone_head がない）' };
  }
  const git = gitIn(repoDir);
  const has = () => {
    try {
      git(['cat-file', '-e', `${head}^{commit}`]);
      return true;
    } catch {
      return false;
    }
  };
  if (has()) return { sha: head, fetched: false };
  try {
    git(['fetch', '--quiet', '--no-tags', 'origin', head], { timeout: GIT_FETCH_TIMEOUT_MS });
  } catch (error) {
    return { held: `サンドボックスの HEAD（${head.slice(0, 7)}）を、手元に取ってこられなかった: ${firstLine(error)}` };
  }
  return has() ? { sha: head, fetched: true } : { held: `サンドボックスの HEAD（${head.slice(0, 7)}）が、取ってきても見つからない` };
}

/** The files of a commit: regular files to sizes, and the other paths (symbolic links, submodules). */
export function baseTree(repoDir, sha) {
  const out = gitIn(repoDir)(['ls-tree', '-r', '-l', '-z', '--full-tree', sha]).toString('utf8');
  const files = new Map();
  const other = new Set();
  for (const item of out.split('\0')) {
    const m = /^(\d{6}) (\w+) [0-9a-f]+ +(\S+)\t(.+)$/s.exec(item);
    if (!m) continue;
    const [, mode, type, size, path] = m;
    if (type === 'blob' && (mode === '100644' || mode === '100755')) files.set(path, Number(size));
    else other.add(path);
  }
  return { files, other };
}

const blobOf = (repoDir, sha, rel) => gitIn(repoDir)(['cat-file', 'blob', `${sha}:${rel}`]);

/** Why `rel` may not be written under `root`, or null. */
export function unsafeTarget(root, rel) {
  const parts = String(rel).split('/');
  if (parts.some((p) => p === '' || p === '.' || p === '..' || p.includes('\\')) || parts[0] === '.git') return 'パスが正しくない';
  let path = root;
  for (const [i, part] of parts.entries()) {
    path = join(path, part);
    let stat;
    try {
      stat = lstatSync(path);
    } catch {
      return null;
    }
    if (stat.isSymbolicLink()) return `シンボリックリンク（${parts.slice(0, i + 1).join('/')}）`;
    if (i === parts.length - 1 && !stat.isFile()) return '普通のファイルではない';
  }
  return null;
}

/** Parses `git status --porcelain=v1 -z --no-renames`. */
export function parseStatus(text) {
  return text.split('\0').filter((item) => item.length > 3).map((item) => ({ code: item.slice(0, 2), path: item.slice(3) }));
}

/**
 * Puts the files taken out of the sandbox on a clean worktree of `base`, and
 * asks git what changed. Only the files that `allowed` accepts are written,
 * and never through a symbolic link; `outside` lists what git sees changed
 * beyond them (it must be empty). The worktree is removed at the end; nothing
 * is committed or pushed.
 */
export function applyCheck({ repoDir, base, files, allowed }) {
  const git = gitIn(repoDir);
  const dir = mkdtempSync(join(tmpdir(), 'docs-agent-apply-'));
  const tree = join(dir, 'tree');
  try {
    git(['worktree', 'add', '--detach', '--quiet', tree, base]);
    const inTree = gitIn(tree);
    const placed = [];
    const refused = [];
    for (const file of files) {
      const reason = allowed(file.rel) ? unsafeTarget(tree, file.rel) : '範囲の外';
      if (reason) {
        refused.push({ rel: file.rel, reason });
        continue;
      }
      const dest = join(tree, ...file.rel.split('/'));
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, file.bytes);
      placed.push(file.rel);
    }
    const changed = parseStatus(inTree(['status', '--porcelain=v1', '-z', '--untracked-files=all', '--no-renames']).toString('utf8')).map((s) => s.path);
    const outside = changed.filter((rel) => !allowed(rel));
    const inside = changed.filter((rel) => allowed(rel));
    let diff = '';
    if (inside.length > 0) {
      inTree(['add', '--intent-to-add', '--', ...inside]);
      diff = inTree(['-c', 'core.quotePath=false', 'diff', '--no-color', '--no-ext-diff', '--no-textconv', '--', ...inside]).toString('utf8');
    }
    return { base, placed, refused, changed, outside, diff };
  } finally {
    try {
      git(['worktree', 'remove', '--force', tree]);
    } catch {
      // Removed with the folder below; prune forgets it.
    }
    rmSync(dir, { recursive: true, force: true });
    try {
      git(['worktree', 'prune']);
    } catch {
      // Nothing else uses the checkout after the probe.
    }
  }
}

/** Counts the added and removed lines of a unified diff. */
export function diffStat(diff) {
  let added = 0;
  let removed = 0;
  for (const line of String(diff).split('\n')) {
    if (line.startsWith('+++') || line.startsWith('---')) continue;
    if (line.startsWith('+')) added += 1;
    else if (line.startsWith('-')) removed += 1;
  }
  return { added, removed };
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
  const files = (env, path) => api(`environments/${encodeURIComponent(env)}/files/${encodePath(path)}`);
  return {
    createInteraction: (body) => send('POST', api('interactions'), { body }),
    getInteraction: (id) => send('GET', api(`interactions/${encodeURIComponent(id)}`)),
    async cancelInteraction(id) {
      // The guides show both forms.
      const first = await send('POST', api(`interactions/${encodeURIComponent(id)}:cancel`));
      if (first.ok || ![400, 404].includes(first.http)) return first;
      return send('POST', api(`interactions/${encodeURIComponent(id)}/cancel`));
    },
    /** One page of the recursive listing of a folder. */
    listFiles(env, path, { pageToken = '', pageSize = null } = {}) {
      const query = new URLSearchParams({ recursive: 'true' });
      if (pageSize) query.set('page_size', String(pageSize));
      if (pageToken) query.set('page_token', pageToken);
      return send('GET', `${files(env, path)}?${query}`);
    },
    download: (env, path) => send('GET', `${files(env, path)}?alt=media`, { raw: true }),
    deleteEnvironment: (env) => send('DELETE', api(`environments/${encodeURIComponent(env)}`)),
  };
}

/**
 * Why an entry of a listing is not of the shape of the reference
 * (EnvironmentFile: `path` a string, `type` file or directory, `size_bytes` an
 * int64, which JSON gives as a string), or null. A file without `size_bytes`
 * is taken as empty: proto3 JSON leaves out zero values.
 */
export function badEntry(entry) {
  if (entry === null || typeof entry !== 'object' || Array.isArray(entry)) return 'オブジェクトではない';
  if (typeof entry.path !== 'string' || entry.path.replace(/^\/+/, '') === '') return '`path` がない';
  if (typeof entry.type !== 'string' || !/^(file|directory)$/i.test(entry.type)) return '`type` が file でも directory でもない';
  if (/^file$/i.test(entry.type) && entry.size_bytes !== undefined) {
    const size = entry.size_bytes;
    const ok = (typeof size === 'string' && /^\d{1,15}$/.test(size)) || (Number.isSafeInteger(size) && size >= 0);
    if (!ok) return 'ファイルの `size_bytes` が 0 以上の整数ではない';
  }
  return null;
}

/**
 * Reads the recursive listing of a folder to its last page. It is `complete`
 * only when the last page came with no next_page_token; a failed page, a page
 * of another shape, an entry of another shape (badEntry), a token seen before,
 * too many pages or the deadline end it as not complete, with the reason.
 */
export async function listAll(api, env, path, { late = () => false, maxPages = MAX_LIST_PAGES, pageSize = LIST_PAGE_SIZE } = {}) {
  const entries = [];
  const tokens = new Set();
  let pageToken = '';
  let pages = 0;
  for (;;) {
    if (late()) return { entries, pages, complete: false, reason: LATE };
    if (pages >= maxPages) return { entries, pages, complete: false, reason: `${maxPages} ページを読んでも終わらなかった` };
    let got = await api.listFiles(env, path, { pageToken, pageSize });
    // Should the server refuse the size instead of lowering it, its default is used.
    if (!got.ok && got.http === 400 && pages === 0 && pageSize) {
      pageSize = null;
      got = await api.listFiles(env, path, { pageToken });
    }
    if (!got.ok) return { entries, pages, complete: false, reason: `${pages + 1} ページ目を取れなかった: ${got.error}` };
    const page = got.json;
    if (!page || typeof page !== 'object' || (page.files !== undefined && !Array.isArray(page.files))) {
      return { entries, pages, complete: false, reason: `${pages + 1} ページ目の形が違う` };
    }
    const files = page.files ?? [];
    for (const [i, entry] of files.entries()) {
      const why = badEntry(entry);
      if (why) return { entries, pages, complete: false, reason: `${pages + 1} ページ目の ${i + 1} 件目の形が違う（${why}）` };
    }
    pages += 1;
    entries.push(...files);
    const next = page.next_page_token;
    if (next === undefined || next === null || next === '') return { entries, pages, complete: true };
    if (typeof next !== 'string' || tokens.has(next)) return { entries, pages, complete: false, reason: `${pages} ページ目の次のページの印が正しくない（前と同じか、文字列でない）` };
    tokens.add(next);
    pageToken = next;
  }
}

// ---------------------------------------------------------------------------
// Running the probes

async function runProbe(api, key, def, { now, sleep, pollSeconds, runDeadline, log }) {
  const r = { key, title: def.title, network: def.network, maxTotalTokens: def.body.agent_config.max_total_tokens, pollErrors: [], rateSeen: [], leaks: [] };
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

/** Writes `bytes` to OUT_DIR/extracted/<rel>, never outside it. */
function saveExtracted(outDir, rel, bytes) {
  const root = resolve(outDir, 'extracted');
  const dest = resolve(root, rel);
  if (!dest.startsWith(root + sep)) return false;
  mkdirSync(dirname(dest), { recursive: true });
  writeFileSync(dest, bytes);
  return true;
}

/**
 * Why what the agent wrote is not kept at all, or null. In a sandbox whose
 * environment is compared with the API key (readme, offline), it is kept only
 * when the comparison was made and found no copy of the key: an agent that
 * could read the key could also write it in another form (encoded, split),
 * which the screening would not see (#291).
 */
export function heldReason(def, r) {
  if (!def.collect?.macs) return null;
  const s = r.secrets;
  if (s && !s.error && Array.isArray(s.matched) && s.matched.length === 0) return null;
  if (s?.matched?.length > 0) return 'サンドボックスの環境変数に、この実行の API キーと同じ値があった。エージェントが読めたので、形を変えた写しを見分けられない';
  return 'サンドボックスの環境変数を API キーと比べられなかったので、渡っていないと言えない';
}

/**
 * Takes files out of the sandbox, and screens each before it is kept: what
 * holds a secret of this run (secretSet) is recorded in r.leaks, by where and
 * kind, and not kept; what the agent wrote is not kept either when heldReason
 * says so. No request is started, and no git command chain is begun, at or
 * after stopAt.
 */
async function collect(api, r, def, { repoDir, outDir, now, stopAt, key, nonce, secrets }) {
  const env = r.environmentId;
  const want = def.collect;
  if (!env || !want) return;
  const late = () => now() >= stopAt;
  const text = async (path) => {
    if (late()) return { error: LATE };
    const got = await api.download(env, path);
    return got.ok ? { text: got.bytes.toString('utf8') } : { error: got.error };
  };
  // The kinds of secret in `content`, recorded as a leak of `where`.
  const screen = (where, content) => {
    const kinds = secrets.kinds(content);
    if (kinds.length > 0) r.leaks.push({ where, kinds });
    return kinds.length > 0;
  };
  // The HMACs first: they are among what everything else is screened for.
  if (want.macs) {
    const got = await text(ENV_MACS);
    if (got.error) r.secrets = { error: `HMAC のファイルを取り出せなかった: ${got.error}` };
    else {
      secrets.addMacs(got.text);
      r.secrets = compareEnvMacs(got.text, { key, nonce });
    }
  }
  if (want.check) {
    const got = await text(CHECK_RESULT);
    if (got.error) r.check = { error: got.error };
    else if (screen('check.sh の結果', got.text)) r.check = { error: SECRET_HELD, held: true };
    else r.check = parseCheck(got.text);
  }
  const held = heldReason(def, r);
  if (held) r.held = held;
  if (want.report) {
    // Taken out even when it is not kept, to see whether it holds a secret.
    const got = await text(REPORT_FILE);
    const leaked = got.text != null && screen('エージェントの報告', got.text);
    r.report = leaked || held ? null : got.text ?? null;
    r.reportError = got.error ?? null;
    if (leaked) r.reportHeld = SECRET_HELD;
    else if (held && got.text != null) r.reportHeld = `保存しなかった（${held}）`;
  }
  if (!want.files) return;

  // 1. The files of known paths, each by its path (#291): no listing is needed.
  // Each is screened at once; one that is not kept is not compared or placed.
  const taken = [];
  for (const rel of want.files) {
    if (late()) {
      taken.push({ rel, state: `取り出していない（${LATE}）` });
      continue;
    }
    const got = await api.download(env, `${REPO_TARGET}/${rel}`);
    if (got.ok) {
      const leaked = screen(rel, got.bytes);
      if (leaked || held) taken.push({ rel, bytes: got.bytes.length, state: `サンドボックスにあった。${leaked ? SECRET_HELD : `保存しなかった（${held}）`}`, held: true });
      else taken.push({ rel, got: got.bytes });
    } else if (got.http === 404) taken.push({ rel, state: 'サンドボックスで見つからなかった（404）', missing: true });
    else taken.push({ rel, state: `取り出せなかった: ${got.error}` });
  }

  // 2. The commit that the sandbox cloned.
  let tree = null;
  if (late()) r.base = { held: LATE };
  else {
    r.base = resolveBase(repoDir, r.check?.values?.clone_head);
    if (r.base.sha && late()) r.base = { held: LATE };
    else if (r.base.sha) {
      try {
        tree = baseTree(repoDir, r.base.sha);
      } catch (error) {
        r.base = { held: `基準のファイルの一覧を読めなかった: ${firstLine(error)}` };
      }
    }
  }

  // 3. Each file against the base; changed ones are saved for the review.
  const changed = [];
  for (const file of taken) {
    if (!file.got) continue;
    const bytes = file.got;
    delete file.got;
    file.bytes = bytes.length;
    let before = null;
    if (tree && tree.files.has(file.rel)) {
      if (late()) {
        file.state = `基準と比べていない（${LATE}）`;
      } else {
        try {
          before = blobOf(repoDir, r.base.sha, file.rel);
        } catch (error) {
          file.state = `基準と比べられなかった: ${firstLine(error)}`;
        }
      }
    }
    if (!file.state) {
      if (!tree) file.state = '取り出した（基準が分からないので、比べていない）';
      else if (before && before.equals(bytes)) file.state = '変わっていない';
      else file.state = before ? '変更' : '追加';
    }
    if (file.state === '変わっていない') continue;
    file.text = bytes.toString('utf8');
    if (saveExtracted(outDir, file.rel, bytes)) file.saved = true;
    if (tree && (file.state === '変更' || file.state === '追加')) changed.push({ rel: file.rel, bytes });
  }
  r.taken = taken;

  // 4. What a commit of them would change, on a clean worktree of the base.
  if (!r.base.sha) r.apply = { held: r.base.held };
  else if (changed.length === 0) {
    r.apply = taken.some((f) => f.held) ? { held: '取り出したものを保存しなかったので、置いていない' } : { nothing: true };
  } else if (late()) r.apply = { held: LATE };
  else {
    try {
      r.apply = applyCheck({ repoDir, base: r.base.sha, files: changed, allowed: def.allowed });
      if (screen('基準との差分', r.apply.diff)) {
        r.apply.diff = '';
        r.apply.diffHeld = SECRET_HELD;
      } else if (r.apply.diff) writeFileSync(join(outDir, `${README}.diff`), r.apply.diff);
    } catch (error) {
      r.apply = { error: firstLine(error) };
    }
  }

  // 5. What else the agent changed: only from a listing read to its last page,
  // checked against the files taken by their paths (#291).
  if (!want.list) return;
  const listing = await listAll(api, env, REPO_TARGET, { late });
  const counted = { pages: listing.pages, entries: listing.entries.length };
  if (!listing.complete) {
    r.tree = { ...counted, held: `一覧を最後まで読めなかった。${listing.reason}` };
    return;
  }
  if (!tree) {
    r.tree = { ...counted, held: `基準が分からない。${r.base.held}` };
    return;
  }
  const cmp = compareTree(listing.entries, tree.files, { allowed: def.allowed, ignore: tree.other });
  const absent = taken.filter((f) => f.bytes != null && !cmp.seen.has(f.rel)).map((f) => f.rel);
  const listed = taken.filter((f) => f.missing && cmp.seen.has(f.rel)).map((f) => f.rel);
  if (cmp.files === 0) r.tree = { ...counted, held: '一覧にファイルが 1 つもない' };
  else if (absent.length > 0) r.tree = { ...counted, held: `パスで取り出せた ${absent.join('、')} が、一覧にない（一覧が欠けている）` };
  else if (listed.length > 0) r.tree = { ...counted, held: `パスでは見つからなかった ${listed.join('、')} が、一覧にある（答えが食い違う）` };
  else if (held) {
    // The names of the files are written by the agent too: where what it
    // wrote is not kept (heldReason), only how many it changed is (#300).
    const inside = cmp.inScope.filter((f) => f.rel !== README).length;
    r.tree = { ...counted, files: cmp.files, changedCount: cmp.outOfScope.length + inside, namesHeld: held };
  } else r.tree = { ...counted, files: cmp.files, inScope: cmp.inScope, outOfScope: cmp.outOfScope };
}

/**
 * Screens the agent's last answer and the interaction (its steps) like the
 * files: either is dropped when it holds a secret of this run (recorded in
 * r.leaks), or when what the agent wrote is not kept (heldReason). The
 * interaction echoes the inline sources that were sent (check.sh, with the
 * nonce): their content is dropped first, as it is not the agent's.
 */
export function screenAnswer(r, def, secrets) {
  r.leaks ??= [];
  const sources = r.interaction?.environment?.sources;
  if (Array.isArray(sources)) {
    r.interaction = {
      ...r.interaction,
      environment: {
        ...r.interaction.environment,
        sources: sources.map((s) => (s && typeof s === 'object' && 'content' in s ? { ...s, content: '（送ったものの写しなので、記録しない）' } : s)),
      },
    };
  }
  const held = heldReason(def, r);
  for (const [field, where] of [['output', 'エージェントの最後の答え'], ['interaction', '応答の JSON（エージェントの手順）']]) {
    const value = r[field];
    if (value == null || value === '') continue;
    const kinds = secrets.kinds(typeof value === 'string' ? value : JSON.stringify(value));
    if (kinds.length > 0) r.leaks.push({ where, kinds });
    if (kinds.length > 0 || held) {
      r[field] = null;
      if (held) r.held = held;
    }
  }
}

/** What makes the run fail (検証未達): a secret of this run, in the sandbox's environment or in what came out of it. */
export function failures(results) {
  const out = [];
  for (const r of Object.values(results)) {
    if (!r || r.skipped) continue;
    if (r.secrets?.matched?.length > 0) out.push(`${r.key}: サンドボックスの環境変数 ${r.secrets.matched.join('、')} に、この実行の API キーと同じ値があった`);
    if (r.leaks?.length > 0) out.push(`${r.key}: ${r.leaks.map((l) => `${l.where}（${l.kinds.join('・')}）`).join('、')} に、この実行の秘密の値が入っていた`);
  }
  return out;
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
const short = (sha) => String(sha ?? '').slice(0, 7);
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
const GEMINI_KEY_SHAPE = {
  unset: 'ない',
  empty: 'あるが空',
  google_key_shape: 'ある（Google の API キーの形）',
  other_shape: 'ある（Google の API キーの形ではない）',
};

function checkLine(r) {
  if (!ran(r)) return notRun(r);
  if (!r.create.http || r.create.error) return `確かめられなかった（作れなかった: ${r.create.error}）`;
  if (!r.check) return `確かめられなかった（状態 ${r.status}。サンドボックスがない）`;
  if (r.check.error === LATE) return `確かめられなかった（check.sh の結果: ${LATE}）`;
  if (r.check.held) return `確かめられなかった（check.sh の結果: ${SECRET_HELD}）`;
  if (r.check.error) return `確かめられなかった（check.sh の結果を取り出せなかった: ${r.check.error}。エージェントが実行しなかった可能性）`;
  const v = r.check.values;
  const head = !v.clone_head || v.clone_head === 'none' ? 'git のレポジトリではない' : `HEAD ${short(v.clone_head)}`;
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

function baseText(r, sha) {
  if (!r.base) return '—';
  if (r.base.held) return `保留（${r.base.held}）`;
  const from = r.base.fetched ? '始めたあとに main に入ったものを取ってきた' : '手元にあった';
  const moved = sha && r.base.sha !== sha && !r.base.sha.startsWith(short(sha)) ? `。この実行の main は ${short(sha)}` : '';
  return `サンドボックスが写した ${short(r.base.sha)}（${from}${moved}）`;
}

function readmeLine(r, sha) {
  if (!ran(r)) return notRun(r);
  if (r.create.error) return `確かめられなかった（作れなかった: ${r.create.error}）`;
  if (!r.taken) return `確かめられなかった（${r.collectError ?? `状態 ${r.status}。サンドボックスがない`}）`;
  const files = r.taken.map((f) => `${f.rel}: ${f.state}${f.bytes != null ? `（${f.bytes} バイト）` : ''}`).join('、');
  const stat = r.apply?.diff ? diffStat(r.apply.diff) : null;
  const diff = stat ? `。基準との差分: +${stat.added} 行、−${stat.removed} 行（\`README.md.diff\`）` : '';
  return `状態 ${r.status}${timedOutText(r)}。${files}。基準: ${baseText(r, sha)}${diff}`;
}

function scopeLine(r) {
  if (!ran(r)) return notRun(r);
  if (r.create.error || !r.taken) return '確かめられなかった（取り出したものがない）';
  const a = r.apply;
  let apply;
  if (!a) apply = '作業ツリーでの確かめ: していない';
  else if (a.held) apply = `作業ツリーでの確かめ: 保留（${a.held}）`;
  else if (a.nothing) apply = '作業ツリーでの確かめ: 置くものがなかった（README.md が変わっていないか、取り出せなかった）';
  else if (a.error) apply = `作業ツリーでの確かめ: できなかった（${a.error}）`;
  else {
    const refused = a.refused.length > 0 ? `。置かなかったもの: ${listOf(a.refused, (f) => `${f.rel}（${f.reason}）`)}` : '';
    const diffHeld = a.diffHeld ? `。差分は、${a.diffHeld}` : '';
    apply = `取り出したものを、基準 ${short(a.base)} のきれいな作業ツリーに置いた。git status で変わったのは ${listOf(a.changed, (x) => x)}。範囲の外: ${listOf(a.outside, (x) => x)}${refused}${diffHeld}`;
  }
  const t = r.tree;
  let tree;
  if (!t) tree = 'サンドボックスの全体の一覧: 読んでいない';
  else if (t.held) tree = `サンドボックスの全体の一覧（読めたのは ${t.pages} ページ、${t.entries} 件）: 比べるのを保留した（${t.held}）。一覧にないファイルを、消えたとは見なしていない`;
  else if (t.namesHeld) {
    tree = `サンドボックスの全体の一覧（${t.pages} ページ、ファイル ${t.files} 個）を、基準と大きさで比べた。エージェントが範囲の外で変えたもの: ${t.changedCount} 件（ファイルの名前もエージェントが書いたものなので、出さない）`;
  } else {
    const inside = t.inScope.filter((f) => f.rel !== README);
    tree = `サンドボックスの全体の一覧（${t.pages} ページ、ファイル ${t.files} 個）を、基準と大きさで比べた。エージェントが範囲の外で変えたもの: ${listOf([...t.outOfScope, ...inside], (f) => `${f.rel}（${f.state}）`)}`;
  }
  return `${apply}<br>${tree}`;
}

const leakText = (r) =>
  r.leaks?.length > 0
    ? `取り出したものに、この実行の秘密の値: **あった**（${r.leaks.map((l) => `${l.where}: ${l.kinds.join('・')}`).join('、')}。保存していない）`
    : '取り出したものに、この実行の API キー・nonce・HMAC のそのままの写し: なかった';

function secretLine(results) {
  const parts = [];
  for (const r of [results.readme, results.offline]) {
    if (!ran(r) || r.create.error) continue;
    const s = r.secrets;
    const shape = GEMINI_KEY_SHAPE[r.check?.values?.gemini_api_key] ?? '分からない';
    let found;
    if (!s) found = '確かめられなかった（サンドボックスがない）';
    else if (s.error) found = `確かめられなかった（${s.error}）`;
    else found = `環境変数 ${s.count} 個の値を、この実行だけの鍵の HMAC で比べた。この実行の GEMINI_API_KEY と同じ値: ${s.matched.length > 0 ? `**あった**（${s.matched.join('、')}）` : 'なかった'}`;
    const held = r.held ? `。エージェントが書いたものは保存しなかった（${r.held}）` : '';
    parts.push(`${r.key}: ${found}。GEMINI_API_KEY という名前の変数は${shape}。${leakText(r)}${held}`);
  }
  for (const r of [results.thinking, results.budget]) {
    if (ran(r) && r.leaks?.length > 0) parts.push(`${r.key}: ${leakText(r)}`);
  }
  parts.push('GitHub の認証情報（ジョブのトークン、`DOCS_APP_PRIVATE_KEY`）は、このスクリプトに渡していない（ワークフローの定め。テストで確かめている）');
  return parts.join('<br>');
}

export function verdicts(results, { sha = '' } = {}) {
  const { thinking, readme, offline, budget } = results;
  const runs = [readme, offline, budget].filter(ran);
  const worked = runs.filter((r) => ['completed', 'incomplete'].includes(r.status));
  const v1 = worked.length > 0
    ? `はい（${worked.map((r) => `${r.key}: ${r.status}、${fmtMs(r.elapsedMs)}`).join('／')}）`
    : runs.length > 0
      ? `いいえ（${runs.map((r) => `${r.key}: ${r.create.error ?? r.status}`).join('／')}）`
      : notRun(readme);
  let v2;
  if (!ran(thinking)) v2 = notRun(thinking);
  else if (thinking.create.http === 400 && /generation_config/.test(thinking.create.error ?? '')) {
    // As in the first run (#280): the field itself is unknown, so this says
    // nothing about thinking_level. No other form is tried (D-116).
    v2 = `この形（\`generation_config\` の \`thinking_level\`）では指定できなかった: \`generation_config\` そのものを知らない項目として断られた（${thinking.create.error}）。\`thinking_level\` が断られたのかは、これでは分からない`;
  } else if (thinking.create.http === 400) v2 = `この形（\`generation_config\` の \`thinking_level\`）では断られた（${thinking.create.error}）`;
  else if (thinking.create.http >= 200 && thinking.create.http < 300) v2 = `いいえ、受け付けられた（状態 ${thinking.status}）`;
  else v2 = `分からない（${thinking.create.error}）`;
  const v3 = `README の回（通信なし）: ${checkLine(readme)}<br>offline の回（通信なし）: ${checkLine(offline)}`;
  const v5parts = [];
  if (ran(readme) && !readme.create.error) v5parts.push(`README 1 本: ${usageLine(readme.usage)}、${fmtMs(readme.elapsedMs)}（サーバーの記録で ${fmtMs(readme.serverMs)}）、上限 ${readme.maxTotalTokens}、状態 ${readme.status}${timedOutText(readme)}`);
  if (ran(budget)) {
    if (budget.create.error) v5parts.push(`上限で止まるか: 確かめられなかった（${budget.create.error}）`);
    else v5parts.push(`上限 ${budget.maxTotalTokens} で止まるか: ${budget.status === 'incomplete' ? 'はい' : 'いいえ'}（状態 ${budget.status}、${budget.usage ? `合計 ${budget.usage.total_tokens}` : '`usage` なし'}）`);
  }
  const v5 = v5parts.join('<br>') || notRun(readme);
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
    ['4', 'README.md を書き直させて、パスを指定して取り出せるか', readmeLine(readme, sha)],
    ['5', '使ったトークンと時間、`max_total_tokens` で止まるか', v5],
    ['6', '回数の上限に当たったときの返り方', v6],
    ['7', '範囲の外の変更が反映されないか', scopeLine(readme)],
    ['8', '秘密の値がサンドボックスに渡っていないか', secretLine(results)],
  ];
}

export function renderSummary(results, ctx) {
  const lines = [];
  lines.push('# ドキュメント担当のクラウド実行の検証（#280、#291）', '');
  lines.push(`- 実行: ${ctx.when}、main の ${short(ctx.sha) || '?'}、エージェント \`${AGENT}\`、モデル \`${MODEL}\``);
  lines.push(`- Secrets と Variables: \`GEMINI_API_KEY\` ${ctx.hasKey ? 'あり' : 'なし'}、\`DOCS_APP_PRIVATE_KEY\` ${ctx.hasAppKey ? 'あり' : 'なし'}、\`DOCS_APP_ID\` ${ctx.appId ? (/^\d+$/.test(ctx.appId) ? 'あり（数字）' : 'あり（数字ではない）') : 'なし'}`);
  lines.push('- 道具: `code_execution` だけ（Google 検索と URL の取得は切った）。どの回も `max_total_tokens` を付け、通信を切った（`disabled`）。エージェントには、API キーも GitHub の認証情報も渡していない。レポジトリには何も書き込んでいない');
  const failed = failures(results);
  if (failed.length > 0) lines.push(`- **検証未達**: ${failed.join('／')}。秘密の値が入っていたものは、成果物にも要約にも入れていない`);
  lines.push('');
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
    if (r.base) lines.push(`- 基準: ${baseText(r, ctx.sha)}`);
    for (const f of r.taken ?? []) lines.push(`- \`${f.rel}\`: ${f.state}${f.bytes != null ? `（${f.bytes} バイト）` : ''}`);
    if (r.tree) lines.push(`- 全体の一覧: ${r.tree.held ? `保留（${r.tree.held}）` : `${r.tree.pages} ページ、ファイル ${r.tree.files} 個`}`);
    if (r.pollErrors.length > 0) lines.push(`- 問い合わせの誤り: ${r.pollErrors.map((e) => e.error).join('／')}`);
    if (r.collectError) lines.push(`- 取り出しの誤り: ${r.collectError}`);
    for (const l of r.leaks ?? []) lines.push(`- **秘密の値が入っていた**（保存していない）: ${l.where}（この実行の ${l.kinds.join('・')}）`);
    if (r.held) lines.push(`- エージェントが書いたもの（取り出したファイル、一覧のファイルの名前、報告、最後の答え、応答の手順）は保存しなかった: ${r.held}`);
    if (r.envDeleted) lines.push(`- サンドボックス: ${r.envDeleted}`);
    lines.push('');
    if (r.check?.raw) lines.push('check.sh の結果:', '', fence(r.check.raw), '');
    if (r.output) lines.push('エージェントの最後の答え（2000 字まで）:', '', fence(r.output.slice(0, 2000)), '');
    if (r.apply?.diff) {
      const diff = r.apply.diff.length > MAX_DIFF_CHARS ? `${r.apply.diff.slice(0, MAX_DIFF_CHARS)}\n…（長いので切った。全体は成果物の README.md.diff）` : r.apply.diff;
      lines.push(`基準（${short(r.apply.base)}）との差分:`, '', fence(diff, 'diff'), '');
    }
    for (const f of r.taken ?? []) {
      if (f.text != null) lines.push(`取り出した \`${f.rel}\`:`, '', fence(f.text, 'markdown'), '');
    }
    if (r.report != null) lines.push('エージェントの報告（`/workspace/out/report.md`）:', '', fence(r.report, 'markdown'), '');
    else if (r.reportHeld) lines.push(`エージェントの報告: ${r.reportHeld}`, '');
    else if (r.reportError) lines.push(`エージェントの報告を取り出せなかった: ${r.reportError}`, '');
  }
  lines.push('記録の全体（応答の JSON と、保存したときは、取り出した `extracted/README.md` と基準との差分 `README.md.diff`）は、この実行の成果物 `docs-agent-probe` にある（7 日）。');
  return `${lines.join('\n')}\n`;
}

// ---------------------------------------------------------------------------

export function parseOptions(env) {
  const probes = !env.PROBES ? DEFAULT_PROBES : env.PROBES === 'all' ? PROBE_KEYS : [env.PROBES];
  for (const p of probes) if (!PROBE_KEYS.includes(p)) throw new Error(`PROBES が正しくない: ${p}`);
  const readmeMaxTotalTokens = Number(env.README_MAX_TOTAL_TOKENS || README_DEFAULTS.maxTotalTokens);
  const readmeMaxMinutes = Number(env.README_MAX_MINUTES || README_DEFAULTS.maxMinutes);
  if (!Number.isInteger(readmeMaxTotalTokens) || readmeMaxTotalTokens < 1000 || readmeMaxTotalTokens > 2_000_000) {
    throw new Error('README_MAX_TOTAL_TOKENS は 1000 から 2000000 までの整数にする');
  }
  if (!Number.isFinite(readmeMaxMinutes) || readmeMaxMinutes < 1) throw new Error('README_MAX_MINUTES は 1 以上にする');
  // The waits asked for must fit in the time of the whole run.
  const others = probes.filter((p) => p !== 'readme').reduce((sum, p) => sum + FIXED_MINUTES[p], 0);
  const planned = others + (probes.includes('readme') ? readmeMaxMinutes : 0);
  if (planned > RUN_MAX_MINUTES) {
    throw new Error(`待つ時間の合計（${planned} 分）が、全体の上限（${RUN_MAX_MINUTES} 分）を超える。この項目の選び方では、README_MAX_MINUTES は ${RUN_MAX_MINUTES - others} までにする`);
  }
  return { probes, readmeMaxTotalTokens, readmeMaxMinutes, keep: env.KEEP_ENVIRONMENTS === 'true' };
}

/** Writes the summary so that a stopped step still leaves it (renamed into place). */
function saveSummary(outDir, results, ctx, secrets) {
  const summary = secrets.redact(renderSummary(results, ctx));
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
  nonce = randomBytes(32).toString('hex'),
} = {}) {
  const key = env.GEMINI_API_KEY ?? '';
  const outDir = env.OUT_DIR;
  const repo = env.REPO;
  if (!outDir || !repo || !env.REPO_DIR) throw new Error('OUT_DIR、REPO、REPO_DIR が要る');
  mkdirSync(outDir, { recursive: true });
  const opts = parseOptions(env);
  // Neither the key, nor the nonce, nor an HMAC is written anywhere: what
  // comes out of a sandbox is screened for them, and what is written is
  // blacked out (the HMACs that check.sh wrote are added as they are read).
  const secrets = secretSet({ key, nonce });
  const say = (line) => log(secrets.redact(String(line)));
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
  const defs = probeDefinitions({ repo, readmeMaxTotalTokens: opts.readmeMaxTotalTokens, readmeMaxMinutes: opts.readmeMaxMinutes, nonce });
  const api = createApi({ key, fetchImpl });
  // What the summary says if the step is stopped before a probe ends.
  for (const name of opts.probes) results[name] = { key: name, title: defs[name].title, skipped: 'スクリプトがこの項目より前で止まったので、呼んでいない' };
  saveSummary(outDir, results, ctx, secrets);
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
    saveSummary(outDir, results, ctx, secrets);
    say(`probe ${name}: creating an interaction`);
    let r;
    try {
      r = await runProbe(api, name, def, { now, sleep, pollSeconds, runDeadline, log: say });
    } catch (error) {
      r = { key: name, title: def.title, network: def.network, maxTotalTokens: def.body.agent_config.max_total_tokens, pollErrors: [], rateSeen: [], leaks: [] };
      r.create = { http: 0, error: `スクリプトの誤り: ${error.message}` };
    }
    say(`probe ${name}: HTTP ${r.create.http}, status ${r.status}`);
    if (r.create.http === 429) stopReason = '前の回で回数の上限に当たったので、呼ばなかった';
    try {
      await collect(api, r, def, { repoDir: env.REPO_DIR, outDir, now, stopAt, key, nonce, secrets });
    } catch (error) {
      r.collectError = `スクリプトの誤り: ${error.message}`;
    }
    // After collect, which adds the HMACs of the sandbox to what is looked for.
    screenAnswer(r, def, secrets);
    if (r.environmentId && !opts.keep) {
      const deleted = await api.deleteEnvironment(r.environmentId);
      r.envDeleted = deleted.ok ? '消した' : `消せなかった: ${deleted.error}`;
    } else if (r.environmentId) {
      r.envDeleted = `残した（${r.environmentId}）`;
    }
    results[name] = r;
    // What the screening above did not look at (errors, the paths of the
    // listing, the names of variables) is checked here as a whole, and blacked out.
    const record = () => JSON.stringify({ ...r, taken: r.taken?.map(({ text, ...rest }) => rest) }, null, 2);
    const rest = secrets.kinds(record());
    if (rest.length > 0) r.leaks.push({ where: '記録のほかの所（エラー、一覧のパス、変数の名前）', kinds: rest });
    writeFileSync(join(outDir, `${name}.json`), secrets.redact(record()));
    saveSummary(outDir, results, ctx, secrets);
  }
  const summary = saveSummary(outDir, results, ctx, secrets);
  say(summary);
  return { results, summary, ok: ctx.hasKey && failures(results).length === 0 };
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
          writeFileSync(join(process.env.OUT_DIR, 'summary.md'), `# ドキュメント担当のクラウド実行の検証（#280、#291）\n\n始められなかった: ${redact(String(error?.message ?? error), process.env.GEMINI_API_KEY)}\n`);
        } catch {
          // The log above has it.
        }
      }
      process.exitCode = 1;
    });
}
