#!/usr/bin/env node
// Start/publish jobs only. The agent has no access to either GitHub token.
import { existsSync, lstatSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createGithubClient, SIGN } from './docs-agent-gate.mjs';
import { assertClosingIssue, DOCS_BOT, hasSecrets, isInScope, marker, OUTCOMES, OWNER, parseMarkers, sanitize } from './docs-agent-lib.mjs';
import { FILE_BYTES, MAX_FILES, MAX_TOTAL_TOKENS, OUTPUT_BYTES } from './docs-agent-run.mjs';

const REPO = 'Rytaryu/OpenUT';
const SHA = /^[0-9a-f]{40}$/;
const AGENT_SIGN = '— ドキュメント担当 (Gemini 4 Hydrogen)';
const PM = new Set(['no_change', 'input_too_large', 'secret', 'partial']);
const SUCCESS = new Set(['pr', 'revised', 'answered']);
const MANAGEMENT_LABELS = new Set(['backlog', 'needs-human', 'waiting', 'deferred', 'needs-triage']);
// The area and attribute labels that a documentation PR takes over from its Issue
// (docs/project/roles/README.md, section 2.2). The PR's type is always 'documentation'.
const DOMAIN_LABELS = new Set(['dongle', 'connectivity', 'mapping', 'tracking', 'calibration', 'steamvr',
  'power', 'ui', 'cli', 'diagnostics', 'ci', 'automation', 'release', 'performance', 'security', 'accessibility']);
const MISSING = '（エージェントが書かなかった）';
const TRUNCATED = '\n（長いため、ここで省略しました。）';
const FAILURE_TEXT = {
  cancelled: '完了しませんでした。サーバーの側で取り消されました。原因はこちらからは分かりません。',
  failed: 'エージェントが完了しませんでした。',
  incomplete: `トークンの上限（${MAX_TOTAL_TOKENS.toLocaleString('ja-JP')}）で止まりました。`,
  timeout: '30 分で終わらなかったので、取り消しを要求しました。',
  other_status: 'エージェントが続けられない状態で止まりました。',
  api_error: 'API の呼び出しに失敗しました。',
  rate_limited: '無料枠の回数の上限に当たりました。',
  listing_incomplete: 'ファイルの一覧を最後まで読めませんでした。削除とは見なしていません。',
  invalid_output: 'エージェントが書いたものが検査に通りませんでした。',
  job_failed: 'エージェントのジョブが成果物を残さずに終わりました。',
  publish_error: 'GitHub への書き込みを完了できませんでした。',
  lost: '前の回が結果を書かずに終わりました。',
  no_change: '変えたファイルがありませんでした。PM に渡します。',
  input_too_large: '渡すものの大きさが inline の上限を超えました。PM に渡します。',
  secret: '秘密の形が見つかったので、何も残していません。PM に渡します。',
  partial: 'GitHub への書き込みが途中で止まりました。PM に渡します。',
};

class PublishError extends Error {
  constructor(operation, status, ambiguous = false) {
    super(`${operation}（HTTP ${status}）`);
    this.ambiguous = ambiguous;
  }
}
class Invalid extends Error {}
const invalid = () => { throw new Invalid('invalid_output'); };
const numeric = (value) => /^\d+$/.test(String(value));
const runLink = (repo, id) => `https://github.com/${repo}/actions/runs/${id}`;
const labelPath = (number, label) => `/issues/${number}/labels/${encodeURIComponent(label)}`;

function identity(appSlug, repo, runId) {
  if (appSlug !== 'openut-docs' || repo !== REPO || !numeric(runId)) {
    throw new Error('ドキュメント担当のアプリか実行情報を確認できませんでした。');
  }
}

function selectedOf(gate) {
  const selected = gate?.selected;
  if (!selected) return null;
  if (!['issue', 'pr'].includes(selected.kind) || !Number.isSafeInteger(selected.number) || selected.number < 1
    || !SHA.test(selected.baseSha ?? '') || !Number.isInteger(selected.attempt) || selected.attempt < 1 || selected.attempt > 3) invalid();
  return selected;
}

function validRef(ref) {
  return typeof ref === 'string' && /^refs\/heads\/docs\/[A-Za-z0-9][A-Za-z0-9._/-]*$/.test(ref)
    && !ref.includes('..') && !ref.includes('//') && !ref.endsWith('/')
    && !ref.split('/').some((part) => part.endsWith('.') || part.endsWith('.lock'));
}

/** Both GitHub clients use fixed-origin requests; only the app client mutates repository data. */
export function createPublisherClient({ repo = REPO, token = '', fetchImpl = fetch } = {}) {
  const reads = createGithubClient({ repo, token, fetchImpl });
  return { ...reads, async request(method, path, body) {
    if (!['POST', 'PATCH', 'DELETE'].includes(method) || typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//')) {
      throw new Error('GitHub への書き込み先が不正です。');
    }
    try {
      const response = await fetchImpl(`https://api.github.com/repos/${repo}${path}`, {
        method, redirect: 'error', signal: AbortSignal.timeout(30_000),
        headers: { Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28',
          'Content-Type': 'application/json', ...(token ? { Authorization: `Bearer ${token}` } : {}) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      let data = null;
      if (response.ok && response.status !== 204) data = await response.json();
      return { ok: response.ok, status: response.status, data };
    } catch { return { ok: false, status: 0, data: null }; }
  } };
}

async function write(gh, method, path, body, operation, visible = false) {
  let got;
  try { got = await gh.request(method, path, body); }
  catch { throw new PublishError(operation, 0, visible); }
  if (!got?.ok) throw new PublishError(operation, got?.status ?? 0, visible && !got?.status);
  return got.data;
}

async function get(gh, path, operation) {
  const got = await gh.get(path);
  if (!got?.ok) throw new PublishError(operation, got?.status ?? 0);
  return got.data;
}

async function removeLabel(gh, number, label) {
  const got = await gh.request('DELETE', labelPath(number, label));
  if (!got?.ok && got?.status !== 404) throw new PublishError('ラベルを外す', got?.status ?? 0);
}
const comment = (gh, number, body) => write(gh, 'POST', `/issues/${number}/comments`, { body }, '結果のコメントを書く');
const labelNames = (labels) => (labels ?? []).map((label) => typeof label === 'string' ? label : label?.name)
  .filter((name) => typeof name === 'string');

async function clearManagement(gh, number, keep) {
  const labels = await gh.list(`/issues/${number}/labels`);
  for (const label of new Set(labelNames(labels))) {
    if (label !== keep && (label.startsWith('role:') || MANAGEMENT_LABELS.has(label))) {
      await removeLabel(gh, number, label);
    }
  }
}

async function handoff(gh, number, role, classification = []) {
  // Role additions wake agents, so every stale management label must be gone first.
  // Refresh waiting so the sweep can identify a new request even at the same SHA.
  await clearManagement(gh, number, role === 'waiting' ? null : role);
  if (classification.length) {
    await write(gh, 'POST', `/issues/${number}/labels`, { labels: classification }, 'ラベルを付ける');
  }
  await write(gh, 'POST', `/issues/${number}/labels`, { labels: [role] }, 'ラベルを付ける');
}

/** Apply only the fixed actions produced by gate, including its start comment. */
export async function runStart({ gate, gh, appSlug, repo = REPO, runId } = {}) {
  identity(appSlug, repo, runId);
  const selected = selectedOf(gate);
  if (!Array.isArray(gate?.actions)) invalid();
  for (const action of gate.actions) {
    if (!Number.isSafeInteger(action.number) || action.number < 1) invalid();
    if (action.kind === 'comment') {
      if (typeof action.body !== 'string' || hasSecrets(action.body)) invalid();
    } else if (action.kind === 'labels') {
      if (!Array.isArray(action.remove) || !Array.isArray(action.add)
        || action.remove.length !== 1 || action.remove[0] !== 'role:docs'
        || action.add.length !== 1 || action.add[0] !== 'role:pm') invalid();
    } else invalid();
  }
  for (const action of gate.actions) {
    if (action.kind === 'comment') await comment(gh, action.number, action.body);
    else await handoff(gh, action.number, 'role:pm');
  }
  return { outcome: selected ? 'started' : 'no_work' };
}

function readText(path, limit) {
  const stat = lstatSync(path);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size > limit) invalid();
  const bytes = readFileSync(path);
  if (hasSecrets(bytes)) throw new Error('secret');
  try {
    const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    if (text.includes('\0')) invalid();
    return text;
  } catch (error) { if (error instanceof Invalid) throw error; invalid(); }
}

function artifact(resultDir, selected) {
  if (!resultDir || !existsSync(join(resultDir, 'result.json'))) return { result: { outcome: 'job_failed' }, files: new Map(), out: new Map() };
  try {
    if (lstatSync(resultDir).isSymbolicLink() || !lstatSync(resultDir).isDirectory()) invalid();
    const result = JSON.parse(readText(join(resultDir, 'result.json'), 2_000_000));
    if (!result || !OUTCOMES.includes(result.outcome)) invalid();
    if (result.outcome === 'secret') return { result: { outcome: 'secret' }, files: new Map(), out: new Map() };
    if (result.target && (result.target.number !== selected.number || result.target.kind !== selected.kind)) invalid();
    if (result.baseSha && result.baseSha !== selected.baseSha) invalid();
    const files = new Map();
    const out = new Map();
    const walk = (root, prefix = '') => {
      if (!existsSync(root)) return;
      if (lstatSync(root).isSymbolicLink() || !lstatSync(root).isDirectory()) invalid();
      for (const entry of readdirSync(root, { withFileTypes: true })) {
        const path = prefix ? `${prefix}/${entry.name}` : entry.name;
        if (hasSecrets(path)) throw new Error('secret');
        if (entry.isSymbolicLink()) invalid();
        if (entry.isDirectory()) walk(join(root, entry.name), path);
        else {
          if (!isInScope(path)) invalid();
          files.set(path, readText(join(root, entry.name), FILE_BYTES));
        }
      }
    };
    walk(join(resultDir, 'files'));
    if (files.size > MAX_FILES) invalid();
    const outRoot = join(resultDir, 'out');
    if (existsSync(outRoot) && (lstatSync(outRoot).isSymbolicLink() || !lstatSync(outRoot).isDirectory())) invalid();
    for (const name of ['pr.md', 'report.md', 'reply.md', 'clone-head.txt']) {
      const path = join(resultDir, 'out', name);
      if (existsSync(path)) out.set(name, readText(path, OUTPUT_BYTES));
    }
    const response = join(resultDir, 'response.json');
    if (existsSync(response)) readText(response, 64 << 20);
    if (hasSecrets(JSON.stringify(result))) throw new Error('secret');
    if (SUCCESS.has(result.outcome)) {
      if (!Array.isArray(result.changes) || !Array.isArray(result.droppedFiles)) invalid();
      const seen = new Set();
      for (const change of result.changes) {
        if (!isInScope(change.path) || seen.has(change.path) || !['added', 'modified', 'deleted'].includes(change.status)
          || !Number.isSafeInteger(change.added) || change.added < 0 || !Number.isSafeInteger(change.removed) || change.removed < 0
          || (change.status !== 'deleted' && !files.has(change.path))) invalid();
        seen.add(change.path);
      }
      if (result.droppedFiles.some((path) => typeof path !== 'string')) invalid();
    }
    return { result, files, out };
  } catch (error) {
    if (error?.message === 'secret') return { result: { outcome: 'secret' }, files: new Map(), out: new Map() };
    if (error instanceof Invalid) throw error;
    invalid();
  }
}

function section(text, name) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() === `## ${name}`);
  if (start < 0) return MISSING;
  const end = lines.findIndex((line, index) => index > start && /^##\s/.test(line));
  return lines.slice(start + 1, end < 0 ? undefined : end).join('\n').trim() || MISSING;
}

function metrics(result, url) {
  const total = result.usage?.total_tokens;
  const cached = result.usage?.total_cached_tokens;
  const validCount = (value) => Number.isSafeInteger(value) && value >= 0;
  const tokens = validCount(total) && validCount(cached) && cached <= total
    ? `${total.toLocaleString('ja-JP')}（キャッシュを除くと ${(total - cached).toLocaleString('ja-JP')}。上限 ${MAX_TOTAL_TOKENS.toLocaleString('ja-JP')}）`
    : validCount(total) ? total : '不明';
  return `実行: ${url}${Number.isFinite(result.elapsedMs) ? `（${(result.elapsedMs / 1000).toFixed(1)} 秒、トークン ${tokens}）` : ''}`;
}

function bounded(text, maximum) {
  if (text.length <= maximum) return text;
  return text.slice(0, Math.max(0, maximum - TRUNCATED.length)) + TRUNCATED.slice(0, maximum);
}

function droppedText(result, sanitizeText) {
  return `落としたファイル（範囲の外。PR に入れていない）: ${Array.isArray(result.droppedFiles) && result.droppedFiles.length
    ? sanitizeText(result.droppedFiles.join('、')) : 'なし'}`;
}

function resultComment(text, result, suffix, sanitizeText) {
  const room = 30_000 - suffix.length;
  const dropped = bounded(droppedText(result, sanitizeText), Math.floor(room / 3));
  return bounded(text, room - dropped.length - 2) + `\n\n${dropped}` + suffix;
}

function prBody({ number, title, result, text, url, sanitizeText }) {
  const safe = (value) => sanitizeText(String(value ?? ''), { kind: 'pr' });
  const clone = SHA.test(result.cloneHead ?? '') ? result.cloneHead.slice(0, 7) : '不明';
  const changed = bounded(result.changes.map((change) => `\`${change.path}\`（+${change.added} −${change.removed}）`).join('、') || 'なし', 8000);
  const dropped = bounded(result.droppedFiles.length ? safe(result.droppedFiles.join('、')) : 'なし', 8000);
  const parts = ['変更点', '根拠', '書けなかったこと・判断を仰ぎたい点'].map((name) => safe(section(text, name)));
  const render = () => `## 目的
#${number} の依頼（${safe(title)}）。

Closes #${number}

## 変更点
${parts[0]}

変えたファイル（仕組みが数えた）: ${changed}
落としたファイル（範囲の外。PR に入れていない）: ${dropped}

## 確認方法
文書だけの変更（CI が動く）。根拠（エージェントが書いた）:
${parts[1]}
根拠にした main: ${clone}。書き直す元: ${result.baseSha.slice(0, 7)}。

## 未解決・判断を仰ぎたい点
${parts[2]}

## 次の担当へ
- レビュー担当: \`docs/project/roles/docs.md\` の書き方の決まり、確かめていない機能を使えるものとして書いていないか、個人の情報、範囲（\`README.md\` と \`docs/guide/\` だけ）を見てください。

担当: ドキュメント担当 (Gemini 4 Hydrogen)
${metrics(result, url)}。Gemini API の Antigravity agent で書いた（\`docs/design/docs-agent.md\`）。`;
  let body = render();
  for (const index of [0, 1, 2].sort((a, b) => parts[b].length - parts[a].length)) {
    if (body.length <= 60_000) break;
    parts[index] = bounded(parts[index], Math.max(64, parts[index].length - (body.length - 60_000)));
    body = render();
  }
  if (body.length > 60_000) invalid();
  try { return assertClosingIssue(body, number); } catch { invalid(); }
}

async function history(gh, selected, outcome, repo, runId) {
  const comments = await gh.list(`/issues/${selected.number}/comments`);
  const events = comments.flatMap((entry) => parseMarkers(entry));
  const reset = events.findLastIndex((entry) => entry.kind === 'handback');
  const previous = events.slice(reset + 1).filter((entry) => entry.kind === 'result' && entry.run !== String(runId)).slice(-2);
  return [...previous, { outcome, run: runId }].map((entry) => `- ${entry.outcome}: ${runLink(repo, entry.run)}`).join('\n');
}

async function reportFailure({ gh, selected, result, outcome, repo, runId, url, sanitizeText, state = {}, onProgress = () => {} }) {
  const pm = PM.has(outcome) || selected.attempt >= 3;
  let body = FAILURE_TEXT[outcome] ?? FAILURE_TEXT.api_error;
  if (outcome === 'other_status' && ['requires_action', 'requires_continuation'].includes(result.status)) body += `\n状態: ${result.status}`;
  if (outcome === 'job_failed') body += `\nジョブの結果: ${['success', 'failure', 'cancelled', 'skipped'].includes(result.jobResult) ? result.jobResult : '不明'}`;
  if (outcome !== 'secret' && result.message) body += `\n\n${sanitizeText(String(result.message))}`;
  if (outcome === 'no_change' && state?.report) body += `\n\n${sanitizeText(state.report)}`;
  let suffix = state.prNumber ? `\n\n作成した PR: #${state.prNumber}` : '';
  if (state.operation) suffix += `\n完了できなかった操作: ${state.operation}`;
  if (selected.attempt >= 3 && !PM.has(outcome)) suffix += `\n\n3 回試したため、PM に渡します。\n${await history(gh, selected, outcome, repo, runId)}`;
  else if (!pm) suffix += `\n\n${selected.attempt}/3 回目。30 分以上あけて、もう一度試します。`;
  suffix += `\n\n${metrics(result, url)}\n${marker('result', { run: String(runId), outcome })}${pm ? `\n${marker('handback')}` : ''}\n\n${outcome === 'no_change' && state?.report ? AGENT_SIGN : SIGN}`;
  await comment(gh, selected.number, outcome === 'secret' ? bounded(body, 30_000 - suffix.length) + suffix
    : resultComment(body, result, suffix, sanitizeText));
  state.visible = true;
  onProgress(state);
  if (pm) await handoff(gh, selected.number, 'role:pm');
}

/** Validate everything before the first write, then follow the documented handoff order. */
export async function runPublish({ gate, resultDir, gh, dispatchGh = gh, appSlug, repo = REPO, runId, runNumber,
  sanitizeText = sanitize, jobResult = 'success', onProgress = () => {} } = {}) {
  identity(appSlug, repo, runId);
  let selected;
  let loaded;
  let body;
  let title;
  let commitSubject;
  let prClassification;
  let branch;
  let baseTree;
  const url = runLink(repo, runId);
  const state = { visible: false };
  try {
    selected = selectedOf(gate);
    if (!selected) return { outcome: 'no_work', dispatched: false };
    if (!numeric(runNumber)) invalid();
    branch = selected.kind === 'issue' ? `docs/issue-${selected.number}` : selected.headBranch;
    if (!validRef(`refs/heads/${branch}`)) invalid();
    loaded = artifact(resultDir, selected);
    if (loaded.result.outcome === 'job_failed') loaded.result.jobResult = jobResult;
    const { result, out } = loaded;
    if (SUCCESS.has(result.outcome)) {
      if (selected.kind === 'issue' && result.outcome !== 'pr') invalid();
      if (selected.kind === 'pr' && result.outcome === 'pr') invalid();
      if (selected.kind === 'issue') {
        const issue = await get(gh, `/issues/${selected.number}`, 'Issue を読む');
        if (issue?.user?.login !== OWNER || typeof issue.title !== 'string') invalid();
        prClassification = ['documentation', ...new Set(labelNames(issue.labels).filter((label) => DOMAIN_LABELS.has(label)))];
        const safeTitle = sanitizeText(issue.title).replace(/[\r\n\u2028\u2029]/g, ' ').slice(0, 180);
        title = `docs: ${safeTitle}（#${selected.number}）`;
        commitSubject = `docs: ${safeTitle} (#${selected.number})`;
        body = prBody({ number: selected.number, title: issue.title,
          result: { ...result, baseSha: selected.baseSha }, text: out.get('pr.md') ?? '', url, sanitizeText });
      } else {
        const pr = await get(gh, `/pulls/${selected.number}`, 'PR を読む');
        if (pr?.user?.login !== DOCS_BOT || pr.base?.ref !== 'main' || pr.head?.repo?.full_name !== repo
          || pr.head?.ref !== branch || pr.head?.sha !== selected.baseSha) throw new PublishError('PR の head を確認する', 422);
      }
      if (result.outcome !== 'answered') {
        const commit = await get(gh, `/git/commits/${selected.baseSha}`, '起点の tree を読む');
        if (!SHA.test(commit?.tree?.sha ?? '')) invalid();
        baseTree = commit.tree.sha;
        if (selected.kind === 'issue') {
          const existing = await gh.get(`/git/ref/heads/${branch}`);
          if (existing.ok) branch += `-${runNumber}`;
          else if (existing.status !== 404) throw new PublishError('ブランチの有無を確認する', existing.status);
          if (!validRef(`refs/heads/${branch}`)) invalid();
        }
      }
    }
  } catch (error) {
    if (error instanceof Invalid) return { outcome: 'invalid_output', dispatched: false };
    loaded ??= { result: {} };
    loaded.result = { ...loaded.result, outcome: 'publish_error', message: error instanceof PublishError ? error.message : '公開の準備を完了できませんでした。' };
  }
  let outcome = loaded.result.outcome;
  try {
    const { result, files, out } = loaded;
    if (SUCCESS.has(outcome)) {
      if (outcome !== 'answered') {
        const tree = [];
        for (const change of result.changes) {
          if (!isInScope(change.path)) invalid();
          let sha = null;
          if (change.status !== 'deleted') {
            const blob = await write(gh, 'POST', '/git/blobs', { content: files.get(change.path), encoding: 'utf-8' }, 'blob を作る');
            if (!SHA.test(blob?.sha ?? '')) throw new PublishError('blob の応答を確認する', 0);
            sha = blob.sha;
          }
          tree.push({ path: change.path, mode: '100644', type: 'blob', sha });
        }
        const madeTree = await write(gh, 'POST', '/git/trees', { base_tree: baseTree, tree }, 'tree を作る');
        if (!SHA.test(madeTree?.sha ?? '')) throw new PublishError('tree の応答を確認する', 0);
        const message = `${selected.kind === 'issue' ? commitSubject : `docs: レビューの指摘に対応 (#${selected.number})`}\n\nRole: ドキュメント担当 (Gemini 4 Hydrogen)\n${url}`;
        const commit = await write(gh, 'POST', '/git/commits', { message, tree: madeTree.sha, parents: [selected.baseSha] }, 'commit を作る');
        if (!SHA.test(commit?.sha ?? '')) throw new PublishError('commit の応答を確認する', 0);
        state.commitSha = commit.sha;
        if (selected.kind === 'issue') await write(gh, 'POST', '/git/refs', { ref: `refs/heads/${branch}`, sha: commit.sha }, 'ref を作る', true);
        else await write(gh, 'PATCH', `/git/refs/heads/${branch}`, { sha: commit.sha, force: false }, 'ref を進める', true);
        state.visible = true;
        onProgress(state);
        if (selected.kind === 'issue') {
          const pr = await write(gh, 'POST', '/pulls', { title, body, head: branch, base: 'main' }, 'PR を作る', true);
          if (!Number.isSafeInteger(pr?.number) || pr.number < 1) throw new PublishError('PR の応答を確認する', 0, true);
          state.prNumber = pr.number;
          onProgress(state);
        }
      }
      // Only the handoff sweep can verify all six checks and request review.
      if (selected.kind === 'issue') {
        await handoff(gh, state.prNumber, 'waiting', prClassification);
        await removeLabel(gh, selected.number, 'role:docs');
        await comment(gh, selected.number, resultComment(sanitizeText(out.get('report.md') ?? MISSING), result,
          `\n\nPR: #${state.prNumber}\n${metrics(result, url)}\n${marker('result', { run: String(runId), outcome: 'pr' })}\n\n${AGENT_SIGN}`, sanitizeText));
      } else {
        await comment(gh, selected.number, resultComment(sanitizeText(out.get('reply.md') ?? MISSING), result,
          `\n\n${metrics(result, url)}\n${marker('result', { run: String(runId), outcome })}\n\n${AGENT_SIGN}`, sanitizeText));
        state.visible = true;
        onProgress(state);
        await handoff(gh, selected.number, 'waiting');
      }
    } else {
      state.report = out?.get('report.md');
      await reportFailure({ gh, selected, result, outcome, repo, runId, url, sanitizeText, state, onProgress });
    }
  } catch (error) {
    outcome = state.visible || error?.ambiguous ? 'partial' : 'publish_error';
    state.operation = error instanceof PublishError ? error.message : '公開を続ける';
    onProgress(state);
    await reportFailure({ gh, selected, result: loaded.result, outcome, repo, runId, url, sanitizeText, state, onProgress });
  }
  // The target is complete even if waking the remaining backlog fails.
  state.completedOutcome = outcome;
  onProgress(state);
  const answer = { outcome, ...(state.prNumber ? { prNumber: state.prNumber } : {}),
    ...(state.commitSha ? { commitSha: state.commitSha } : {}), dispatched: false };
  if (gate.remaining) {
    try {
      await write(dispatchGh, 'POST', '/actions/workflows/docs-agent.yml/dispatches', { ref: 'main' }, '次の回を起こす');
      answer.dispatched = true;
    } catch {
      answer.dispatchFailed = true;
      console.warn('::warning::次の回を起動できませんでした。残りの仕事は1時間ごとの定期実行で確認します。');
    }
  }
  return answer;
}

/** CLI holds only app/Actions tokens. Agent results are read solely from the downloaded artifact. */
export async function runPublishCli({ env = process.env, argv = [], fetchImpl = fetch, gh, dispatchGh } = {}) {
  const mode = argv[0] ?? env.MODE;
  if (!['start', 'publish', 'recover'].includes(mode) || argv.length > 1) throw new Error('公開の引数が不正です。');
  const repo = env.REPO ?? env.GITHUB_REPOSITORY ?? REPO;
  identity(env.DOCS_APP_SLUG, repo, env.GITHUB_RUN_ID);
  const gate = JSON.parse(readFileSync(env.GATE_FILE, 'utf8'));
  const app = gh ?? createPublisherClient({ repo, token: env.DOCS_TOKEN, fetchImpl });
  const common = { gate, gh: app, appSlug: env.DOCS_APP_SLUG, repo, runId: env.GITHUB_RUN_ID };
  if (mode === 'start') return runStart(common);
  if (mode === 'recover') {
    const selected = selectedOf(gate);
    if (!selected) return { outcome: 'no_work' };
    let state = {};
    try { state = JSON.parse(readFileSync(env.PUBLISH_STATE, 'utf8')); } catch { /* No visible write was recorded. */ }
    if (OUTCOMES.includes(state.completedOutcome)) return { outcome: state.completedOutcome };
    const outcome = state.visible ? 'partial' : 'publish_error';
    await reportFailure({ ...common, selected, result: {}, outcome, url: runLink(repo, env.GITHUB_RUN_ID), sanitizeText: sanitize, state });
    return { outcome };
  }
  return runPublish({ ...common, resultDir: env.RESULT_DIR, runNumber: env.GITHUB_RUN_NUMBER,
    dispatchGh: dispatchGh ?? createPublisherClient({ repo, token: env.GITHUB_TOKEN, fetchImpl }), jobResult: env.AGENT_RESULT,
    onProgress: (state) => { if (env.PUBLISH_STATE) writeFileSync(env.PUBLISH_STATE, JSON.stringify(state)); } });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runPublishCli({ argv: process.argv.slice(2) }).catch(() => {
    console.error('ドキュメント担当の公開を完了できませんでした。');
    process.exitCode = 1;
  });
}
