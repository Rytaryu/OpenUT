#!/usr/bin/env node
// Read-only work selection. A later job applies these fixed comments and labels.
import { appendFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { closingIssues } from './handoff.mjs';
import { DOCS_BOT, OWNER, marker, parseMarkers, redactSecrets, sanitize } from './docs-agent-lib.mjs';

export const DAILY_LIMIT = 6;
export const ATTEMPT_LIMIT = 3;
export const DAY_MS = 24 * 60 * 60_000;
export const LOST_MS = 90 * 60_000;
export const BACKOFF_MS = 30 * 60_000;
export const SIGN = '— ドキュメント担当の起動のしくみ（GitHub Actions。docs/design/docs-agent.md）';
const PM_OUTCOMES = new Set(['no_change', 'input_too_large', 'secret', 'partial']);
const RETRY_OUTCOMES = new Set(['cancelled', 'failed', 'incomplete', 'timeout', 'other_status', 'api_error',
  'rate_limited', 'listing_incomplete', 'invalid_output', 'job_failed', 'publish_error', 'lost']);
const repoPattern = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/;

/** A GET-only GitHub client; pagination never follows a server-supplied URL. */
export function createGithubClient({ repo, token = '', fetchImpl = fetch }) {
  if (!repoPattern.test(repo)) throw new Error('レポジトリの指定が不正です。');
  async function get(path) {
    if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//')) {
      throw new Error('GitHub の読み取り先が不正です。');
    }
    try {
      const response = await fetchImpl(`https://api.github.com/repos/${repo}${path}`, {
        method: 'GET', redirect: 'error', signal: AbortSignal.timeout(30_000),
        headers: { Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28',
          ...(token ? { Authorization: `Bearer ${token}` } : {}) },
      });
      const data = response.ok ? await response.json() : null;
      return { ok: response.ok, status: response.status, data, headers: response.headers };
    } catch {
      // Neither transport diagnostics nor a response body can leak credentials.
      throw new Error('GitHub の読み取りに失敗しました。');
    }
  }
  async function list(path) {
    const result = [];
    const url = new URL(path, 'https://api.github.com');
    for (let page = 1; page <= 1000; page += 1) {
      url.searchParams.set('per_page', '100');
      url.searchParams.set('page', String(page));
      const response = await get(url.pathname + url.search);
      if (!response.ok || !Array.isArray(response.data)) {
        throw new Error(`GitHub の一覧を読み切れませんでした（HTTP ${response.status}）。`);
      }
      result.push(...response.data);
      const more = /rel="next"/.test(response.headers?.get?.('link') ?? '');
      if (!more && response.data.length < 100) return result;
    }
    throw new Error('GitHub の一覧のページ数が上限を超えました。');
  }
  return { get, list };
}

function eventsOf(comments) {
  return comments.flatMap((comment, order) => {
    const at = Date.parse(comment.created_at);
    if (!Number.isFinite(at)) return [];
    return parseMarkers(comment).map((entry, index) => ({ ...entry, at, order, index,
      id: Number.isSafeInteger(comment.id) ? comment.id : order }));
  }).sort((a, b) => a.at - b.at || a.id - b.id || a.order - b.order || a.index - b.index);
}

const comment = (number, body) => ({ kind: 'comment', number, body: `${body}\n\n${SIGN}` });
const labels = (number) => ({ kind: 'labels', number, remove: ['role:docs'], add: ['role:pm'] });
const runUrl = (repo, run) => `https://github.com/${repo}/actions/runs/${run}`;
function handback(number, reason, events, repo, currentRun) {
  const results = events.filter((event) => event.kind === 'result').slice(-ATTEMPT_LIMIT);
  const history = results.map((event) => `- ${event.outcome}: ${runUrl(repo, event.run)}`).join('\n');
  return [comment(number, `${reason}\n\n実行: ${runUrl(repo, currentRun)}${history ? `\n\nこれまでの結果:\n${history}` : ''}\n${marker('handback')}`), labels(number)];
}

function eligiblePr(pr, comments, repo) {
  if (pr.user?.login !== DOCS_BOT) return 'ドキュメント担当のアプリが作った PR ではないため、PM に渡します。';
  if (pr.head?.repo?.full_name !== repo || !/^docs\/.+/.test(pr.head?.ref ?? '')
    || pr.base?.ref !== 'main' || (pr.base?.repo?.full_name && pr.base.repo.full_name !== repo)) {
    return 'このレポジトリの docs/ ブランチから main に向けた PR ではないため、PM に渡します。';
  }
  if (pr.mergeable === false || pr.mergeable_state === 'dirty') return '競合があるため、PM に渡します。';
  const latest = eventsOf(comments).filter((event) => event.kind === 'result').at(-1)?.at;
  const since = latest ?? Date.parse(pr.created_at);
  if (!Number.isFinite(since) || !comments.some((entry) => entry.user?.login === OWNER
    && Date.parse(entry.created_at) > since)) {
    return '前の結果より後にオーナーのアカウントからの指摘がないため、PM に渡します。';
  }
  return null;
}

/** Pure plan over read-only APIs. No mutation methods are accepted or called. */
export async function planGate({ gh, repo = 'Rytaryu/OpenUT', ref = 'refs/heads/main',
  eventName = 'schedule', triggeringActor = OWNER, sha, runId, now = Date.now() }) {
  const plan = { selected: null, remaining: false, actions: [], reason: null };
  if (ref !== 'refs/heads/main') return { ...plan, reason: 'not_main' };
  if (!['schedule', 'workflow_dispatch'].includes(eventName)
    || (eventName === 'workflow_dispatch' && ![OWNER, 'github-actions[bot]'].includes(triggeringActor))) {
    return { ...plan, reason: 'untrusted_trigger' };
  }
  if (!repoPattern.test(repo) || !/^[0-9a-f]{40}$/i.test(sha ?? '') || !/^\d+$/.test(String(runId))
    || !Number.isFinite(now)) throw new Error('gate の実行情報が不正です。');
  const paused = await gh.get('/contents/docs/project/PAUSED?ref=main');
  if (paused.ok) return { ...plan, reason: 'paused' };
  if (paused.status !== 404) throw new Error(`PAUSED の有無を確認できませんでした（HTTP ${paused.status}）。`);

  const issues = await gh.list('/issues?state=open&labels=role%3Adocs');
  const openPrs = await gh.list('/pulls?state=open');
  const daily = await gh.list(`/issues/comments?since=${encodeURIComponent(new Date(now - DAY_MS).toISOString())}`);
  const globalStarts = eventsOf(daily).filter((event) => event.kind === 'start' && event.at > now - DAY_MS && event.at <= now);
  const candidates = [];
  // The issues endpoint also returns PRs. Never treat a closed list entry as work.
  for (const entry of issues.filter((item) => item.state === 'open').sort((a, b) => a.number - b.number)) {
    if (!Number.isSafeInteger(entry.number) || entry.number < 1) throw new Error('対象の番号が不正です。');
    const comments = await gh.list(`/issues/${entry.number}/comments`);
    let item = entry;
    const kind = entry.pull_request ? 'pr' : 'issue';
    let reason;
    if (kind === 'pr') {
      const detail = await gh.get(`/pulls/${entry.number}`);
      if (!detail.ok) throw new Error(`PR を確認できませんでした（HTTP ${detail.status}）。`);
      item = detail.data;
      if (item?.state !== 'open') continue;
      reason = eligiblePr(item, comments, repo);
    } else if (entry.user?.login !== OWNER) {
      reason = 'オーナーのアカウントが作った Issue ではないため、PM に渡します。';
    } else if (openPrs.some((pr) => pr.state === 'open' && pr.user?.login === DOCS_BOT
      && closingIssues(pr.body).includes(entry.number))) {
      reason = 'この Issue を完了するドキュメント担当の open の PR があるため、PM に渡します。';
    }
    const allEvents = eventsOf(comments);
    const reset = allEvents.findLastIndex((event) => event.kind === 'handback');
    const events = allEvents.slice(reset + 1);
    if (reason) {
      plan.actions.push(...handback(entry.number, reason, [], repo, runId));
      continue;
    }
    const stale = [];
    let active = false;
    for (const start of events.filter((event) => event.kind === 'start')) {
      if (events.some((event) => event.kind === 'result' && event.run === start.run && event.at >= start.at)) continue;
      if (now - start.at < LOST_MS) active = true;
      else stale.push({ kind: 'result', run: start.run, outcome: 'lost', at: now });
    }
    for (const lost of stale) {
      plan.actions.push(comment(entry.number, `前の回（${runUrl(repo, lost.run)}）が、結果を書かずに終わりました。\n\n実行: ${runUrl(repo, runId)}\n${marker('result', lost)}`));
    }
    if (active) continue;
    const starts = events.filter((event) => event.kind === 'start' && event.at > now - DAY_MS && event.at <= now);
    const lastResult = events.filter((event) => event.kind === 'result').at(-1);
    if (starts.length >= ATTEMPT_LIMIT) {
      plan.actions.push(...handback(entry.number, '24 時間に 3 回試したため、PM に渡します。', [...events, ...stale], repo, runId));
      continue;
    }
    if (PM_OUTCOMES.has(lastResult?.outcome)) {
      plan.actions.push(...handback(entry.number, '前の結果は PM の判断が必要なため、PM に渡します。', events, repo, runId));
      continue;
    }
    if (RETRY_OUTCOMES.has(lastResult?.outcome) && now - lastResult.at < BACKOFF_MS) continue;
    const baseSha = kind === 'pr' ? item.head?.sha : sha;
    if (!/^[0-9a-f]{40}$/i.test(baseSha ?? '')) throw new Error('起点のコミットを確認できませんでした。');
    candidates.push({ kind, number: entry.number, baseSha, headBranch: kind === 'pr' ? item.head.ref : null,
      attempt: starts.length + 1, events, deferred: allEvents.some((event) => event.kind === 'deferred' && Date.parse(event.until) > now) });
  }
  candidates.sort((a, b) => Number(a.kind !== 'pr') - Number(b.kind !== 'pr') || a.number - b.number);
  if (globalStarts.length >= DAILY_LIMIT) {
    const until = new Date(globalStarts[globalStarts.length - DAILY_LIMIT].at + DAY_MS).toISOString();
    for (const candidate of candidates) {
      if (candidate.deferred) continue;
      plan.actions.push(comment(candidate.number, `1 日の上限（${DAILY_LIMIT} 回）に達したので、${until} 以降に続けます。\n\n実行: ${runUrl(repo, runId)}\n${marker('deferred', { until })}`));
    }
    plan.reason = 'daily_limit';
    return plan;
  }
  const chosen = candidates[0];
  if (!chosen) return { ...plan, reason: 'no_work' };
  plan.selected = { kind: chosen.kind, number: chosen.number, baseSha: chosen.baseSha,
    headBranch: chosen.headBranch, attempt: chosen.attempt };
  plan.remaining = candidates.length > 1;
  const jst = new Date(now + 9 * 60 * 60_000).toISOString().slice(0, 16).replace('T', ' ');
  plan.actions.push(comment(chosen.number, `着手: ドキュメント担当 ${jst} JST\n\nクラウドで動かします（${runUrl(repo, runId)}。この対象で ${chosen.attempt} 回目。24 時間に 3 回まで）。\n${marker('start', { run: String(runId), attempt: chosen.attempt })}`));
  return plan;
}

/** Persist a plan locally; dry runs write only the job summary and never API mutations. */
export async function runGate({ env = process.env, fetchImpl = fetch, gh, now = Date.now() } = {}) {
  const repo = env.REPO ?? env.GITHUB_REPOSITORY;
  const dryRun = env.DRY_RUN === 'true';
  if (!repoPattern.test(repo ?? '') || (!dryRun && (!env.OUT_DIR || !env.GITHUB_OUTPUT))) {
    throw new Error('gate の保存先かレポジトリが指定されていません。');
  }
  const plan = await planGate({ gh: gh ?? createGithubClient({ repo, token: env.GITHUB_TOKEN, fetchImpl }), repo,
    ref: env.GITHUB_REF ?? '', eventName: env.GITHUB_EVENT_NAME ?? '', triggeringActor: env.GITHUB_TRIGGERING_ACTOR ?? '',
    sha: env.GITHUB_SHA, runId: env.GITHUB_RUN_ID, now });
  const json = JSON.stringify(plan);
  if (dryRun) {
    if (!env.GITHUB_STEP_SUMMARY) throw new Error('試しの回のジョブの要約の保存先がありません。');
    appendFileSync(env.GITHUB_STEP_SUMMARY, `# ドキュメント担当の仕事の選択（試しの回）\n\n${sanitize(json)}\n`);
  } else {
    mkdirSync(env.OUT_DIR, { recursive: true });
    writeFileSync(join(env.OUT_DIR, 'gate.json'), json + '\n');
    appendFileSync(env.GITHUB_OUTPUT, `gate=${json}\n`);
  }
  return plan;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runGate().catch(() => {
    // Do not print exception bodies from files, input documents or transports.
    console.error(redactSecrets('ドキュメント担当の仕事を選べませんでした。'));
    process.exitCode = 1;
  });
}
