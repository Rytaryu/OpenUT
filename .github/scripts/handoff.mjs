#!/usr/bin/env node
// Mechanical hand-offs that must not wait for an AI role or the daily PM run
// (docs/project/roles/README.md, sections 6 and 7). No AI is involved.
//
//   1. Merge every open PR whose latest review is an APPROVE of its head commit
//      by the reviewer, once CI (ci.yml) has passed on that commit.
//   2. Close the Issues that the merged PRs complete ("Closes #N").
//   3. Release backlog Issues whose start conditions are now met.
//   4. Remove eligible head branches merged by this sweep, after retargeting.
//
// Each run is a full, idempotent sweep. A hand-off that was cut short (a label
// was changed but the wake comment could not be posted) is taken up again by
// the next sweep: the comment or label that marks a hand-off as done is always
// written last. Taking it up again never gives the role its label a second
// time: whether the label was given is read from the Issue's events, not from
// the labels, because a role that starts on a label may already have handed
// the work on. Env: GITHUB_TOKEN, REPO (owner/name),
// EVENTS_URL (the hand-off events server, tools/handoff-events: a role that
// ChatGPT runs is started by reporting its label there, with this job's OIDC
// token; needs `id-token: write`), EVENTS_AUDIENCE (optional),
// WAKE_PR (the number of the former wake PR, which no sweep touches; without
// EVENTS_URL the roles are woken by a comment on it, as before D-105),
// WAKE_TOKEN (optional; a token of the owner for those comments), CI_WORKFLOW
// (default ci.yml), BUILD_WORKFLOW (default build.yml; empty: no build is
// started), DRY_RUN=true (print the writes instead of making them).
//
// Based on the hand-off of Rytaryu/Solfege, without its Actions budget and its
// check-after-approval: this repository is public, so CI runs on every PR (D-8).

import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { readPrChecks } from './pr-checks.mjs';
import { mainCheckState, readMainHealth, syncMainIncidents, isMainRepair } from './main-health.mjs';
import { completeFiles, DOCS_OWNED, isDocsAppPr, isDocsAppUser, isTrustedPr, touchedPaths } from './pr-trust.mjs';
import { waitForMainCheck } from './main-check-followup.mjs';

export { touchedPaths } from './pr-trust.mjs';

export const SIGN = '— 受け渡しの仕組み（GitHub Actions。README の 6・7 章）';
export const RELEASE_ROLES = ['role:impl', 'role:design', 'role:ux', 'role:docs'];
export const MAX_OPEN_IMPL_PRS = 3;
export const MAX_RELEASES_PER_ROLE = 2;
export const CLOSE_LOOKBACK_DAYS = 7;
// Every PR is reviewed by one role, the reviewer, which works through this app (D-18).
export const REVIEWER_APP = 'chatgpt-codex-connector';
// A stand-in reviewer on the Claude side while the reviewer's app is unavailable
// (D-380). Its reviews count only when written before STAND_IN_REVIEWER_UNTIL and
// signed by the reviewer role, so other roles working through the same app
// (PM, design, UI/UX, the stand-in implementer) do not approve by accident.
export const STAND_IN_REVIEWER_APP = 'claude';
export const STAND_IN_REVIEWER_UNTIL = '2026-12-27T15:00:00Z';
export const STAND_IN_REVIEWER_SIGN = /^[—―-]\s*レビュー担当\s*[（(]Claude Opus 5\.6 xhigh[）)]\s*$/m;
// The account that the job's token writes as.
export const BOT = 'github-actions[bot]';
const API_DELAYS = [1000, 2000];
const SWEEP_DELAYS = [10_000, 30_000];
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

// Responses and transport errors are untrusted, and can reflect credentials.
// Redact before truncating so a partial token cannot survive the body prefix.
function safeDetail(value, secrets = []) {
  let text = String(value ?? '');
  for (const secret of secrets.filter((s) => typeof s === 'string' && s)) {
    text = text.split(secret).join('[redacted]');
  }
  return text
    .replace(/(https?:\/\/)[^/\s@]+@/gi, '$1[redacted]@')
    .replace(/\b(?:authorization|proxy-authorization)["']?\s*[:=]\s*[^\r\n<]+/gi, '[redacted header]')
    .replace(/\b(?:bearer|token)\s+(?!->)[^\s"'<>;,]+/gi, '[redacted]')
    .replace(/\b(?:access_token|id_token|token|password|secret)["']?\s*[:=]\s*["']?[^\s"'<>;,}]+/gi, '[redacted field]')
    .replace(/\b(?:gh[pousr]_[A-Za-z0-9_]+|github_pat_[A-Za-z0-9_]+)\b/g, '[redacted]')
    .replace(/[\u0000-\u001f\u007f]/g, ' ');
}

const under = (files, dir) => files.length > 0 && files.every((f) => f.startsWith(dir));
const appOf = (comment) => comment.performed_via_github_app?.slug ?? null;
const firstLine = (text) => (text ?? '').replace(/\r/g, '').split('\n')[0].trim();

export function mergeMethod(files) {
  return under(files, 'docs/') ? 'squash' : 'merge';
}

// What the PM looks after: documents that belong to no other role (the process
// and product documents, the research notes, a mix of several kinds), the
// documents at the top of the repository, and the hand-off itself.
const PM_OWNED = /^(docs\/|\.github\/|[^/]+\.md$|LICENSE$)/;
// What the documentation role writes (D-84, D-100): the README at the top of
// the repository and the user guide. A PR that also touches anything else is
// not a documentation PR.

/** The role that fixes this PR when it cannot be merged. */
export function authorRole(files) {
  if (under(files, 'docs/design/ui/')) return 'role:ux';
  if (under(files, 'docs/design/')) return 'role:design';
  if (files.length > 0 && files.every((f) => DOCS_OWNED.test(f))) return 'role:docs';
  if (files.length > 0 && files.every((f) => PM_OWNED.test(f))) return 'role:pm';
  return 'role:impl';
}

// Record who actually did the work. Infrastructure PRs can be written by the
// implementer even though their changed paths historically implied the PM.
export function originalRole(pr, comments, paths, owner) {
  if (pr.user?.login !== owner) {
    const repo = pr.base?.repo?.full_name;
    return isDocsAppPr(pr, repo) && isTrustedPr(pr, repo, paths) ? 'role:docs' : null;
  }
  for (const comment of comments) {
    if (comment.user?.login !== BOT) continue;
    const role = (comment.body ?? '').match(/<!-- handoff:author-role (role:(?:impl|design|ux|docs|pm)) -->/)?.[1];
    if (role) return role;
  }
  const names = { 実装担当: 'role:impl', 設計担当: 'role:design', 'UI/UX デザイン担当': 'role:ux',
    ドキュメント担当: 'role:docs', PM: 'role:pm', 'PM・PdM': 'role:pm' };
  const declared = (pr.body ?? '').replace(/\r/g, '').match(/^担当[:：]\s*([^\n(（]+)(?:\s*[（(][^\n]*[）)])?\s*$/m)?.[1]?.trim();
  return names[declared] ?? authorRole(paths);
}

/**
 * The latest review that counts: a comment starting with "REVIEW:" written on
 * the owner's account, either by the owner (no app) or through the reviewer's
 * app. Comments through any other app are ignored, so the roles on the Claude
 * side (PM, design, UI/UX) cannot approve. The implementer works through the
 * same app as the reviewer and cannot be told apart here: not reviewing one's
 * own work is a rule the roles keep.
 *
 * Until STAND_IN_REVIEWER_UNTIL, a review written through the Claude app also
 * counts when it carries the stand-in reviewer's signature line (D-380).
 */
export function latestReview(comments, owner) {
  const reviews = comments.filter(
    (c) => c.user?.login === owner && /^REVIEW:/.test(firstLine(c.body)) && isReviewerComment(c),
  );
  return reviews.at(-1) ?? null;
}

function isReviewerComment(comment) {
  const app = appOf(comment);
  if ([null, REVIEWER_APP].includes(app)) return true;
  if (app !== STAND_IN_REVIEWER_APP) return false;
  const written = Date.parse(comment.created_at ?? '');
  if (!(written < Date.parse(STAND_IN_REVIEWER_UNTIL))) return false;
  return STAND_IN_REVIEWER_SIGN.test((comment.body ?? '').replace(/\r/g, ''));
}

/**
 * An approval must name the commit it approved: the first SHA (7 or more hex
 * digits) on its "対象:" line has to be a prefix of the head SHA. SHAs elsewhere
 * in the comment (an earlier review, the base) do not count.
 */
export function isApprovalOf(review, headSha) {
  if (!review) return false;
  const body = (review.body ?? '').replace(/\r/g, '');
  if (!/^REVIEW:\s*APPROVE\b/.test(firstLine(body))) return false;
  const target = body.match(/^\s*対象[:：](.*)$/m)?.[1] ?? '';
  const sha = target.match(/\b[0-9a-f]{7,40}\b/)?.[0];
  return Boolean(sha) && headSha.startsWith(sha);
}

/** PRs that count toward the cap on open implementation PRs. */
export const isImplementationPr = (paths) => authorRole(paths) === 'role:impl';

const HOLD = /^\s*マージの条件[:：](.*)$/m;
const CLEAR = /^\s*マージの条件を確認[:：]\s*OK/m;
const edited = (c) => Boolean(c.updated_at) && c.updated_at !== c.created_at;

/**
 * A line starting with "マージの条件:" holds the merge. This repository is
 * public and every role writes on the owner's account, so who wrote a line,
 * where and when decides, not the text alone:
 *
 *  - A hold in the PR body lasts as long as the line is there. The time of an
 *    edit of the body cannot be read, so no comment lifts it: whoever checked
 *    the condition takes the line out of the body.
 *  - A hold in a comment on the owner's account (anyone else's comment changes
 *    nothing) is lifted by a later comment on that account with a line
 *    starting with "マージの条件を確認: OK". "Later" is measured from the last
 *    edit of the hold, so a condition that was changed needs a new
 *    confirmation, and a confirmation that was edited does not count at all.
 *  - A hold whose line names the owner ("マージの条件: オーナーの了承") is lifted
 *    only by the owner in person: the confirmation line, on this PR, after the
 *    hold, in a comment written without an app. The roles and this hand-off
 *    all write through apps, so none of them can stand in for the owner, and a
 *    reply of the owner to something else (another Issue, another topic)
 *    lifts nothing.
 */
export function isHeld(pr, comments, { owner }) {
  const holdOf = (text) => {
    const m = (text ?? '').replace(/\r/g, '').match(HOLD);
    return m ? { needsOwner: /オーナー/.test(m[1]) } : null;
  };
  if (holdOf(pr.body)) return true;
  let pending = [];
  for (const c of comments) {
    if (c.user?.login !== owner) continue;
    const body = (c.body ?? '').replace(/\r/g, '');
    if (CLEAR.test(body) && !edited(c)) {
      const inPerson = appOf(c) === null;
      pending = pending.filter(
        (h) => !(Date.parse(c.created_at) > Date.parse(h.at)) || (h.needsOwner && !inPerson),
      );
    }
    const hold = holdOf(body);
    if (hold) pending.push({ ...hold, at: c.updated_at ?? c.created_at });
  }
  return pending.length > 0;
}

/**
 * The state of CI on a commit, from the runs of the CI workflow with that head
 * SHA: the newest run decides. 'success', 'failure', or 'pending' (no run yet,
 * still running, or cancelled: nothing to act on).
 */
export function ciState(runs) {
  const newest = [...runs].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at))[0];
  if (!newest || newest.status !== 'completed') return { state: 'pending', run: newest ?? null };
  if (newest.conclusion === 'success') return { state: 'success', run: newest };
  if (['failure', 'timed_out', 'startup_failure'].includes(newest.conclusion)) return { state: 'failure', run: newest };
  return { state: 'pending', run: newest };
}

/** Parses the two header lines of a backlog Issue. Returns null when they are not machine-checkable. */
export function parseBacklog(body) {
  const text = (body ?? '').replace(/\r/g, '');
  const role = text.match(/^\s*担当[:：]\s*(role:[a-z-]+)\s*$/m)?.[1];
  const raw = text.match(/^\s*着手の条件[:：]\s*(.+)$/m)?.[1];
  if (!role || !RELEASE_ROLES.includes(role) || !raw) return null;
  const spec = raw.replace(/（[^）]*）/g, '').trim();
  if (spec === 'なし') return { role, conditions: [] };
  const conditions = [];
  for (const part of spec.split(/[、,]/).map((s) => s.trim()).filter(Boolean)) {
    const m = part.match(/^#(\d+)\s*が\s*(マージ済み|閉じている)$/);
    if (!m) return null;
    conditions.push({ number: Number(m[1]), kind: m[2] === 'マージ済み' ? 'merged' : 'closed' });
  }
  return conditions.length > 0 ? { role, conditions } : null;
}

/**
 * Issues of this repository that a PR completes: GitHub's closing keywords
 * ("Closes #N", "Fixes #N", "Resolves #N"...) in the PR body. "Refs #N" and
 * references to other repositories (owner/repo#N) are not included. Inline code
 * and fenced code blocks are examples, not completion declarations.
 */
export function closingIssues(body) {
  return closingIssuesIncludingCode(withoutMarkdownCode(body ?? ''));
}

/** Scan every closing phrase, including code, for the docs publication safety guard. */
export function closingIssuesIncludingCode(body) {
  const numbers = new Set();
  const keyword = /(?<![\w-])(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)[:：]?\s+#(\d+)\b/gi;
  for (const m of (body ?? '').matchAll(keyword)) numbers.add(Number(m[1]));
  return [...numbers];
}

function withoutMarkdownCode(body) {
  // Parse block structure before inline spans (CommonMark 3.1). Keep list
  // indentation on every line, not just lines that also open a code fence.
  const containers = [];
  const blocks = [];
  let paragraph = [];
  let fence = null;
  const quotePrefix = /^ {0,3}> ?/;
  const heading = /^ {0,3}#{1,6}(?: |$)/;
  const setext = /^ {0,3}(?:=+|-+) *$/;
  const thematic = /^ {0,3}(?:(?:\* *){3,}|(?:_ *){3,}|(?:- *){3,})$/;
  const listPrefix = (text) => {
    const match = /^( {0,3})([-+*]|\d{1,9}[.)])(?:( +)|$)/.exec(text);
    if (!match) return null;
    const width = match[1].length + match[2].length + (match[3]?.length <= 4 ? match[3].length : 1);
    return { width, ordered: /^\d/.test(match[2]), first: /^1[.)]$/.test(match[2]),
      nonempty: Boolean(text.slice(width).trim()) };
  };
  const fencePrefix = (text) => {
    const match = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(text);
    return match && (match[1][0] !== '`' || !match[2].includes('`')) ? match[1] : null;
  };
  const interrupts = (text) => quotePrefix.test(text) || listPrefix(text)
    || heading.test(text) || setext.test(text) || thematic.test(text) || fencePrefix(text);
  const flush = () => {
    if (paragraph.length) blocks.push(withoutCodeSpans(paragraph.join('\n')));
    paragraph = [];
  };
  for (let line of body.replace(/\r\n?/g, '\n').split('\n')) {
    // Markdown expands tabs to four-column stops, including list continuations.
    let added = 0;
    line = line.replace(/\t/g, (_, index) => {
      const width = 4 - ((index + added) % 4);
      added += width - 1;
      return ' '.repeat(width);
    });
    let content = line;
    let matched = 0;
    for (const container of containers) {
      if (container.kind === 'quote') {
        const prefix = quotePrefix.exec(content);
        if (!prefix) break;
        content = content.slice(prefix[0].length);
      } else if (!content.trim()) {
        content = ''; // Blank list continuations do not need indentation.
      } else {
        if (!content.startsWith(' '.repeat(container.width))) break;
        content = content.slice(container.width);
      }
      matched += 1;
    }
    if (matched < containers.length) {
      // Only a paragraph can continue lazily without its container markers.
      // A fence ends when its containing quote/list ends, even if unclosed.
      if (!fence && paragraph.length && content.trim() && !interrupts(content)) {
        paragraph.push(line);
        continue;
      }
      flush();
      containers.length = matched;
      fence = null;
    }
    if (fence) {
      const close = /^ {0,3}(`+|~+) *$/.exec(content);
      if (close && close[1][0] === fence[0] && close[1].length >= fence.length) fence = null;
      blocks.push('\0');
      continue;
    }
    if (paragraph.length && setext.test(content)) {
      flush();
      blocks.push('\0');
      continue;
    }
    // A new quote or list item starts a new block, even beside unmatched ticks.
    while (true) {
      const quote = quotePrefix.exec(content);
      const list = !thematic.test(content) && listPrefix(content);
      // Inside the same container, an empty new item cannot interrupt a
      // paragraph, and a new ordered list must start at 1 (CommonMark 5.2).
      if (!quote && (!list || (paragraph.length && (!list.nonempty || (list.ordered && !list.first))))) break;
      flush();
      if (quote) {
        containers.push({ kind: 'quote' });
        content = content.slice(quote[0].length);
      } else {
        containers.push({ kind: 'list', width: list.width });
        content = content.slice(list.width);
      }
    }
    const open = fencePrefix(content);
    if (open) {
      flush();
      fence = open;
      blocks.push('\0');
    } else if (!content.trim() || thematic.test(content) || (!paragraph.length && /^ {4}/.test(content))) {
      flush();
      blocks.push('\0');
    } else if (heading.test(content)) {
      flush();
      blocks.push(withoutCodeSpans(line));
    } else {
      paragraph.push(line);
    }
  }
  flush();
  // Non-whitespace barriers prevent text in separate blocks, or around code,
  // from forming a closing phrase that was not present in a single block.
  return blocks.join('\0');
}

function withoutCodeSpans(paragraph) {
  const runs = [...paragraph.matchAll(/`+/g)];
  let result = '';
  let end = 0;
  for (let i = 0; i < runs.length; i += 1) {
    const open = runs[i];
    let backslashes = 0;
    for (let at = open.index - 1; paragraph[at] === '\\'; at -= 1) backslashes += 1;
    // An escape makes only the first backtick literal, not the rest of its run.
    const escaped = backslashes % 2;
    const width = open[0].length - escaped;
    if (!width) continue;
    let close = i + 1;
    while (close < runs.length && runs[close][0].length !== width) close += 1;
    if (close === runs.length) continue; // An unmatched backtick run is literal prose.
    result += paragraph.slice(end, open.index + escaped) + '\0';
    end = runs[close].index + runs[close][0].length;
    i = close;
  }
  return result + paragraph.slice(end);
}

const marker = (kind, id) => `<!-- handoff:${kind} ${id} -->`;

/** The roles that an event starts (ChatGPT's tasks). The others start on the label or look for it. */
export const EVENT_ROLES = ['role:impl', 'role:review'];

/**
 * Reports a role label to the hand-off events server. The server accepts the
 * report because of the job's OIDC token (no secret is shared with it).
 */
export async function notifyEvents({ events, role, number, fetchImpl = fetch }) {
  if (!EVENT_ROLES.includes(role)) return false;
  let stage = 'OIDC token';
  let status;
  let idToken;
  const failure = (body) => Object.assign(new Error(
    `${stage} -> ${status ?? 'network'} ${safeDetail(body, [events.idTokenRequestToken, idToken]).slice(0, 200)}`,
  ), { status, safeDiagnostic: true });
  try {
    const asked = await fetchImpl(`${events.idTokenUrl}&audience=${encodeURIComponent(events.audience)}`, {
      headers: { authorization: `Bearer ${events.idTokenRequestToken}` },
      signal: AbortSignal.timeout(10_000),
    });
    status = asked.status;
    if (!asked.ok) throw failure(await asked.text());
    try { idToken = (await asked.json()).value; } catch { throw failure('invalid JSON'); }
    if (typeof idToken !== 'string' || !idToken) throw failure('missing OIDC value');
    stage = 'POST /notify';
    status = undefined;
    const res = await fetchImpl(`${events.url.replace(/\/$/, '')}/notify`, {
      method: 'POST',
      headers: { authorization: `Bearer ${idToken}`, 'content-type': 'application/json' },
      body: JSON.stringify({ role, number }),
      signal: AbortSignal.timeout(10_000),
    });
    status = res.status;
    if (!res.ok) throw failure(await res.text());
    return true;
  } catch (error) {
    // Do not attach raw fetch/JSON errors as causes or print them in a sweep.
    throw error?.safeDiagnostic ? error : failure('transport unavailable');
  }
}

export function createClient({ repo, token, wakeToken, events, fetchImpl = fetch, sleep = pause, log = console.log }) {
  const secrets = [token, wakeToken, events?.idTokenRequestToken];
  let rateLimitError = null;
  const counts = { total: 0, byMethod: {} };
  const numericHeader = (response, name) => {
    const value = response.headers?.get?.(name);
    return typeof value === 'string' && /^\d+$/.test(value) && Number.isSafeInteger(Number(value))
      ? Number(value) : undefined;
  };
  const defer = (response, kind) => {
    // No response body, path, or credentials are retained in this signal.
    rateLimitError ??= Object.assign(new Error(`GitHub API ${kind} rate limit (HTTP ${response.status})`), {
      rateLimited: true, kind, status: response.status, retryable: false,
      resetAt: numericHeader(response, 'x-ratelimit-reset'),
      retryAfter: numericHeader(response, 'retry-after'),
    });
    throw rateLimitError;
  };
  const failure = (method, path, status, text, reason) => Object.assign(
    new Error(`${safeDetail(method, secrets)} ${safeDetail(path, secrets)} -> ${status ?? 'network'} ${reason}: ${text ? safeDetail(text, secrets).slice(0, 200) : '[empty body]'}`),
    { status, retryable: reason !== 'request rejected' },
  );
  const call = async (method, path, body, useToken = token) => {
    if (rateLimitError) throw rateLimitError;
    const url = path.startsWith('http') ? path : `https://api.github.com/repos/${repo}${path}`;
    // Only reads can be replayed without knowing whether GitHub accepted an
    // earlier write. Writes fail upward to a fresh, idempotent full sweep.
    const attempts = method === 'GET' ? API_DELAYS.length + 1 : 1;
    for (let attempt = 0; ; attempt++) {
      if (rateLimitError) throw rateLimitError;
      let res;
      let text = '';
      let error;
      try {
        counts.total++;
        counts.byMethod[method] = (counts.byMethod[method] ?? 0) + 1;
        res = await fetchImpl(url, {
          method,
          headers: {
            authorization: `Bearer ${useToken}`,
            accept: 'application/vnd.github+json',
            'x-github-api-version': '2022-11-28',
            ...(body ? { 'content-type': 'application/json' } : {}),
          },
          body: body ? JSON.stringify(body) : undefined,
          signal: AbortSignal.timeout(10_000),
        });
        // Recognize primary exhaustion before reading/parsing a possibly
        // invalid body; it must never enter either retry loop.
        if ([403, 429].includes(res.status) && numericHeader(res, 'x-ratelimit-remaining') === 0) {
          defer(res, 'primary');
        }
        if (res.status === 429 || (res.status === 403 && numericHeader(res, 'retry-after') !== undefined)) {
          defer(res, 'secondary');
        }
        text = await res.text();
        if (res.status === 403 && /\bAPI rate limit exceeded\b/i.test(text)) defer(res, 'primary');
        if (res.status === 403 && /secondary rate limit|abuse detection/i.test(text)) defer(res, 'secondary');
      } catch (cause) {
        if (rateLimitError && cause === rateLimitError) throw cause;
        // Never retain a raw transport exception or its cause: either may
        // include a request URL, token, headers, or a private server reply.
        error = failure(method, path, res?.status, '', 'transport unavailable');
      }
      if (!error) {
        let data;
        try {
          if (!text && res.ok && ![204, 205].includes(res.status)) throw new Error('empty JSON response');
          data = text ? JSON.parse(text) : null;
        } catch {
          error = failure(method, path, res.status, text, 'invalid JSON');
        }
        if (!error && res.status < 500) return { ok: res.ok, status: res.status, data };
        error ??= failure(method, path, res.status, text, 'server unavailable');
      }
      if (attempt + 1 === attempts) throw error;
      log(`${error.message} (retry ${attempt + 2}/${attempts} after ${API_DELAYS[attempt]} ms)`);
      await sleep(API_DELAYS[attempt]);
    }
  };
  const must = async (method, path, body, useToken) => {
    const r = await call(method, path, body, useToken);
    if (!r.ok) throw failure(method, path, r.status, JSON.stringify(r.data), 'request rejected');
    return r.data;
  };
  const list = async (path) => {
    const out = [];
    for (let page = 1; ; page++) {
      const data = await must('GET', `${path}${path.includes('?') ? '&' : '?'}per_page=100&page=${page}`);
      const items = Array.isArray(data) ? data : (data.check_runs ?? data.workflow_runs ?? data.jobs);
      if (!Array.isArray(items)) throw new Error('GitHub list response is not an array');
      out.push(...items);
      if (items.length < 100) return out;
    }
  };
  return {
    call,
    get: (path) => call('GET', path),
    must,
    list,
    rateLimit: () => rateLimitError,
    requestCounts: () => ({ total: counts.total, byMethod: { ...counts.byMethod } }),
    // The wake PR is kept locked, so that nobody outside can start the roles
    // (the repository is public), and it is never opened from here. The job's
    // own account cannot comment on a locked conversation; the owner's token
    // (WAKE_TOKEN) can.
    // With an events server (D-105) nothing is written to the wake PR: the
    // label is reported to the server instead.
    wake: (wakePr, line) => {
      if (rateLimitError) throw rateLimitError;
      const m = /^WAKE (role:[a-z]+) #(\d+)$/.exec(line);
      if (m?.[1] === 'role:docs') {
        return must('POST', '/actions/workflows/docs-agent.yml/dispatches', {
          ref: 'main', inputs: { number: m[2] },
        });
      }
      if (!events) return must('POST', `/issues/${wakePr}/comments`, { body: line }, wakeToken || token);
      if (!m) throw new Error(`not a wake line: ${line}`);
      return notifyEvents({ events, role: m[1], number: Number(m[2]), fetchImpl }).catch((error) => {
        throw Object.assign(new Error(safeDetail(error.message, secrets)), { status: error.status });
      });
    },
  };
}

const labelPath = (n, name) => `/issues/${n}/labels/${encodeURIComponent(name)}`;
const waitingLabels = ['waiting', 'deferred', 'needs-triage'];

/**
 * Changes management labels only; classification stays on the Issue or PR.
 * Clear waiting states before adding a role: a label change can start Claude
 * roles that already hold the item. A concurrently removed label is fine.
 */
async function setRole(gh, number, labels, role) {
  for (const l of labels.filter((x) => x.startsWith('role:') || x === 'backlog' || waitingLabels.includes(x))) {
    if (l === role) continue;
    const r = await gh.call('DELETE', labelPath(number, l));
    if (!r.ok && r.status !== 404) throw new Error(`DELETE label ${l} on #${number} -> ${r.status}`);
  }
  if (role && !labels.includes(role)) await gh.must('POST', `/issues/${number}/labels`, { labels: [role] });
}

const fullSha = (sha) => typeof sha === 'string' && /^[0-9a-f]{40}$/.test(sha);
const sameRevision = (a, b) => a.head?.sha === b.head?.sha && a.base?.sha === b.base?.sha
  && a.head?.ref === b.head?.ref && a.base?.ref === b.base?.ref;
const exec = promisify(execFile);

export async function deleteHeadWithLease(remote, branch, sha, cwd) {
  if (typeof branch !== 'string' || !branch || branch === 'main' || !fullSha(sha)) {
    throw new Error('Invalid work branch or expected SHA');
  }
  const ref = `refs/heads/${branch}`;
  const env = { ...process.env, GIT_TERMINAL_PROMPT: '0' };
  delete env.GITHUB_TOKEN;
  delete env.WAKE_TOKEN;
  const options = { cwd, timeout: 20_000, env };
  await exec('git', ['check-ref-format', ref], options);
  // The explicit lease follows the request all the way to the ref update.
  // A REST reference DELETE would also delete a different tip moved in here.
  await exec('git', [
    'push', '--porcelain', '--no-follow-tags', '--recurse-submodules=no',
    `--force-with-lease=${ref}:${sha}`, '--', remote, `:${ref}`,
  ], options);
}

async function cleanupMergedHead({ gh, repo, owner, main, wakePr, candidate, deleteBranch, log }) {
  const { number, branch, sha, mergeSha } = candidate;
  const kept = (reason) => log(`#${number}: kept head branch (${reason})`);
  if (number === wakePr || !branch || branch === main || branch === 'main'
      || !fullSha(sha) || !fullSha(mergeSha)) return kept('not a work branch or merge SHA unknown');

  const path = `/branches/${encodeURIComponent(branch)}`;
  try {
    const pr = await gh.get(`/pulls/${number}`);
    if (!pr.ok || pr.data?.merged !== true || pr.data.merge_commit_sha !== mergeSha
        || pr.data.base?.ref !== main || pr.data.base.repo?.full_name !== repo
        || pr.data.head?.repo?.full_name !== repo || pr.data.head.ref !== branch
        || pr.data.head.sha !== sha) return kept('merge into the main branch is not confirmed');

    const wake = await gh.get(`/pulls/${wakePr}`);
    if (!wake.ok || typeof wake.data?.head?.ref !== 'string' || !wake.data.head.ref) {
      return kept('wake branch is unknown');
    }
    if (wake.data.head.ref === branch) return kept('wake branch');

    const tip = await gh.get(path);
    if (tip.status === 404) return log(`#${number}: head branch already absent`);
    if (!tip.ok || tip.data?.name !== branch || tip.data.protected !== false || tip.data.protection?.enabled) {
      return kept('protected branch or protection is unknown');
    }
    if (tip.data.commit?.sha !== sha) return kept('head SHA changed or unknown');

    // Filter on the server to read the smallest, freshest possible snapshots.
    // Include drafts and any other open PR, even those this sweep never merges.
    const refs = await Promise.all([
      new URLSearchParams({ state: 'open', head: `${owner}:${branch}`, per_page: '1' }),
      new URLSearchParams({ state: 'open', base: branch, per_page: '1' }),
    ].map((query) => gh.get(`/pulls?${query}`)));
    if (refs.some((r) => !r.ok || !Array.isArray(r.data))) return kept('open PR references are unknown');
    if (refs.some((r) => r.data.length > 0)) return kept('referenced by an open PR');

    // Git leases the ref SHA. GitHub provides no joint transaction with the PR
    // reads, so perform the single-ref push immediately after those checks.
    try {
      await deleteBranch(branch, sha);
    } catch {
      const after = await gh.get(path);
      if (after.status === 404) return log(`#${number}: head branch already absent`);
      // Git subprocess output can contain credentials or untrusted remote text.
      return kept('conditional Git deletion failed or could not be confirmed');
    }
    log(`#${number}: deleted merged head branch`);
  } catch {
    kept('branch verification failed');
  }
}

export async function run({
  gh,
  repo,
  wakePr,
  ciWorkflow = 'ci.yml',
  buildWorkflow = 'build.yml',
  deleteBranch,
  log = console.log,
  sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
  wakeReceipts = new Set(),
}) {
  if (!Number.isInteger(wakePr) || wakePr <= 0) throw new Error('wakePr (the number of the wake PR) is required');
  const owner = repo.split('/')[0];

  const paused = await gh.get('/contents/docs/project/PAUSED');
  if (paused.ok) return log('PAUSED: skip');
  if (paused.status !== 404) throw new Error(`cannot read PAUSED state (${paused.status})`);

  const main = (await gh.must('GET', '')).default_branch;

  // The PM has no event trigger (one run a day), so no wake comment for role:pm.
  // A wake that cannot be posted (the wake PR is locked and there is no
  // WAKE_TOKEN, or the API failed) does not stop the sweep. The hand-off it
  // belongs to is left unfinished, so the next sweep takes it up again, and
  // the run ends as failed after telling the owner and the PM (see the end).
  const blocked = [];
  const wake = async (role, n, identity) => {
    if (role === 'role:pm') return true;
    const receipt = JSON.stringify([role, n, identity]);
    // Only confirmed deliveries, within this invocation. Existing marker and
    // event checks still decide whether this exact request is eligible.
    if (wakeReceipts.has(receipt)) return true;
    // Refused once in this run: not tried again (a PR is looked at on every pass).
    if (blocked.some((w) => w.role === role && w.n === n)) return false;
    try {
      await gh.wake(wakePr, `WAKE ${role} #${n}`);
      wakeReceipts.add(receipt);
      return true;
    } catch (e) {
      blocked.push({ role, n, message: e.message });
      log(`#${n}: the wake for ${role} could not be posted: ${e.message.slice(0, 160)}`);
      return false;
    }
  };

  // Written by this hand-off (the job's token) or on the owner's account.
  const trusted = (user) => user?.login === owner || user?.login === BOT;
  const dropLabel = async (n, name) => {
    const r = await gh.call('DELETE', labelPath(n, name));
    if (!r.ok && r.status !== 404) throw new Error(`DELETE label ${name} on #${n} -> ${r.status}`);
  };
  /** The events that say this hand-off gave `role` to #n, at or after `since` (any time when `since` is unknown). */
  const givenByHandoff = (events, role, since) =>
    events.some(
      (e) =>
        e.event === 'labeled' && e.label?.name === role && e.actor?.login === BOT && !(Date.parse(e.created_at) < Date.parse(since)),
    );

  const mainHealth = await readMainHealth(gh, { main, ciWorkflow, buildWorkflow });
  const { openIncidents, protectedIssueNumbers, mergeBlocked } = await syncMainIncidents(gh, {
    health: mainHealth, repo, main, sign: SIGN, ciWorkflow, log,
    setRole: (number, labels, role) => setRole(gh, number, labels, role),
    wake: (role, n) => wake(role, n, JSON.stringify(['main', mainHealth.sha,
      mainHealth.failures.map((item) => [item.workflow, item.run.id, item.run.run_attempt ?? 1])])),
  });
  const mainRed = mainHealth.state === 'failure' || openIncidents.length > 0;
  let repairMerged = false;

  const listOpenPulls = async () =>
    (await gh.list('/pulls?state=open'))
      .filter((p) => !p.draft && !p.labels.some((l) => l.name === 'wake') && p.number !== wakePr)
      .sort((a, b) => a.number - b.number);
  const pathsOf = new Map();
  const done = new Set(); // merged in this run (also keeps a dry run from repeating itself)
  const doneHeads = new Map(); // head branch -> head SHA of the PRs merged in this run
  const mergedNow = []; // { number, body, merged_at } of the PRs merged in this run
  const cleanupCandidates = [];

  // A merge can unblock the PR stacked on it. Reevaluate that PR for
  // retargeting, but wait for checks on the new main SHA before another merge.
  for (let pass = 0, again = true; again && pass < 3; pass++) {
    again = false;
    const openPulls = (await listOpenPulls()).filter((p) => !done.has(p.number));

    // A PR whose base branch has been merged into main now targets main. Done
    // on every sweep, so it recovers when the run that merged the lower PR was
    // cut short. The base branch must still be exactly what was merged into
    // main; otherwise retargeting would carry unreviewed commits (a lower PR
    // merged elsewhere, or a branch name used again).
    for (const summary of openPulls.filter((x) => x.base.ref !== main)) {
      let p = await gh.must('GET', `/pulls/${summary.number}`);
      if (p.state !== 'open' || p.draft || p.base.ref === main) continue;
      const docsPr = isDocsAppPr(p, repo);
      let paths = [];
      if (docsPr) {
        const files = await gh.list(`/pulls/${p.number}/files`);
        const afterFiles = await gh.must('GET', `/pulls/${p.number}`);
        if (!completeFiles(files, p) || !sameRevision(p, afterFiles)
            || afterFiles.changed_files !== p.changed_files || !isDocsAppPr(afterFiles, repo)) continue;
        paths = touchedPaths(files);
        p = afterFiles;
      }
      if (!isTrustedPr(p, repo, paths)) continue;
      const mergedShas = new Set(
        (await gh.list(`/pulls?state=closed&head=${owner}:${encodeURIComponent(p.base.ref)}`))
          .filter((x) => x.merged_at && x.base.ref === main)
          .map((x) => x.head.sha),
      );
      if (doneHeads.has(p.base.ref)) mergedShas.add(doneHeads.get(p.base.ref));
      if (mergedShas.size === 0) continue;
      const tip = await gh.get(`/commits/${encodeURIComponent(p.base.ref)}`);
      if (!tip.ok || !mergedShas.has(tip.data.sha)) { log(`#${p.number}: base ${p.base.ref} is not what was merged: left as is`); continue; }
      const fresh = await gh.must('GET', `/pulls/${p.number}`);
      if (fresh.state !== 'open' || fresh.draft || !sameRevision(p, fresh)
          || !isTrustedPr(fresh, repo, paths) || isDocsAppPr(fresh, repo) !== docsPr
          || (docsPr && fresh.changed_files !== p.changed_files)) continue;
      await gh.must('PATCH', `/pulls/${p.number}`, { base: main });
      log(`#${p.number}: base ${p.base.ref} -> ${main}`);
    }

    for (const summary of openPulls) {
      const n = summary.number;
      if (!pathsOf.has(n)) pathsOf.set(n, touchedPaths(await gh.list(`/pulls/${n}/files`)));
      let paths = pathsOf.get(n);
      let pr = await gh.must('GET', `/pulls/${n}`);
      for (let i = 0; pr.mergeable === null && i < 3; i++) {
        await sleep(4000);
        pr = await gh.must('GET', `/pulls/${n}`);
      }
      const docsPr = isDocsAppPr(pr, repo);
      if (docsPr) {
        // Never reuse another head/base's path cache to authorize the App.
        // Bind every complete listing to the same immutable PR revision.
        const files = await gh.list(`/pulls/${n}/files`);
        const afterFiles = await gh.must('GET', `/pulls/${n}`);
        if (!completeFiles(files, pr) || !sameRevision(pr, afterFiles)
            || afterFiles.changed_files !== pr.changed_files || !isDocsAppPr(afterFiles, repo)) {
          log(`#${n}: documentation scope snapshot changed or incomplete: next run`); continue;
        }
        paths = touchedPaths(files);
        pr = afterFiles;
      }
      const sha = pr.head.sha;
      const labels = pr.labels.map((l) => l.name);
      const comments = await gh.list(`/issues/${n}/comments`);
      // Markers count only in comments of this hand-off (or the owner's account): the repository is public.
      const noted = (kind) => comments.some((c) => trusted(c.user) && (c.body ?? '').includes(marker(kind, sha)));

      const postCompletion = async (body) => {
        // A failed response does not tell us whether a POST was accepted.
        // Read back the exact trusted comment before repeating that write.
        for (let attempt = 0; ; attempt++) {
          try {
            await gh.must('POST', `/issues/${n}/comments`, { body });
            return;
          } catch (error) {
            const after = await gh.list(`/issues/${n}/comments`);
            if (after.some((c) => trusted(c.user) && c.body === body)) return;
            if (attempt >= API_DELAYS.length) throw error;
            await sleep(API_DELAYS[attempt]);
          }
        }
      };

      // Sends an approved PR back: the label, the wake, then the comment with
      // the marker. A sweep cut short before the marker is written does it
      // again, but gives the label only once (the role may have moved it on).
      const conflictNeedsAssignment = (role) => !labels.includes(role)
        && !labels.some((label) => label.startsWith('role:') && label !== 'role:review');
      const handBack = async (role, body, since = latestReview(comments, owner)?.created_at, rearm = false, identity = body) => {
        const given = givenByHandoff(await gh.list(`/issues/${n}/events`), role, since) && !rearm;
        if (!given) await setRole(gh, n, labels, role);
        if ((!given || labels.includes(role)) && !(await wake(role, n, identity))) return;
        // A successful wake must not be repeated merely because its completion
        // comment has a transient error. Retry that write, not the notification.
        await postCompletion(body);
      };

      // Public input never starts an autonomous review or a merge. Reading the
      // default branch's code does not make a same-repository stranger trusted.
      if (!isTrustedPr(pr, repo, paths)) { log(`#${n}: untrusted PR: left for the owner`); continue; }
      const trustedRevision = (fresh) => isTrustedPr(fresh, repo, paths)
        && isDocsAppPr(fresh, repo) === docsPr
        && (!docsPr || (sameRevision(pr, fresh) && fresh.changed_files === pr.changed_files));
      const role = originalRole(pr, comments, paths, owner);
      const repairRole = docsPr ? 'role:pm' : role;
      const review = latestReview(comments, owner);
      const approved = isApprovalOf(review, sha);
      const publication = docsPr && (await gh.list(`/issues/${n}/events`)).findLast((event) =>
        event.event === 'labeled' && event.label?.name === 'waiting' && isDocsAppUser(event.actor)
        && Number.isFinite(Date.parse(event.created_at))
        && (!review || Date.parse(event.created_at) > Date.parse(review.created_at)));
      const requestId = publication ? `${review?.id ?? review?.created_at ?? 'initial'}-docs-${publication.id ?? publication.created_at}`
        : review?.id ?? review?.created_at ?? 'initial';
      const epoch = String(requestId).replace(/[^a-zA-Z0-9:.-]/g, '_');
      const reviewMarker = (kind, assignment) => `<!-- handoff:${kind} ${sha} ${epoch}${assignment === undefined ? '' : ` ${assignment}`} -->`;
      const botNoted = (kind) => comments.some((c) => c.user?.login === BOT
        && (c.body ?? '').includes(reviewMarker(kind)));
      let progress = null;
      for (const c of comments.filter((item) => item.user?.login === BOT)) {
        const m = (c.body ?? '').match(/<!-- handoff:review-(pending|verified|ready|failed|returning|blocked|conflicting|conflict) (\S+) (\S+)(?: (\d+))? -->/);
        if (m?.[3] === epoch) progress = { kind: m[1], sha: m[2], at: c.created_at, assignment: m[4] };
      }
      // A reviewer request is explicit. Green WIP does not advance by itself,
      // and REQUEST_CHANGES cancels a request made before that review.
      const waitingForChecks = ['pending', 'verified', 'ready'].includes(progress?.kind)
        && !labels.some((label) => label.startsWith('role:') && label !== 'role:review');
      const publishedDocs = publication && labels.includes('waiting')
        && !labels.some((label) => label.startsWith('role:'));
      const requested = labels.includes('role:review') || waitingForChecks || publishedDocs;
      const reviewWasReady = botNoted('review-ready') || botNoted('review-verified');
      // Only an explicit interruption can wake the original author before a
      // successful review hand-off. A normal failed check stays with the run
      // that created or updated the PR, without a new label or event.
      const resume = comments.findLast((c) => c.user?.login === owner
        && (c.body ?? '').split(/\r?\n/, 1)[0] === `再開依頼: ${role} ${sha}`
        && fullSha(sha));
      const resumeMarker = resume && `<!-- handoff:author-resume ${sha} ${resume.id ?? resume.created_at} -->`;
      if (resume && !comments.some((c) => c.user?.login === BOT && (c.body ?? '').includes(resumeMarker))) {
        const fresh = await gh.must('GET', `/pulls/${n}`);
        if (fresh.state !== 'open' || fresh.draft || fresh.head.sha !== sha
            || !trustedRevision(fresh)
            || fresh.labels.map((label) => label.name).join('\n') !== labels.join('\n')) continue;
        await handBack(role, `作業回を中断した担当からの明示的な再開依頼を受け付けました。最新コミット \`${sha.slice(0, 7)}\` の残作業を確認してください。\n\n${SIGN}\n${resumeMarker}`, resume.created_at);
        continue;
      }
      const authorKeepsChecks = async (reasons) => {
        if (labels.includes('role:review')) await dropLabel(n, 'role:review');
        if (!botNoted('review-blocked')) await gh.must('POST', `/issues/${n}/comments`, {
          body: `最新のコミット \`${sha.slice(0, 7)}\` の必須検査が通っていません: ${reasons}。作成・修正した担当は同じ作業回で修正と再検査を行い、すべての検査が成功してからレビューを依頼してください。通常の検査失敗による担当ラベル・再開通知は発行しません。\n\n${SIGN}\n${reviewMarker('review-blocked')}`,
        });
        log(`#${n}: required check failure: active author keeps responsibility`);
      };
      // A transport retry belongs to the failed head and its current author
      // role. It is not permission to review a new commit or green WIP. Finish
      // the interrupted author notice independently of any later CI result.
      if (progress?.kind === 'returning' && progress.sha === sha
          && labels.includes(repairRole) && !labels.includes('role:review')) {
        const fresh = await gh.must('GET', `/pulls/${n}`);
        if (fresh.state !== 'open' || fresh.draft || fresh.head.sha !== sha
            || !trustedRevision(fresh)
            || fresh.labels.map((label) => label.name).join('\n') !== labels.join('\n')) continue;
        if (!docsPr && !approved && !reviewWasReady) {
          await authorKeepsChecks('previous check failure');
          continue;
        }
        await handBack(repairRole,
          `コミット \`${sha.slice(0, 7)}\` の必須検査が通っていませんでした。中断していた \`${repairRole}\` の担当への通知を再試行しました。検査結果を確認し、レビューを依頼してください。\n\n${SIGN}\n${reviewMarker('review-failed')}`,
          progress.at);
        continue;
      }
      // Conflicted heads may never produce a merge-ref CodeQL analysis. Return
      // the known conflict without waiting for evidence that cannot be made.
      const conflictInFlight = progress?.kind === 'conflicting' && progress.sha === sha;
      // Once assigned, finish the interrupted notification independently of
      // later mergeability/base changes. Never reassign here or wake a role
      // whose work has moved on; the original head/review epoch still binds it.
      if (conflictInFlight && labels.includes(repairRole)) {
        if (labels.some((label) => label.startsWith('role:') && label !== repairRole)) continue;
        const fresh = await gh.must('GET', `/pulls/${n}`);
        if (fresh.state !== 'open' || fresh.draft || fresh.head.sha !== sha
            || !trustedRevision(fresh)
            || fresh.labels.map((label) => label.name).join('\n') !== labels.join('\n')) continue;
        const conflictMarker = docsPr ? reviewMarker('review-conflict') : marker('conflict', sha);
        const body = `競合修正の担当への通知を再開しました。\`${repairRole}\` の担当は現在の PR の状態を確認してください。\n\n${SIGN}\n${conflictMarker}\n${reviewMarker('review-conflict', progress.assignment)}`;
        if (await wake(repairRole, n, reviewMarker('review-conflicting', progress.assignment))) await postCompletion(body);
        continue;
      }
      if ((requested || approved || conflictInFlight) && pr.base.ref === main && pr.mergeable === false) {
        const fresh = await gh.must('GET', `/pulls/${n}`);
        if (fresh.state !== 'open' || fresh.draft || fresh.head.sha !== sha || fresh.mergeable !== false
            || !trustedRevision(fresh)
            || fresh.labels.map((label) => label.name).join('\n') !== labels.join('\n')) continue;
        const conflictMarker = docsPr ? reviewMarker('review-conflict') : marker('conflict', sha);
        // A renewed review request (or an unassigned conflict) is not
        // discharged by an earlier author's label or completion marker.
        // Preserve an assignment the author has passed to another role.
        const rearm = conflictNeedsAssignment(repairRole);
        const conflictNoted = (docsPr ? botNoted('review-conflict') : noted('conflict')) && !rearm && !conflictInFlight;
        if (!conflictNoted) {
          // Persist the current assignment before moving its label. A failed
          // notification must remain eligible after the review label is gone.
          // Its serial also distinguishes a renewed request on the same SHA
          // from an old completion or a confirmed notification receipt.
          const assignment = conflictInFlight ? progress.assignment : comments.reduce((last, c) => {
            const m = c.user?.login === BOT && (c.body ?? '').match(/<!-- handoff:review-(?:conflicting|conflict) \S+ \S+ (\d+) -->/);
            return m && Number.isSafeInteger(Number(m[1])) ? Math.max(last, Number(m[1])) : last;
          }, 0) + 1;
          if (!conflictInFlight) await postCompletion(reviewMarker('review-conflicting', assignment));
          await handBack(repairRole,
            `${main} と競合していてマージできません。\`${repairRole}\` の担当は、${main} を取り込んでからレビューを依頼してください。\n\n${SIGN}\n${conflictMarker}\n${reviewMarker('review-conflict', assignment)}`,
            conflictInFlight ? progress.at : docsPr ? publication?.created_at ?? review?.created_at : review?.created_at,
            rearm, reviewMarker('review-conflicting', assignment));
        }
        continue;
      }
      let checks;
      if (requested || approved) {
        checks = await readPrChecks(gh, pr, { ciWorkflow, buildWorkflow, main });
        // Reread immediately before changing labels or reporting an event. The
        // final merge is independently guarded by its expected head SHA below.
        const fresh = await gh.must('GET', `/pulls/${n}`);
        if (fresh.state !== 'open' || fresh.draft || fresh.head.sha !== sha
            || fresh.base.sha !== pr.base.sha || fresh.merge_commit_sha !== pr.merge_commit_sha
            || fresh.mergeable !== pr.mergeable
            || !trustedRevision(fresh)
            || fresh.labels.map((label) => label.name).join('\n') !== labels.join('\n')) {
          log(`#${n}: PR changed while checking: next run`); continue;
        }
        if (!comments.some((c) => c.user?.login === BOT && /<!-- handoff:author-role /.test(c.body ?? ''))) {
          await gh.must('POST', `/issues/${n}/comments`, {
            body: `作業担当を記録しました: \`${role}\`。\n\n${SIGN}\n<!-- handoff:author-role ${role} -->`,
          });
        }
        if (checks.state === 'pending') {
          if (requested && !(progress?.kind === 'pending' && progress.sha === sha)) await gh.must('POST', `/issues/${n}/comments`, {
            body: `最新のコミット \`${sha.slice(0, 7)}\` の必須検査を確認しています。CI・Windows build・CodeQLの解析と結果がそろうまで、レビューへの通知を保留します。\n\n${SIGN}\n${reviewMarker('review-pending')}`,
          });
          if (labels.includes('role:review')) await dropLabel(n, 'role:review');
          // PRs already open when this workflow was introduced have no build
          // run. A manual, non-publishing build on their same-repo branch fills
          // that gap. A marker and the fresh run listing prevent repeat starts.
          if (checks.evidence.some((item) => item.name === 'Windows build' && item.run === undefined)
              && !botNoted('review-build-started')) {
            await gh.must('POST', `/actions/workflows/${buildWorkflow}/dispatches`, { ref: pr.head.ref });
            await gh.must('POST', `/issues/${n}/comments`, {
              body: `既存PRの最新コミットに対するWindows buildを開始しました。\n\n${SIGN}\n${reviewMarker('review-build-started')}`,
            });
          }
          log(`#${n}: ${sha}: required checks pending: ${JSON.stringify(checks.evidence)}`); continue;
        }
        if (checks.state === 'failure') {
          if (!docsPr && !approved && !reviewWasReady) {
            await authorKeepsChecks(checks.evidence.filter((item) => item.state === 'failure').map((item) => item.name).join(', '));
            continue;
          }
          if (progress?.kind === 'failed' && progress.sha === sha && !labels.includes('role:review')) {
            log(`#${n}: required check failure already reported`); continue;
          }
          const reasons = checks.evidence.filter((item) => item.state === 'failure').map((item) => item.name).join(', ');
          const action = docsPr
            ? 'ドキュメント担当は検査を待てないため、PMは残作業を確認して実装担当へ移管してください。'
            : checks.evidence.some((item) => item.reason === 'codeql-not-started')
              ? `CodeQLが実行されていません。\`${role}\` の担当はPRのbaseが\`${main}\`であることを確認し、\`${main}\`を取り込んでプッシュするか、PRを開き直してください。CodeQLの完了後にレビューを依頼してください。`
              : `\`${role}\` の担当は結果を確認して修正し、レビューを依頼してください。`;
          if (!(progress?.kind === 'returning' && progress.sha === sha)) await gh.must('POST', `/issues/${n}/comments`, {
            body: `必須検査の失敗を作業担当へ通知します。\n\n${SIGN}\n${reviewMarker('review-returning')}`,
          });
          // The durable failure marker is written only after notification, so a
          // failed transport is retried. The label itself remains idempotent.
          const returning = (await gh.list(`/issues/${n}/comments`)).findLast((c) => c.user?.login === BOT
            && (c.body ?? '').includes(reviewMarker('review-returning')));
          await handBack(repairRole,
            `最新のコミット \`${sha.slice(0, 7)}\` の必須検査が通っていません: ${reasons}。${action}\n\n${SIGN}\n${reviewMarker('review-failed')}`,
            returning?.created_at);
          log(`#${n}: required check failure -> ${repairRole}`); continue;
        }
        if (!approved && requested) {
          if (!(progress?.kind === 'ready' && progress.sha === sha)) {
            if (!botNoted('review-verified')) await gh.must('POST', `/issues/${n}/comments`, {
              body: `最新のコミット \`${sha.slice(0, 7)}\` の必須検査がすべて成功したことを確認しました。レビュー通知を進めます。\n\n${SIGN}\n${reviewMarker('review-verified')}`,
            });
            await setRole(gh, n, labels, 'role:review');
            if (!(await wake('role:review', n, reviewMarker('review-ready')))) continue;
            await postCompletion(`最新のコミット \`${sha.slice(0, 7)}\` のCI・Windows build・CodeQLが成功し、未解決のCodeQLアラートがないことを確認しました。レビュー担当へ渡しました。\n\n${SIGN}\n${reviewMarker('review-ready')}`);
          }
          continue;
        }
      }
      if (!approved) { log(`#${n}: no approval of ${sha.slice(0, 7)}`); continue; }
      if (isHeld(pr, comments, { owner })) { log(`#${n}: held by マージの条件`); continue; }
      if (pr.base.ref !== main) { log(`#${n}: base is ${pr.base.ref} (stacked): wait`); continue; }
      if (pr.mergeable === null) { log(`#${n}: mergeability unknown: next run`); continue; }
      if (pr.mergeable === false) {
        const rearm = conflictNeedsAssignment(role);
        if (noted('conflict') && !rearm) continue;
        await handBack(
          role,
          `承認済みですが、${main} と競合していてマージできません。\`${role}\` の担当は、${main} を取り込んでください（そのあと、もう一度レビューが要ります）。\n\n${SIGN}\n${marker('conflict', sha)}`,
          review?.created_at, rearm,
        );
        log(`#${n}: conflict -> ${role}`);
        continue;
      }

      // Keep ordinary merges stopped while main is red or its status is
      // unknown. One explicitly identified repair can pass all the same PR
      // gates; its subsequent main checks, not PR closure, close the incident.
      const repair = mainRed && !repairMerged && isMainRepair(pr, openIncidents,
        { main, repo, closingIssues, closingIssuesIncludingCode });
      if ((mergeBlocked && !repair) || mergedNow.length > 0) {
        log(`#${n}: main checks are not green on the current tip: wait`); continue;
      }
      const matchesCheckedTip = async () => {
        const tip = await gh.get(`/commits/${encodeURIComponent(main)}`).catch(() => null);
        return Boolean(mainHealth.sha && tip?.ok && tip.data?.sha === mainHealth.sha);
      };
      if (!await matchesCheckedTip()) {
        log(`#${n}: main changed or could not be confirmed: next run`); continue;
      }
      const method = mergeMethod(paths);
      // The sha guard makes the merge fail if the head moved after the checks above.
      const tryMerge = () => gh.must('PUT', `/pulls/${n}/merge`, { merge_method: method, sha }).catch((e) => e);
      let result = await tryMerge();
      // A lost merge response may mean that the merge already happened. A
      // fresh sweep reconciles the PR and main state before any new mutation.
      if (result?.retryable) throw result;
      // "Base branch was modified" right after another merge, or a head that just
      // moved, is not a reason to wait for the PM: try once more, then leave the
      // PR for the next sweep.
      const transient = (r) => r instanceof Error && /was modified/i.test(r.message);
      if (transient(result)) {
        await sleep(5000);
        if (!await matchesCheckedTip()) {
          log(`#${n}: main changed or could not be confirmed: next run`); continue;
        }
        result = await tryMerge();
        if (result?.retryable) throw result;
      }
      if (transient(result)) { log(`#${n}: ${result.message.slice(0, 120)}: next run`); continue; }
      if (result instanceof Error) {
        // Tried again on every sweep (the reason may be gone); reported once.
        if (noted('merge-failed')) { log(`#${n}: merge failed again for ${sha.slice(0, 7)} (already reported)`); continue; }
        await handBack(
          'role:pm',
          `承認済みで CI も通りましたが、仕組みからはマージできませんでした（理由は下のとおり。ワークフローのファイルを変える PR は、仕組みの権限ではマージできません）。PM がマージしてください。\n\n\`${result.message.slice(0, 300)}\`\n\n${SIGN}\n${marker('merge-failed', sha)}`,
        );
        log(`#${n}: merge failed -> role:pm`);
        continue;
      }
      mergedNow.push({ number: n, body: pr.body, merged_at: new Date().toISOString() });
      if (result?.merged === true) {
        cleanupCandidates.push({ number: n, branch: pr.head.ref, sha, mergeSha: result.sha });
      }
      done.add(n);
      doneHeads.set(pr.head.ref, sha);
      again = !mainRed;
      if (repair) repairMerged = true;
      await setRole(gh, n, labels, null);
      await gh.must('POST', `/issues/${n}/comments`, {
        body: `マージしました（${method}。最新のコミット \`${sha.slice(0, 7)}\` へのレビューの APPROVE と、CI の成功を確かめました）。\n\n${SIGN}`,
      });
      log(`#${n}: merged (${method})`);
    }
  }

  // A merge made with this job's token does not start CI on main by itself.
  // Also recover a current tip that has no CI run, including a repaired main.
  if (mergedNow.length > 0 || mainRed || mainHealth.needsCiRun) {
    const tip = (await gh.must('GET', `/commits/${main}`)).sha;
    const tipRuns = await gh.must('GET', `/actions/workflows/${ciWorkflow}/runs?head_sha=${tip}&branch=${main}&per_page=1`);
    if (tipRuns.workflow_runs.length === 0) {
      await gh.must('POST', `/actions/workflows/${ciWorkflow}/dispatches`, { ref: main });
      log(`CI started on ${main} (${tip.slice(0, 7)})`);
    }
  }

  // Dispatch the development package after a bot merge. If another sweep
  // sees missing build evidence, recheck for the tip's run before dispatching.
  if (buildWorkflow && (mergedNow.length > 0 || mainHealth.needsBuildRun)) {
    try {
      const path = `/actions/workflows/${encodeURIComponent(buildWorkflow)}`;
      const existing = mergedNow.length > 0 ? [] : await gh.list(
        `${path}/runs?branch=${encodeURIComponent(main)}&head_sha=${mainHealth.sha}`);
      if (!mainCheckState(existing, main, mainHealth.sha).run) {
        const r = await gh.call('POST', `${path}/dispatches`, { ref: main });
        log(r.ok ? `build started on ${main}` : `build not started on ${main} (${r.status})`);
      }
    } catch (error) {
      // Missing build evidence blocks merges, but other handoffs can continue.
      log(`build not started on ${main} (${error?.message ?? error})`);
    }
  }

  // Close the Issues that merged PRs complete ("Closes #N" in the PR body).
  // GitHub's own auto-close is not relied on, and a backlog condition
  // "#N が閉じている" waits for it. Recently merged PRs are looked at again on
  // every sweep, so a run cut short after a merge, or a merge made by the PM,
  // is made good. An Issue that someone opened again after the merge is left open.
  const since = Date.now() - CLOSE_LOOKBACK_DAYS * 24 * 60 * 60 * 1000;
  const recentlyMerged = (
    await gh.must('GET', `/pulls?state=closed&base=${main}&sort=updated&direction=desc&per_page=50`)
  ).filter((p) => p.merged_at && Date.parse(p.merged_at) >= since && p.number !== wakePr);
  const completed = new Map(mergedNow.map((p) => [p.number, p]));
  for (const p of recentlyMerged) if (!completed.has(p.number)) completed.set(p.number, p);
  for (const p of [...completed.values()].sort((a, b) => a.number - b.number)) {
    for (const n of closingIssues(p.body)) {
      if (protectedIssueNumbers.has(n)) continue;
      const r = await gh.get(`/issues/${n}`);
      if (!r.ok || r.data.pull_request || r.data.state !== 'open') continue;
      const reopened = (await gh.list(`/issues/${n}/events`)).some(
        (e) => e.event === 'reopened' && Date.parse(e.created_at) > Date.parse(p.merged_at),
      );
      if (reopened) { log(`#${n}: opened again after #${p.number} was merged: left open`); continue; }
      await setRole(gh, n, r.data.labels.map((l) => l.name), null);
      await gh.must('PATCH', `/issues/${n}`, { state: 'closed', state_reason: 'completed' });
      await gh.must('POST', `/issues/${n}/comments`, {
        body: `PR #${p.number} がマージされたので、閉じました（PR の説明の \`Closes #${n}\`）。\n\n${SIGN}`,
      });
      log(`#${n}: closed (completed by #${p.number})`);
    }
  }

  // Release backlog Issues whose start conditions are met (oldest first).
  let openImplPrs = 0;
  for (const p of (await listOpenPulls()).filter((x) => !done.has(x.number))) {
    if (!pathsOf.has(p.number)) pathsOf.set(p.number, touchedPaths(await gh.list(`/pulls/${p.number}/files`)));
    const paths = pathsOf.get(p.number);
    // The backlog cap counts the actual author role too: infrastructure work
    // written by the implementer must not disappear into the PM path fallback.
    const role = p.user?.login === owner
      ? originalRole(p, await gh.list(`/issues/${p.number}/comments`), paths, owner) : authorRole(paths);
    if (role === 'role:impl') openImplPrs++;
  }
  const backlog = (await gh.list('/issues?state=open&labels=backlog')).filter((i) => !i.pull_request);
  const released = {};
  for (const issue of backlog.sort((a, b) => a.number - b.number)) {
    const n = issue.number;
    // Only Issues written on the owner's account are released (this repository is public).
    if (issue.user?.login !== owner) { log(`#${n}: backlog Issue by ${issue.user?.login}: left for the PM`); continue; }
    const spec = parseBacklog(issue.body);
    if (!spec) { log(`#${n}: backlog header is not machine-checkable: left for the PM`); continue; }
    const labels = issue.labels.map((l) => l.name);
    const finish = async (how) => {
      await dropLabel(n, 'backlog');
      await gh.must('POST', `/issues/${n}/comments`, {
        body: `着手の条件がそろったので、\`${spec.role}\` の担当に渡しました。\n\n${SIGN}`,
      });
      log(`#${n}: released -> ${spec.role}${how}`);
    };
    // An earlier sweep already gave the role its label (since the Issue last
    // went to the backlog: by the order of the events, as two of them can
    // carry the same second) and was cut short. Only what is left is done: the
    // label is not given again, because a role that starts on its label may
    // have opened a PR and taken the label off by now. The wake is sent again
    // only while the role still holds the Issue.
    const events = await gh.list(`/issues/${n}/events`);
    const queued = events.findLastIndex((e) => e.event === 'labeled' && e.label?.name === 'backlog');
    const backlogRequest = JSON.stringify(['backlog', events[queued]?.id ?? events[queued]?.created_at ?? 'initial']);
    if (givenByHandoff(events.slice(queued + 1), spec.role)) {
      if (labels.includes(spec.role) && !(await wake(spec.role, n, backlogRequest))) continue;
      await finish(' (taken up again)');
      continue;
    }
    if ((released[spec.role] ?? 0) >= MAX_RELEASES_PER_ROLE) continue;
    if (spec.role === 'role:impl' && openImplPrs >= MAX_OPEN_IMPL_PRS) { log(`#${n}: ${openImplPrs} implementation PRs open: wait`); continue; }
    let ready = true;
    for (const c of spec.conditions) {
      if (c.kind === 'merged') {
        const r = await gh.get(`/pulls/${c.number}`);
        ready = (r.ok && r.data.merged === true) || done.has(c.number);
      } else {
        // Closed as done: not "not planned" or "duplicate", and a PR must have been merged.
        const r = await gh.get(`/issues/${c.number}`);
        ready =
          r.ok &&
          r.data.state === 'closed' &&
          !['not_planned', 'duplicate'].includes(r.data.state_reason) &&
          (!r.data.pull_request || Boolean(r.data.pull_request.merged_at));
      }
      if (!ready) break;
    }
    if (!ready) continue;
    // Clear stale management labels before giving the role, then wake it.
    // `backlog` comes off last:
    // until then the Issue is still found here, so a wake that failed is sent
    // again (see above).
    for (const l of labels.filter((x) => (x.startsWith('role:') && x !== spec.role) || waitingLabels.includes(x))) await dropLabel(n, l);
    if (!labels.includes(spec.role)) await gh.must('POST', `/issues/${n}/labels`, { labels: [spec.role] });
    released[spec.role] = (released[spec.role] ?? 0) + 1;
    if (!(await wake(spec.role, n, backlogRequest))) continue;
    await finish('');
  }

  // A failed or interrupted cleanup leaves the branch alone on later sweeps.
  // In particular, the historical PRs used for Issue closing are never scanned
  // for deletion. Stacked PR retargeting and all hand-offs take priority.
  if (deleteBranch) {
    for (const candidate of cleanupCandidates) {
      await cleanupMergedHead({ gh, repo, owner, main, wakePr, candidate, deleteBranch, log });
    }
  }

  // Wakes that could not be posted: one open Issue tells the owner and the PM
  // what is waiting (new lines are added to it as comments, so the list they
  // work from stays complete), and the run fails so that it shows in the list
  // of runs. A locked wake PR needs the owner's token; anything else (an
  // error of the API) is tried again by the next sweep without any setting.
  if (blocked.length > 0) {
    const docsBlocked = blocked.some((w) => w.role === 'role:docs');
    const line = (w) => w.role === 'role:docs' ? `docs-agent.yml #${w.n}` : `WAKE ${w.role} #${w.n}`;
    const byLock = blocked.filter((w) => /\b403\b.*locked/i.test(w.message));
    const cause = docsBlocked
      ? `ドキュメント担当は Actions の \`docs-agent.yml\` で起動します。次の回に仕組みがやり直します。何回も続くときは、PM が Actions の記録を見てください。`
      : byLock.length > 0
        ? `起動用の PR は、外から担当を起こされないようにロックしてあります。仕組み（GitHub Actions）のアカウントは、ロックした会話に書けません。**オーナーのトークンを \`WAKE_TOKEN\` という名前で Actions の Secrets に入れると、ロックしたまま書けるようになります**（fine-grained のトークン。このレポジトリだけ、Issues と Pull requests の書き込みだけ。値は、Issue にもチャットにも書かないでください）。仕組みが PR のロックを外すことはありません。`
        : `ロックが理由ではありません（上のエラー）。一時的な失敗なら、次の回に仕組みがやり直します。設定を変える必要はありません。何回も続くときは、PM が Actions の記録を見てください。`;
    const list = (ws) => ws.map((w) => `- \`${line(w)}\``).join('\n');
    const open = (await gh.list('/issues?state=open&labels=needs-human')).find(
      (i) => trusted(i.user) && (i.body ?? '').includes('<!-- handoff:wake-blocked '),
    );
    if (!open) {
      const introduction = docsBlocked
        ? '受け渡しの仕組みが担当を起動できませんでした。'
        : `受け渡しの仕組みが、起動用の PR（#${wakePr}）に合図を書けませんでした。`;
      const followup = docsBlocked
        ? 'ラベルの付け替えは済んでいます。起動できるようになった次の回に、仕組みが続きを行います。起動できない対象が増えたときは、この Issue のコメントに足します。起動できるようになったら、PM がこの Issue を閉じます。'
        : 'ラベルの付け替えは済んでいます。合図が書けるようになった次の回に、仕組みが続きを行います。それまでは、PM か担当が、起動用の PR に上の行を書いてください。合図が増えたときは、この Issue のコメントに足します。合図が書けるようになったら、PM がこの Issue を閉じます。';
      const heading = docsBlocked ? '起動できなかった対象' : '書けなかった合図';
      await gh.must('POST', '/issues', {
        title: docsBlocked ? '受け渡しの仕組みが担当を起動できません' : '受け渡しの仕組みが、起動の合図を書けません',
        labels: ['maintenance', 'automation', 'needs-human'],
        body: `返事の行き先: role:pm\n\n${introduction}\n\n\`${blocked[0].message.slice(0, 300)}\`\n\n${cause}\n\n${heading}:\n\n${list(blocked)}\n\n${followup}\n\n${SIGN}\n${marker('wake-blocked', wakePr)}`,
      });
    } else {
      const known = [open.body ?? '', ...(await gh.list(`/issues/${open.number}/comments`)).filter((c) => trusted(c.user)).map((c) => c.body ?? '')].join('\n');
      const fresh = blocked.filter((w) => !known.includes(`\`${line(w)}\``));
      if (fresh.length > 0) {
        await gh.must('POST', `/issues/${open.number}/comments`, {
          body: `${docsBlocked ? '起動できなかった対象' : '書けなかった合図'}が増えました:\n\n${list(fresh)}\n\n\`${fresh[0].message.slice(0, 300)}\`\n\n${cause}\n\n${SIGN}`,
        });
      }
    }
    throw new Error(`${blocked.length} wake comment(s) could not be posted: ${blocked[0].message.slice(0, 200)}`);
  }
}

/** Re-read the full repository after a failed sweep, without waiting for an event. */
export async function runWithRetries(options) {
  const { sleep = pause, log = console.log, beforeSweep = async () => true } = options;
  const wakeReceipts = new Set();
  const deferred = (error) => {
    log(`Handoff sweep deferred: GitHub API ${error.kind} rate limit (HTTP ${error.status}); next sweep will reconcile`);
    return { status: 'deferred', reason: 'rate-limit', kind: error.kind,
      resetAt: error.resetAt, retryAfter: error.retryAfter };
  };
  try {
    for (let attempt = 0; ; attempt++) {
      try {
        const sourceReady = await beforeSweep();
        if (options.gh.rateLimit?.()) return deferred(options.gh.rateLimit());
        // The source is only a wake-up hint. A stale source can be the sole
        // remaining pending run, so still reconcile all authoritative gates.
        if (sourceReady === false) log('Main-check hint ignored; reconcile the current repository state');
        const result = await run({ ...options, sleep, log, wakeReceipts });
        // Some optional evidence/cleanup readers deliberately catch errors.
        // The client latch prevents more requests and keeps those catches
        // from concealing rate exhaustion as a completed sweep.
        if (options.gh.rateLimit?.()) return deferred(options.gh.rateLimit());
        return result;
      } catch (error) {
        const limited = options.gh.rateLimit?.() ?? (error?.rateLimited ? error : null);
        if (limited) return deferred(limited);
        if (attempt === SWEEP_DELAYS.length) {
          log('Handoff sweep attempt 3/3 failed; no retries remain');
          throw error;
        }
        // API errors are diagnosed by the client. Never echo arbitrary errors
        // here (e.g. an exception from another transport containing credentials).
        log(`Handoff sweep attempt ${attempt + 1}/3 failed; retry after ${SWEEP_DELAYS[attempt]} ms`);
        await sleep(SWEEP_DELAYS[attempt]);
      }
    }
  } finally {
    if (options.gh.requestCounts) log(`Handoff API requests: ${JSON.stringify(options.gh.requestCounts())}`);
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const { GITHUB_TOKEN, REPO, WAKE_TOKEN, WAKE_PR, CI_WORKFLOW, BUILD_WORKFLOW } = process.env;
  const { EVENTS_URL, EVENTS_AUDIENCE, ACTIONS_ID_TOKEN_REQUEST_URL, ACTIONS_ID_TOKEN_REQUEST_TOKEN } = process.env;
  if (!GITHUB_TOKEN || !REPO) throw new Error('GITHUB_TOKEN and REPO are required');
  if (!/^[\w.-]+\/[\w.-]+$/.test(REPO)) throw new Error('REPO must name a GitHub repository');
  const dryRun = process.env.DRY_RUN === 'true';
  let events;
  if (EVENTS_URL) {
    if (!/^https:\/\//.test(EVENTS_URL)) throw new Error('EVENTS_URL must be an https URL');
    if (!dryRun && (!ACTIONS_ID_TOKEN_REQUEST_URL || !ACTIONS_ID_TOKEN_REQUEST_TOKEN)) {
      throw new Error('EVENTS_URL needs the job permission id-token: write');
    }
    events = {
      url: EVENTS_URL,
      audience: EVENTS_AUDIENCE || 'openut-handoff-events',
      idTokenUrl: ACTIONS_ID_TOKEN_REQUEST_URL,
      idTokenRequestToken: ACTIONS_ID_TOKEN_REQUEST_TOKEN,
    };
  }
  let gh = createClient({ repo: REPO, token: GITHUB_TOKEN, wakeToken: WAKE_TOKEN, events });
  if (dryRun) {
    // Read everything, change nothing: writes are only printed.
    const real = gh;
    gh = {
      ...real,
      must: async (method, path, body) => {
        if (method === 'GET') return real.must(method, path);
        console.log(`[dry-run] ${method} ${path} ${JSON.stringify(body ?? {}).slice(0, 120)}`);
        return { number: 0 };
      },
      call: async (method, path) => {
        if (method === 'GET') return real.call(method, path);
        console.log(`[dry-run] ${method} ${path}`);
        return { ok: true, status: 200, data: {} };
      },
      wake: async (wakePr, line) => console.log(`[dry-run] ${line}`),
    };
  }
  const beforeSweep = () => waitForMainCheck({
    gh,
    repo: REPO,
    runId: process.env.SOURCE_RUN_ID,
    runAttempt: process.env.SOURCE_RUN_ATTEMPT,
    sha: process.env.SOURCE_SHA,
  });
  await runWithRetries({
    gh,
    beforeSweep,
    repo: REPO,
    wakePr: Number(WAKE_PR),
    ciWorkflow: CI_WORKFLOW || 'ci.yml',
    buildWorkflow: BUILD_WORKFLOW ?? 'build.yml',
    // Checkout already authenticates git pushes with this job's GITHUB_TOKEN.
    deleteBranch: dryRun ? undefined : (branch, sha) => deleteHeadWithLease(`https://github.com/${REPO}.git`, branch, sha),
  });
}
