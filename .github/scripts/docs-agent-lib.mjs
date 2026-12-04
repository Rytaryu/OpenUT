// Shared primitives for the documentation agent. No GitHub writes or agent execution.
import { closingIssuesIncludingCode } from './handoff.mjs';

export const API_HOST = 'generativelanguage.googleapis.com';
export const API_ORIGIN = `https://${API_HOST}`;
export const API_REVISION = '2026-05-20';
export const REQUEST_TIMEOUT_MS = 30_000;
export const LIST_PAGE_SIZE = 1000;
export const MAX_LIST_PAGES = 100;
export const LATE = '全体の時間の上限を過ぎたので、取り出さなかった';
const MAX_DOWNLOAD_BYTES = 1 << 20;
const MAX_REDIRECTS = 3;
const HEX64 = /^[0-9a-f]{64}$/;
const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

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

export function secretSet({ key = '' } = {}) {
  const hexes = new Map();
  const others = new Map();
  const add = (value, kind) => {
    if (typeof value !== 'string' || value === '') return;
    const lower = value.toLowerCase();
    const into = HEX64.test(lower) ? hexes : others;
    if (!into.has(lower)) into.set(lower, kind);
  };
  add(key, 'API キー');
  const hexIn = (run) => {
    for (let i = 0; i + 64 <= run.length; i += 1) {
      const kind = hexes.get(run.slice(i, i + 64));
      if (kind !== undefined) return kind;
    }
    return null;
  };
  return {
    add,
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
    let received = false;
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
        received = true;
        rate = rateHeaders(res.headers);
        const location = res.headers.get('location');
        if (res.status < 300 || res.status >= 400 || !location || hop >= MAX_REDIRECTS || method !== 'GET') break;
        target = new URL(location, target);
      }
      if (raw && res.ok) {
        const bytes = Buffer.from(await res.arrayBuffer());
        if (bytes.length > MAX_DOWNLOAD_BYTES) return { ok: false, http: res.status, error: `大きすぎる（${bytes.length} バイト）`, rate, tooLarge: true };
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
      // Only a failure before connecting proves that retrying a POST is safe.
      const code = error?.cause?.code ?? error?.code;
      const retryable = !received && !['AbortError', 'TimeoutError'].includes(error?.name)
        && ['ECONNREFUSED', 'ENOTFOUND', 'EAI_AGAIN', 'ENETUNREACH', 'EHOSTUNREACH', 'UND_ERR_CONNECT_TIMEOUT'].includes(code);
      return { ok: false, http: 0, error: `通信できなかった: ${error?.message ?? ''}`, rate, retryable };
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
    if (!page || typeof page !== 'object' || Array.isArray(page) || (page.files !== undefined && !Array.isArray(page.files))) {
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

// The production allowlist is narrower than the historical probe's allowlist.
export function isInScope(path) {
  return typeof path === 'string' && (path === 'README.md'
    || /^docs\/guide\/(?:[A-Za-z0-9][A-Za-z0-9_.-]*\/)*[A-Za-z0-9][A-Za-z0-9_.-]*\.md$/.test(path));
}

const SECRET_SHAPES = [
  /AIza[0-9A-Za-z_-]{35}/g,
  /gh[opsur]_[0-9A-Za-z]{36,}/g,
  /github_pat_[0-9A-Za-z_]{50,}/g,
  /-----BEGIN [A-Z ]*PRIVATE KEY-----/g,
];

/** Only a boolean leaves the check; neither the location nor the secret shape is reported. */
export function hasSecrets(text, { key = '' } = {}) {
  const value = Buffer.isBuffer(text) ? text.toString('utf8') : String(text ?? '');
  return secretSet({ key }).kinds(value).length > 0
    || SECRET_SHAPES.some((pattern) => new RegExp(pattern.source, pattern.flags).test(value));
}

/** Safe for errors and job summaries, including before the agent is called. */
export function redactSecrets(text, { key = '' } = {}) {
  let value = secretSet({ key }).redact(String(text ?? ''));
  for (const pattern of SECRET_SHAPES) value = value.replace(new RegExp(pattern.source, pattern.flags), '***');
  return value;
}

export const OWNER = 'Rytaryu';
export const DOCS_BOT = 'openut-docs[bot]';
export const OUTCOMES = [
  'pr', 'revised', 'answered', 'cancelled', 'failed', 'incomplete', 'timeout',
  'other_status', 'api_error', 'rate_limited', 'listing_incomplete', 'invalid_output',
  'job_failed', 'publish_error', 'lost', 'no_change', 'input_too_large', 'secret', 'partial',
];

export function marker(kind, fields = {}) {
  if (kind === 'handback') return '<!-- docs-agent:handback -->';
  if (kind === 'start' && /^\d+$/.test(String(fields.run))
    && Number.isInteger(fields.attempt) && fields.attempt >= 1 && fields.attempt <= 3) {
    return `<!-- docs-agent:start run=${fields.run} attempt=${fields.attempt} -->`;
  }
  if (kind === 'result' && /^\d+$/.test(String(fields.run)) && OUTCOMES.includes(fields.outcome)) {
    return `<!-- docs-agent:result run=${fields.run} outcome=${fields.outcome} -->`;
  }
  if (kind === 'deferred' && typeof fields.until === 'string'
    && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{3})?Z$/.test(fields.until)
    && Number.isFinite(Date.parse(fields.until))) {
    return `<!-- docs-agent:deferred until=${fields.until} -->`;
  }
  throw new Error('ドキュメント担当の印が不正です。');
}

/** Only comments written by the documentation app can supply protocol markers. */
export function parseMarkers(comment) {
  if (comment?.user?.login !== DOCS_BOT || typeof comment.body !== 'string') return [];
  const found = [];
  for (const match of comment.body.matchAll(/<!-- docs-agent:([^\r\n]*?) -->/g)) {
    const text = match[1];
    let entry;
    let parsed;
    if (text === 'handback') entry = { kind: 'handback' };
    else if ((parsed = /^start run=(\d+) attempt=([1-3])$/.exec(text))) {
      entry = { kind: 'start', run: parsed[1], attempt: Number(parsed[2]) };
    } else if ((parsed = /^result run=(\d+) outcome=([a-z_]+)$/.exec(text)) && OUTCOMES.includes(parsed[2])) {
      entry = { kind: 'result', run: parsed[1], outcome: parsed[2] };
    } else if ((parsed = /^deferred until=(\S+)$/.exec(text))) {
      try {
        marker('deferred', { until: parsed[1] });
        entry = { kind: 'deferred', until: parsed[1] };
      } catch {
        // Malformed protocol text never changes the gate's state.
      }
    }
    if (entry) found.push(entry);
  }
  return found;
}

const CONTROL_LINE = /^[\s>]*(?:REVIEW:|マージの条件|NEXT:|着手:|着手の条件|担当:|返事の行き先|WAKE )/;
const CLOSING = /(?<![\w-])(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)(?=[\s:：*_`]*(?:#\d+\b|[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+#\d+\b|https?:\/\/[A-Za-z0-9.-]+\/[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+\/(?:issues|pull)\/\d+\b))/gi;

/** Neutralize agent text before it is placed in app-authored comments or PR prose. */
export function sanitize(text, { kind = 'comment' } = {}) {
  if (!['comment', 'pr'].includes(kind)) throw new Error('文の種類が不正です。');
  let value = String(text ?? '').replace(CLOSING, 'Refs').replaceAll('<!--', '&lt;!--').replace(/@(?=[A-Za-z0-9])/g, '＠');
  const fenceControl = (line) => {
    // Handoff removes CR before reading controls; fences must survive that too.
    const normalized = line.replaceAll('\r', '');
    if (!CONTROL_LINE.test(normalized)) return line;
    const runs = [...normalized.matchAll(/`+/g)].map((match) => match[0].length);
    const fence = '`'.repeat(Math.max(1, ...runs.map((length) => length + 1)));
    return `${fence} ${line} ${fence}`;
  };
  // Preserve separators, checking both the downstream view and lone-CR fragments.
  value = value.split(/(\r\n|[\n\u2028\u2029])/).map((line) => {
    const fenced = fenceControl(line);
    return fenced === line ? line.split(/(\r)/).map(fenceControl).join('') : fenced;
  }).join('');
  const max = kind === 'pr' ? 60_000 : 30_000;
  const notice = '\n（長いため、ここで省略しました。）';
  return value.length <= max ? value : value.slice(0, max - notice.length) + notice;
}

/** Call on the final assembled PR body, after the one trusted Closes line is added. */
export function assertClosingIssue(body, number) {
  const closed = closingIssuesIncludingCode(body);
  if (!Number.isSafeInteger(number) || number < 1 || closed.length !== 1 || closed[0] !== number) {
    throw new Error('invalid_output: PR の完了対象が依頼と一致しません。');
  }
  return body;
}
