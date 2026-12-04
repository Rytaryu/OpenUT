import { access } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

export const STALE_SCAN_DAYS = 9;
export const READ_FAIL_NOTIFY_HOURS = 26;
export const BUCKETS = ['critical', 'high', 'medium', 'low', 'error', 'warning', 'note', 'other'];
export const BOT = 'github-actions[bot]';
export const START = '<!-- openut-code-scanning:state -->';
export const END = '<!-- openut-code-scanning:end -->';
export const TITLE = 'Code Scanning のアラート（仕組みが数える）';
export const SIGN = '— Code Scanning の監視（GitHub Actions。docs/design/security-alerts.md）';
const HOUR = 3_600_000;
const counts = () => Object.fromEntries(BUCKETS.map((key) => [key, 0]));
const total = (value) => BUCKETS.reduce((sum, key) => sum + value[key], 0);
const timestamp = (value) => typeof value === 'string' && Number.isFinite(Date.parse(value));
const iso = (value) => new Date(value).toISOString();
const validCounts = (value) => value && typeof value === 'object' && !Array.isArray(value)
  && Object.keys(value).length === BUCKETS.length
  && BUCKETS.every((key) => Number.isSafeInteger(value[key]) && value[key] >= 0);
const copyCounts = (value) => Object.fromEntries(BUCKETS.map((key) => [key, value[key]]));
const maybeTime = (value) => value === null || timestamp(value);

export class ApiError extends Error {
  constructor(reason = 'temporary', status = null) {
    super('GitHub request failed');
    this.reason = reason;
    this.status = Number.isInteger(status) && status >= 100 && status <= 599 ? status : null;
  }
}

// Never include response bodies, URLs, credentials, or exception messages in public output.
export function createClient({ repo, token, fetchImpl = fetch }) {
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo ?? '')) throw new ApiError();
  return async (method, path, body) => {
    let response;
    try {
      response = await fetchImpl(`https://api.github.com/repos/${repo}${path}`, {
        method,
        headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.github+json',
          'X-GitHub-Api-Version': '2022-11-28', ...(body ? { 'Content-Type': 'application/json' } : {}) },
        ...(body ? { body: JSON.stringify(body) } : {}),
        signal: AbortSignal.timeout(30_000),
      });
    } catch { throw new ApiError(); }
    if (!response.ok) throw new ApiError(response.status === 403 ? 'permission'
      : response.status === 404 ? 'not_found' : 'temporary', response.status);
    let data;
    try { data = response.status === 204 ? null : await response.json(); }
    catch { throw new ApiError(); }
    return { data, date: response.headers.get('date') };
  };
}

export function severity(alert) {
  const rule = alert?.rule;
  if (BUCKETS.slice(0, 4).includes(rule?.security_severity_level)) return rule.security_severity_level;
  if (BUCKETS.slice(4, 7).includes(rule?.severity)) return rule.severity;
  return 'other';
}

function array(value) {
  if (!Array.isArray(value)) throw new ApiError();
  return value;
}

export async function readAlerts(api, now) {
  const alerts = [];
  let at = iso(now);
  try {
    for (let page = 1; page <= 11; page++) {
      const response = await api('GET', `/code-scanning/alerts?state=open&ref=refs/heads/main&per_page=100&page=${page}`);
      if (page === 1 && timestamp(response.date)) at = iso(response.date);
      const items = array(response.data);
      if (items.length > 100) throw new ApiError();
      // One empty boundary page distinguishes exactly 1,000 alerts from more than 1,000.
      if (alerts.length + items.length > 1000) throw new ApiError('too_many');
      // Keep only the two inputs to the count comparison, never alert identifiers or details.
      alerts.push(...items.map((alert) => ({ bucket: severity(alert),
        created: timestamp(alert?.created_at) ? iso(alert.created_at) : null })));
      if (items.length < 100) {
        const open = counts();
        for (const alert of alerts) open[alert.bucket]++;
        return { ok: true, at, open, alerts };
      }
    }
    throw new ApiError('too_many');
  } catch (error) {
    return { ok: false, reason: error instanceof ApiError ? error.reason : 'temporary',
      status: error instanceof ApiError ? error.status : null };
  }
}

export function scanHealth(run, jobs, now) {
  if (!run || !timestamp(run.created_at)) return { state: 'bad', at: null, jobs: 0, failed: 0 };
  const failed = jobs.filter((job) => job?.conclusion !== 'success').length;
  return { state: Date.parse(now) - Date.parse(run.created_at) > STALE_SCAN_DAYS * 24 * HOUR
      || run.conclusion !== 'success' || !jobs.length || failed ? 'bad' : 'ok',
    at: iso(run.created_at), jobs: jobs.length, failed };
}

export async function readScan(api, now) {
  try {
    let workflow;
    for (let page = 1; ; page++) {
      const items = array((await api('GET', `/actions/workflows?per_page=100&page=${page}`)).data?.workflows);
      workflow ??= items.find((item) => item?.path === 'dynamic/github-code-scanning/codeql');
      if (items.length < 100) break;
    }
    if (!workflow) return scanHealth(null, [], now);
    if (!Number.isSafeInteger(workflow.id) || workflow.id <= 0) throw new ApiError();
    const runs = array((await api('GET', `/actions/workflows/${workflow.id}/runs?branch=main&status=completed&per_page=100&page=1`)).data?.workflow_runs);
    if (runs.some((run, index) => !timestamp(run?.created_at)
      || (index > 0 && Date.parse(runs[index - 1].created_at) < Date.parse(run.created_at)))) throw new ApiError();
    if (!runs.length) return scanHealth(null, [], now);
    const run = runs[0];
    if (!Number.isSafeInteger(run.id) || run.id <= 0) throw new ApiError();
    const jobs = [];
    for (let page = 1; page <= 5; page++) {
      const items = array((await api('GET', `/actions/runs/${run.id}/jobs?filter=latest&per_page=100&page=${page}`)).data?.jobs);
      jobs.push(...items);
      if (items.length < 100) return scanHealth(run, jobs, now);
    }
    throw new ApiError();
  } catch (error) {
    return { state: 'unknown', at: null, jobs: 0, failed: 0,
      status: error instanceof ApiError ? error.status : null };
  }
}

export function initialState() {
  return { v: 2, ack: null, pending: null, lastOk: null, failSince: null, failNotified: false,
    scan: { state: 'unknown', okAt: null, since: null, notified: null } };
}

export function parseState(body) {
  try {
    const region = body.slice(body.indexOf(START) + START.length, body.indexOf(END));
    const match = region.match(/<!-- openut-code-scanning:data (.*?) -->/);
    const value = JSON.parse(match?.[1]);
    if (value.v !== 2 || !(value.ack === null || (timestamp(value.ack?.at) && validCounts(value.ack?.open)))
      || !(value.pending === null || validCounts(value.pending)) || !maybeTime(value.lastOk)
      || !maybeTime(value.failSince) || typeof value.failNotified !== 'boolean'
      || !['ok', 'bad', 'unknown'].includes(value.scan?.state) || !maybeTime(value.scan.okAt)
      || !maybeTime(value.scan.since) || ![null, 'bad', 'unknown'].includes(value.scan.notified)) return initialState();
    // Rebuild the allowed schema so even extra fields from edited state cannot be published.
    return { v: 2, ack: value.ack && { at: iso(value.ack.at), open: copyCounts(value.ack.open) },
      pending: value.pending && copyCounts(value.pending), lastOk: value.lastOk && iso(value.lastOk),
      failSince: value.failSince && iso(value.failSince), failNotified: value.failNotified,
      scan: { state: value.scan.state, okAt: value.scan.okAt && iso(value.scan.okAt),
        since: value.scan.since && iso(value.scan.since), notified: value.scan.notified } };
  } catch { return initialState(); }
}

export function plan(previous, alerts, scan, now) {
  const state = structuredClone(previous);
  const notice = {};
  let carried = false;
  if (alerts.ok) {
    state.lastOk = alerts.at;
    state.failSince = null;
    state.failNotified = false;
    const fresh = counts();
    for (const alert of alerts.alerts) {
      if (!previous.ack || !alert.created || Date.parse(alert.created) > Date.parse(previous.ack.at)) fresh[alert.bucket]++;
    }
    const n = counts();
    for (const key of BUCKETS) {
      const delta = Math.max(fresh[key], alerts.open[key] - (previous.ack?.open[key] ?? 0), 0);
      n[key] = Math.max(delta, previous.pending?.[key] ?? 0);
      carried ||= (previous.pending?.[key] ?? 0) > delta;
    }
    if (total(n)) {
      notice.alerts = { since: previous.ack?.at ?? null, n, open: copyCounts(alerts.open) };
      state.pending = n;
    }
  } else {
    state.failSince ??= iso(now);
    if (!state.failNotified && (!state.lastOk
      || Date.parse(now) - Date.parse(state.lastOk) > READ_FAIL_NOTIFY_HOURS * HOUR)) notice.fail = state.lastOk;
  }
  if (scan.state === 'ok') {
    state.scan = { state: 'ok', okAt: iso(now), since: null, notified: null };
  } else {
    state.scan.state = scan.state;
    state.scan.since ??= iso(now);
    if ((scan.state === 'bad' && state.scan.notified !== 'bad')
      || (scan.state === 'unknown' && state.scan.notified === null && (!state.scan.okAt
        || Date.parse(now) - Date.parse(state.scan.okAt) > READ_FAIL_NOTIFY_HOURS * HOUR))) {
      notice.scan = [scan.state, state.scan.since];
    }
  }
  if (!Object.keys(notice).length && alerts.ok) state.ack = { at: alerts.at, open: copyCounts(alerts.open) };
  return { state, notice, carried };
}

export function acknowledged(planned, alerts) {
  const state = structuredClone(planned.state);
  if (alerts.ok) state.ack = { at: alerts.at, open: copyCounts(alerts.open) };
  if (planned.notice.alerts) {
    state.pending = null;
  }
  if (Object.hasOwn(planned.notice, 'fail')) state.failNotified = true;
  if (planned.notice.scan) state.scan.notified = planned.notice.scan[0];
  return state;
}

const displayCounts = (value) => `${total(value)} 件（${BUCKETS.map((key) => `${key === 'other' ? 'そのほか' : key} ${value[key]}`).join('、')}）`;
const displayTime = (value) => value ? `${new Date(Date.parse(value) + 9 * HOUR).toISOString().slice(0, 16).replace('T', ' ')} JST` : 'なし';
const readReason = (alerts) => ({ permission: '権限がない', not_found: '見つからない',
  too_many: '多すぎる', temporary: '一時的に読めない' })[alerts.reason] ?? '一時的に読めない';
const statusText = (value) => Number.isInteger(value) && value >= 100 && value <= 599 ? `（HTTP ${value}）` : '';

export function managedBody(state, alerts, scan) {
  const scanText = scan.state === 'ok' ? `動いている（CodeQL の main の最後の実行: ${displayTime(scan.at)}。ジョブ ${scan.jobs} 個とも成功）`
    : scan.state === 'bad' ? `動いていない（最後の実行: ${displayTime(scan.at)}。ジョブ ${scan.jobs} 個、成功しなかったジョブ ${scan.failed} 個）${alerts.ok ? '。スキャンが動いていないので、0 件でも安全とは言えない' : ''}`
      : `分からない${statusText(scan.status)}${alerts.ok ? '。スキャンの様子が分からないので、0 件でも安全とは言えない' : ''}`;
  return `${START}\nCode Scanning の main の未解決のアラートを、仕組み（\`.github/workflows/security-alerts.yml\`）が数えて、この部分を書き換えます。件数、深刻度、時刻だけを書きます。アラートの番号や中身は書きません。権限のある人が Security のタブで中身を読みます（D-160）。\n\n`
    + `- 最後に読めた時刻: ${displayTime(state.lastOk)}\n`
    + `- main の未解決: ${alerts.ok ? displayCounts(alerts.open) : `分かりません（${readReason(alerts)}${statusText(alerts.status)}）`}\n`
    + `- 最後に知らせた・数え直した時刻: ${displayTime(state.ack?.at)}\n`
    + `- 知らせの途中: ${state.pending ? `少なくとも ${displayCounts(state.pending)}。次の回で知らせ直します` : 'なし'}\n`
    + `- スキャン: ${scanText}\n`
    + `- 読めなかった回: ${state.failSince ? `${displayTime(state.failSince)} から。件数は分かりません` : 'なし'}\n\n`
    + `<!-- openut-code-scanning:data ${JSON.stringify(state)} -->\n${END}`;
}

export function replaceManaged(body, region) {
  const start = body.indexOf(START);
  const end = body.indexOf(END, start + START.length);
  if (start < 0 || end < 0) throw new ApiError();
  return body.slice(0, start) + region + body.slice(end + END.length);
}

export const noticeMarker = (notice) => `<!-- openut-code-scanning:notice ${JSON.stringify(notice)} -->`;

export function noticeBody(planned, alerts) {
  const { notice, state, carried } = planned;
  const lines = [];
  if (notice.alerts) {
    if (notice.alerts.n.critical + notice.alerts.n.high > 0) lines.push('深刻なアラート（critical・high）が増えました');
    lines.push(`未解決のアラートが新しく開きました（少なくとも ${displayCounts(notice.alerts.n)}）。`,
      `いまの main の未解決: ${displayCounts(notice.alerts.open)}。権限のある人が Security のタブで中身を確かめてください。`);
    if (carried) lines.push('前の回で知らせ終えられなかった分を含みます。そのあとに閉じたものを含むことがあります。');
  }
  if (Object.hasOwn(notice, 'fail')) lines.push(`アラートの一覧が読めません（${readReason(alerts)}${statusText(alerts.status)}）。${displayTime(state.failSince)} から続いています。0 件ではなく分かりません。`);
  if (notice.scan) lines.push(`CodeQL の main のスキャンが${notice.scan[0] === 'bad' ? '動いていません' : '分かりません'}。${displayTime(state.scan.since)} から続いています。権限のある人が Security のタブと Actions を確かめてください。`);
  return [...lines, '', noticeMarker(notice), SIGN].join('\n');
}

export async function findStateIssue(api, log) {
  const matches = [];
  for (let page = 1; ; page++) {
    const items = array((await api('GET', `/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100&page=${page}`)).data);
    matches.push(...items.filter((item) => !item.pull_request && item.state === 'open'
      && item.user?.login === BOT && typeof item.body === 'string' && item.body.includes(START)));
    if (items.length < 100) break;
  }
  matches.sort((a, b) => Date.parse(a.created_at) - Date.parse(b.created_at) || a.number - b.number);
  if (matches.length > 1) log(`State issues: ${matches.length}`);
  if (!matches.length) return null;
  const issue = (await api('GET', `/issues/${matches[0].number}`)).data;
  if (typeof issue?.body !== 'string' || issue.user?.login !== BOT || !issue.body.includes(START)) throw new ApiError();
  return issue;
}

async function writeState(api, issue, region) {
  if (!issue) {
    const created = (await api('POST', '/issues', { title: TITLE,
      body: `${region}\n\n## 判定（PM が書く。仕組みは変えない）\n`, labels: ['maintenance', 'security'] })).data;
    if (!Number.isSafeInteger(created?.number) || created.number <= 0) throw new ApiError();
    return created;
  }
  const current = (await api('GET', `/issues/${issue.number}`)).data;
  if (typeof current?.body !== 'string') throw new ApiError();
  const body = replaceManaged(current.body, region);
  if (body !== current.body) await api('PATCH', `/issues/${issue.number}`, { body });
  return current;
}

async function hasNotice(api, number, marker) {
  for (let page = 1; page <= 10; page++) {
    const items = array((await api('GET', `/issues/${number}/comments?per_page=100&page=${page}`)).data);
    if (items.some((comment) => comment.user?.login === BOT && typeof comment.body === 'string' && comment.body.includes(marker))) return true;
    if (items.length < 100) return false;
  }
  return false;
}

export async function run({ api, now = new Date().toISOString(), dryRun = false,
  paused = async () => { try { await access('docs/project/PAUSED'); return true; } catch (error) {
    if (error.code === 'ENOENT') return false;
    throw new ApiError();
  } }, log = console.log } = {}) {
  try {
    if (await paused()) return 0;
    const issue = await findStateIssue(api, log);
    const [alerts, scan] = await Promise.all([readAlerts(api, now), readScan(api, now)]);
    const planned = plan(parseState(issue?.body ?? ''), alerts, scan, now);
    const notify = Object.keys(planned.notice).length > 0;
    log(alerts.ok ? `Open alerts: ${displayCounts(alerts.open)}; ${alerts.at}`
      : `Alerts unreadable${statusText(alerts.status)}`);
    if (dryRun) {
      log(`Dry run: body writes ${notify ? 2 : 1}; comments ${notify ? 1 : 0}; label updates ${notify ? 1 : 0}`);
      return !alerts.ok || scan.state === 'unknown' ? 1 : 0;
    }
    const current = await writeState(api, issue, managedBody(planned.state, alerts, scan));
    if (!notify) return !alerts.ok || scan.state === 'unknown' ? 1 : 0;
    if (!await hasNotice(api, current.number, noticeMarker(planned.notice))) {
      await api('POST', `/issues/${current.number}/comments`, { body: noticeBody(planned, alerts) });
    }
    await api('POST', `/issues/${current.number}/labels`, { labels: ['role:pm'] });
    let labelsFailed = false;
    for (const label of current.labels ?? []) {
      const name = typeof label === 'string' ? label : label?.name;
      if (typeof name === 'string' && name.startsWith('role:') && name !== 'role:pm') {
        try { await api('DELETE', `/issues/${current.number}/labels/${encodeURIComponent(name)}`); }
        catch { labelsFailed = true; }
      }
    }
    await writeState(api, current, managedBody(acknowledged(planned, alerts), alerts, scan));
    return !alerts.ok || scan.state === 'unknown' || labelsFailed ? 1 : 0;
  } catch (error) {
    log(`Monitor failed${statusText(error instanceof ApiError ? error.status : null)}`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = await run({ api: createClient({ repo: process.env.REPO, token: process.env.GITHUB_TOKEN }),
      dryRun: process.env.DRY_RUN === 'true' });
  } catch { console.log('Monitor failed'); process.exitCode = 1; }
}
