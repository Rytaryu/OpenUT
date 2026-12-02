// OpenUT hand-off events: a small MCP server that tells ChatGPT when a role
// label (role:impl, role:review, ...) is put on an Issue or PR of the
// repository. GitHub Actions reports the label with its OIDC token; ChatGPT
// subscribes through MCP Events and receives a signed webhook.
//
// No secret is configured on this server. Senders are checked with GitHub's
// OIDC signing keys, and subscribers must answer a signed challenge. A new
// subscription is taken only while a writer of the repository has opened its
// role with a main-branch workflow started by hand (D-115).
//
// This module has no platform code: storage, fetch, the clock and the timer
// are passed in (src/worker.mjs supplies Cloudflare's, the tests supply fakes).

export const ROLES = ['impl', 'review', 'design', 'ux', 'docs', 'pm'];
export const EVENT_NAME = 'handoff.requested';

export const DEFAULT_CONFIG = {
  repo: 'Rytaryu/OpenUT',
  audience: 'openut-handoff-events',
  oidcIssuer: 'https://token.actions.githubusercontent.com',
  // Workflow files of the repository's main branch that may report labels.
  workflows: ['handoff.yml', 'handoff-events.yml', 'owner-reply.yml'],
  // The main-branch workflow that a writer of the repository starts by hand
  // (workflow_dispatch) to open a role to a new subscription (D-115).
  openWorkflow: 'handoff-events-open.yml',
  // How long a role stays open; its first new subscription closes it earlier.
  openMs: 15 * 60_000,
  // The roles that can be subscribed, and how many subscriptions each may
  // have: a new one replaces the oldest.
  subscriptionRoles: ['impl', 'review'],
  maxSubscriptionsPerRole: 1,
  // Host names (or ".suffix") that a callback URL may use.
  callbackHosts: ['.openai.com', '.chatgpt.com'],
  // A subscriber gets at most one event per cool-down.
  cooldownMs: 10 * 60_000,
  // After a failed delivery, the subscriber is tried again after retryMs,
  // doubled after each further failure, up to maxRetryMs.
  retryMs: 2 * 60_000,
  maxRetryMs: 30 * 60_000,
  // Deliveries of all roles together (ChatGPT starts at most 30 tasks an hour).
  maxDeliveriesPerHour: 20,
  // An event lists the newest reports only; count says how many it covers.
  maxItemsPerEvent: 50,
  // How long a send may hold its role (longer than 3 attempts take).
  sendLeaseMs: 2 * 60_000,
  defaultTtlMs: 7 * 24 * 3600_000,
  minTtlMs: 3600_000,
};

const enc = new TextEncoder();

function b64(bytes) {
  let s = '';
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s);
}

function unb64(text) {
  const s = atob(text.replace(/-/g, '+').replace(/_/g, '/'));
  const bytes = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) bytes[i] = s.charCodeAt(i);
  return bytes;
}

/** JSON with sorted keys, so equal arguments give equal text. */
export function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (value && typeof value === 'object') {
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value);
}

export function secretBytes(secret) {
  if (typeof secret !== 'string' || !secret.startsWith('whsec_')) return null;
  try {
    const bytes = unb64(secret.slice('whsec_'.length));
    return bytes.length >= 24 && bytes.length <= 64 ? bytes : null;
  } catch {
    return null;
  }
}

/** Standard Webhooks: v1,<base64 HMAC-SHA256 of "id.timestamp.body">. */
export async function sign(secret, id, timestamp, body) {
  const raw = secretBytes(secret);
  if (!raw) throw new Error('invalid secret');
  const key = await crypto.subtle.importKey('raw', raw, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const mac = await crypto.subtle.sign('HMAC', key, enc.encode(`${id}.${timestamp}.${body}`));
  return `v1,${b64(new Uint8Array(mac))}`;
}

export async function subscriptionId(url, name, args) {
  const digest = await crypto.subtle.digest('SHA-256', enc.encode(`public\n${url}\n${name}\n${canonicalJson(args)}`));
  return b64(new Uint8Array(digest)).replace(/[+/=]/g, '').slice(0, 32);
}

function randomId(prefix) {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return prefix + Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

function timingSafeEqual(a, b) {
  const x = enc.encode(a);
  const y = enc.encode(b);
  let diff = x.length ^ y.length;
  for (let i = 0; i < Math.max(x.length, y.length); i++) diff |= (x[i] ?? 0) ^ (y[i] ?? 0);
  return diff === 0;
}

function callbackAllowed(raw, hosts) {
  let url;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (url.protocol !== 'https:' || url.username || url.password) return false;
  const host = url.hostname.toLowerCase();
  return hosts.some((h) => (h.startsWith('.') ? host.endsWith(h) : host === h));
}

class RpcError extends Error {
  constructor(code, message, data, http = 200) {
    super(message);
    this.code = code;
    this.data = data;
    this.http = http;
  }
}

// MCP revisions this server speaks. 2026-07-28 ("modern") has no handshake:
// every request carries its version, and server/discover describes the server.
// The earlier ones ("legacy") start with initialize.
const MODERN = '2026-07-28';
const LEGACY = ['2025-03-26', '2025-06-18', '2025-11-25'];
const SUPPORTED = [MODERN, ...LEGACY.toReversed()];
const META_VERSION = 'io.modelcontextprotocol/protocolVersion';
const META_CLIENT = 'io.modelcontextprotocol/clientInfo';
const META_SERVER = 'io.modelcontextprotocol/serverInfo';
const CACHE = { ttlMs: 3600_000, cacheScope: 'public' };

/**
 * @param {object} deps
 * @param {{get(key: string): Promise<any>, put(key: string, value: any): Promise<void>,
 *   delete(key: string): Promise<any>, list(options: {prefix: string}): Promise<Map<string, any>>}} deps.store
 * @param {typeof fetch} deps.fetch
 * @param {() => number} deps.now
 * @param {(timeMs: number) => Promise<void>} [deps.schedule] asks for flushAll() at that time
 * @param {(ms: number) => Promise<void>} [deps.sleep]
 * @param {typeof DEFAULT_CONFIG} [deps.config]
 */
export function createApp(deps) {
  const { store } = deps;
  const config = deps.config ?? DEFAULT_CONFIG;
  const sleep = deps.sleep ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
  let jwks = null;

  // ---- GitHub OIDC ---------------------------------------------------------

  async function signingKey(kid) {
    if (!jwks || deps.now() - jwks.at > 3600_000 || !jwks.keys.some((k) => k.kid === kid)) {
      const res = await deps.fetch(`${config.oidcIssuer}/.well-known/jwks`);
      if (!res.ok) return null;
      jwks = { at: deps.now(), keys: (await res.json()).keys ?? [] };
    }
    const jwk = jwks.keys.find((k) => k.kid === kid && k.kty === 'RSA');
    if (!jwk) return null;
    return crypto.subtle.importKey(
      'jwk',
      { kty: 'RSA', n: jwk.n, e: jwk.e, alg: 'RS256', ext: true },
      { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' },
      false,
      ['verify'],
    );
  }

  /** The claims of a token that GitHub issued to one of the given main-branch workflows of the repository, or null. */
  async function verifyActionsToken(token, workflows) {
    const parts = token.split('.');
    if (parts.length !== 3) return null;
    let header;
    let claims;
    let signature;
    try {
      header = JSON.parse(new TextDecoder().decode(unb64(parts[0])));
      claims = JSON.parse(new TextDecoder().decode(unb64(parts[1])));
      signature = unb64(parts[2]);
    } catch {
      return null;
    }
    if (header?.alg !== 'RS256' || typeof header.kid !== 'string' || !claims) return null;
    const key = await signingKey(header.kid);
    if (!key) return null;
    const ok = await crypto.subtle.verify('RSASSA-PKCS1-v1_5', key, signature, enc.encode(`${parts[0]}.${parts[1]}`));
    if (!ok) return null;
    const now = deps.now() / 1000;
    const audiences = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
    const workflowRef = String(claims.job_workflow_ref ?? '');
    const valid =
      claims.iss === config.oidcIssuer &&
      audiences.includes(config.audience) &&
      typeof claims.exp === 'number' &&
      claims.exp > now - 60 &&
      (typeof claims.nbf !== 'number' || claims.nbf < now + 60) &&
      claims.repository === config.repo &&
      workflows.some((w) => workflowRef === `${config.repo}/.github/workflows/${w}@refs/heads/main`);
    return valid ? claims : null;
  }

  const bearer = (req) => (req.headers.get('authorization') ?? '').replace(/^Bearer\s+/i, '');

  // ---- storage -------------------------------------------------------------
  //
  // Keys (the subscriptions written by earlier versions stay valid; the
  // failed:<role> of the first version is no longer read):
  //   sub:<id>        a subscription {id, role, url, secret, createdAt, expiresAt,
  //                   rev?, lastAt?, retry?, outbox?}. rev: new at each
  //                   events/subscribe (a send judges only the revision it
  //                   started with). lastAt: when it last received an event.
  //                   retry: {at, failures} after a failed delivery (the
  //                   eventId and keys of earlier versions are not read).
  //                   outbox: {eventId, keys, body}, the event it is being
  //                   sent, stored before the first send and kept until it is
  //                   known to have arrived (removed after its reports are
  //                   marked in pending); every send of it is the same.
  //   pending:<role>  the reports waiting for the role, oldest first:
  //                   [{number, kind, title, url, at, sentTo?: [subscription id]}].
  //                   A report leaves when every subscriber of the role has it.
  //   last:<role>     when the role last received an event (for the status)
  //   open:<role>     {until} after a writer opened the role (D-115): until
  //                   then, a new subscription of the role is taken; the first
  //                   one removes it. Refreshes need no opening.
  //   sending:<role>  {id, at, until} while an event for the role is being sent;
  //                   the timer is set to until, in case the send never comes
  //                   back. Only the send that holds it records its answers.
  //   deliveries      the times of the deliveries in the last hour, including
  //                   those being sent (they are reserved before sending)
  //   log, mcplog     what happened, newest first

  // Changes of the state are made one at a time. The webhooks are sent between
  // a claim and its commit, outside this lock, so that a slow callback holds
  // nothing up; the claim reserves what is being sent, so nothing goes twice.
  let chain = Promise.resolve();
  function locked(fn) {
    const run = chain.then(fn);
    chain = run.catch(() => {});
    return run;
  }

  async function subscriptions() {
    const out = [];
    for (const [key, sub] of await store.list({ prefix: 'sub:' })) {
      if (sub.expiresAt !== null && sub.expiresAt <= deps.now()) {
        await store.delete(key); // delivery stops at expiry
      } else {
        out.push(sub);
      }
    }
    return out;
  }

  async function savePending(role, items) {
    if (items.length > 0) await store.put(`pending:${role}`, items);
    else await store.delete(`pending:${role}`);
  }

  async function note(text) {
    const lines = [`${new Date(deps.now()).toISOString()} ${text}`, ...((await store.get('log')) ?? [])];
    await store.put('log', lines.slice(0, 60));
  }

  // What MCP clients asked, newest first: the method names, the protocol
  // version and the client's name. No arguments and no header values.
  async function trace(text) {
    const lines = [`${new Date(deps.now()).toISOString()} ${text}`, ...((await store.get('mcplog')) ?? [])];
    await store.put('mcplog', lines.slice(0, 40));
  }

  /** Whether a stored subscription is still in force (an expired one is no more than a new one). */
  const live = (sub) => Boolean(sub) && (sub.expiresAt === null || sub.expiresAt > deps.now());

  async function openUntil(role) {
    const opened = await store.get(`open:${role}`);
    return opened && opened.until > deps.now() ? opened.until : null;
  }

  async function deliveriesInLastHour() {
    return ((await store.get('deliveries')) ?? []).filter((t) => t > deps.now() - 3600_000);
  }

  // ---- delivery ------------------------------------------------------------

  async function post(sub, id, body) {
    const timestamp = Math.floor(deps.now() / 1000);
    return deps.fetch(sub.url, {
      method: 'POST',
      redirect: 'manual',
      signal: AbortSignal.timeout(10_000),
      headers: {
        'content-type': 'application/json',
        'webhook-id': id,
        'webhook-timestamp': String(timestamp),
        'webhook-signature': await sign(sub.secret, id, timestamp, body),
        'x-mcp-subscription-id': sub.id,
      },
      body,
    });
  }

  async function verifyCallback(sub) {
    const challenge = randomId('ch_');
    let res;
    try {
      res = await post(sub, randomId('msg_'), JSON.stringify({ type: 'verification', challenge }));
    } catch (e) {
      throw new RpcError(-32015, 'CallbackEndpointError', { reason: e?.name === 'TimeoutError' ? 'timeout' : 'unreachable' });
    }
    let echoed = null;
    try {
      echoed = (await res.json())?.challenge;
    } catch {
      /* not JSON */
    }
    if (res.status < 200 || res.status >= 300 || typeof echoed !== 'string' || !timingSafeEqual(echoed, challenge)) {
      throw new RpcError(-32015, 'CallbackEndpointError', { reason: 'challenge_failed' });
    }
  }

  const itemKey = (i) => `${i.number}@${i.at}`;
  const has = (item, sub) => (item.sentTo ?? []).includes(sub.id);
  // What the event promises (payloadSchema), without whom a report reached.
  const publicItem = ({ number, kind, title, url, at }) => ({ number, kind, title, url, at });
  const numbers = (keys) => keys.map((k) => `#${k.slice(0, k.indexOf('@'))}`).join(' ');

  /** When a subscription may get its next event: after its cool-down and its retry time. */
  function dueAt(sub) {
    const at = (sub.lastAt ?? 0) + config.cooldownMs;
    return sub.retry ? Math.max(at, sub.retry.at) : at;
  }

  /** A new event that covers the given reports (the task looks for its work on GitHub; the list is a hint, so a long one is cut). */
  function newEvent(role, items, now) {
    const eventId = randomId('evt_');
    const body = JSON.stringify({
      eventId,
      name: EVENT_NAME,
      timestamp: new Date(now).toISOString(),
      data: { repo: config.repo, role, count: items.length, items: items.slice(-config.maxItemsPerEvent).map(publicItem) },
      cursor: null,
    });
    return { eventId, keys: items.map(itemKey), body };
  }

  /**
   * The event a subscriber gets now. An event that it may already have (a
   * send failed, timed out, or never came back) is sent again unchanged, with
   * its id, so that the receiver can tell it is the same; reports that came
   * in meanwhile go in the next event. An outbox none of whose reports the
   * subscriber still needs (they were reported again since) is replaced.
   */
  function eventFor(role, sub, own, now) {
    const needed = new Set(own.map(itemKey));
    if (sub.outbox && sub.outbox.keys.some((k) => needed.has(k))) return sub.outbox;
    return newEvent(role, own, now);
  }

  /**
   * Under the lock, with no I/O but the storage and the timer: decides what
   * goes out now and reserves it (the role, one delivery of the hour per
   * subscriber, and the event in each subscriber's outbox, so that a send
   * that never comes back is sent again as it was). Returns the plan, or why
   * nothing goes out.
   */
  async function claim(role) {
    const items = (await store.get(`pending:${role}`)) ?? [];
    if (items.length === 0) return 'nothing';
    const held = await store.get(`sending:${role}`);
    if (held && held.until > deps.now()) return 'sending';
    const subs = (await subscriptions()).filter((s) => s.role === role);
    if (subs.length === 0) return 'no-subscriber';
    // A report that every subscriber has is done (one may have left since).
    const rest = items.filter((i) => !subs.every((s) => has(i, s)));
    if (rest.length !== items.length) await savePending(role, rest);
    if (rest.length === 0) return 'nothing';

    const now = deps.now();
    const due = [];
    let waiting = 'cooldown';
    for (const sub of subs) {
      const own = rest.filter((i) => !has(i, sub));
      if (own.length === 0) continue;
      if (dueAt(sub) > now) {
        if (sub.retry && sub.retry.at > now) waiting = 'retry-wait';
        continue;
      }
      due.push({ sub, items: own });
    }
    if (due.length === 0) return waiting;
    const recent = await deliveriesInLastHour();
    const room = config.maxDeliveriesPerHour - recent.length;
    if (room <= 0) return 'hourly-limit';
    const targets = due.slice(0, room); // the others wait for room
    for (const target of targets) {
      target.event = eventFor(role, target.sub, target.items, now);
      if (target.event !== target.sub.outbox) {
        target.sub = { ...target.sub, outbox: target.event };
        await store.put(`sub:${target.sub.id}`, target.sub);
      }
    }
    await store.put('deliveries', [...recent, ...targets.map(() => now)]);
    const lease = randomId('lease_');
    await store.put(`sending:${role}`, { id: lease, at: now, until: now + config.sendLeaseMs });
    // If the instance stops while sending, nothing commits: the timer then
    // comes at the end of the lease and sends the outboxes again, unchanged.
    // (The reserved deliveries are not given back; they leave with the hour.)
    await reschedule();
    return { role, at: now, lease, targets };
  }

  /** Sends one subscriber its event. A time-out, 408, 429 and 5xx are tried again (3 attempts). */
  async function sendTo({ sub, event }) {
    for (let attempt = 0; attempt < 3; attempt++) {
      if (attempt > 0) await sleep(500 * 2 ** attempt);
      try {
        const res = await post(sub, event.eventId, event.body);
        await res.body?.cancel();
        if (res.status >= 200 && res.status < 300) return 'delivered';
        if (res.status === 410) return 'gone';
        if (res.status < 500 && res.status !== 408 && res.status !== 429) break;
      } catch {
        /* tried again */
      }
    }
    return 'failed';
  }

  /** Gives back reserved deliveries (made at the time at) that did not happen. */
  async function giveBack(at, count) {
    if (count === 0) return;
    const times = (await store.get('deliveries')) ?? [];
    for (let k = 0; k < count; k++) {
      const n = times.indexOf(at);
      if (n >= 0) times.splice(n, 1);
    }
    await store.put('deliveries', times);
  }

  /**
   * Under the lock: records which subscriber got which reports, schedules a
   * retry for each one that did not, and gives back their reserved deliveries.
   * Reports that came in while sending stay for the next event.
   *
   * Only the send that still holds the role's lease records its answers. One
   * whose lease ran out has been replaced by a later send of the same
   * outboxes, which records what happened; a late answer of the earlier one
   * changes no subscription and no time of delivery.
   *
   * A failure or a 410 changes a subscription only if it is still the
   * revision the send started with: one that was subscribed again meanwhile
   * has answered a newer request, so it keeps its state (and its outbox) and
   * gets the event again at its next turn.
   *
   * The writes are ordered so that a stop between any two of them never
   * sends a report that arrived again under another event id: the reports
   * are marked as received first, and a subscriber forgets its outbox (and
   * starts its cool-down) last. A stop before the marks leaves the outbox,
   * which is sent again unchanged; a stop after them leaves an outbox none of
   * whose reports is needed, which is never sent and is replaced by the next
   * event (eventFor). Such a stop may let the next event come before the end
   * of the cool-down, or send an event twice under its own id (D-112).
   */
  async function commit(plan, outcomes) {
    const { role, at } = plan;
    const now = deps.now();
    await giveBack(at, outcomes.filter((o) => o !== 'delivered').length);
    if ((await store.get(`sending:${role}`))?.id !== plan.lease) {
      await note(
        `${role}: a send that lost its lease came back (${outcomes.join(', ')}); not applied, the later send records it`,
      );
      return 'superseded';
    }
    await store.delete(`sending:${role}`);

    const reached = new Map(); // subscription id -> {eventId, keys} of the event it got
    for (const [n, { sub, event }] of plan.targets.entries()) {
      const outcome = outcomes[n];
      const id8 = sub.id.slice(0, 8);
      const what = numbers(event.keys);
      if (outcome === 'delivered') {
        reached.set(sub.id, { eventId: event.eventId, keys: new Set(event.keys) });
        await note(`${role}: delivered ${what} to ${id8}`);
        continue;
      }
      const current = await store.get(`sub:${sub.id}`);
      if (!current || current.rev !== sub.rev) {
        await note(`${role}: ${outcome} for ${what} to ${id8}, which changed while sending; not applied`);
        continue;
      }
      if (outcome === 'gone') {
        await store.delete(`sub:${sub.id}`);
        await note(`${role}: delivery failed for ${what}; ${id8} is gone`);
      } else {
        const failures = (current.retry?.failures ?? 0) + 1;
        const retryAt = now + Math.min(config.retryMs * 2 ** (failures - 1), config.maxRetryMs);
        await store.put(`sub:${sub.id}`, { ...current, retry: { at: retryAt, failures } });
        await note(`${role}: delivery failed for ${what} to ${id8}; retry at ${new Date(retryAt).toISOString()}`);
      }
    }

    const subs = (await subscriptions()).filter((s) => s.role === role);
    const ids = new Set(subs.map((s) => s.id));
    const items = ((await store.get(`pending:${role}`)) ?? []).map((item) => {
      const sentTo = new Set((item.sentTo ?? []).filter((id) => ids.has(id)));
      for (const [id, { keys }] of reached) if (ids.has(id) && keys.has(itemKey(item))) sentTo.add(id);
      return sentTo.size > 0 ? { ...item, sentTo: [...sentTo] } : publicItem(item);
    });
    // Without a subscriber, everything waits for one.
    await savePending(role, subs.length === 0 ? items : items.filter((i) => !subs.every((s) => has(i, s))));
    if (reached.size > 0) await store.put(`last:${role}`, at);

    // Last: a subscriber that got its event forgets it and starts its cool-down.
    for (const [id, { eventId }] of reached) {
      const current = await store.get(`sub:${id}`);
      if (!current) continue;
      const { retry: _done, outbox, ...kept } = current;
      if (outbox && outbox.eventId !== eventId) kept.outbox = outbox;
      await store.put(`sub:${id}`, { ...kept, lastAt: at });
    }
    return reached.size > 0 ? 'delivered' : 'failed';
  }

  /** Sends what is waiting for a role: each subscriber at most once per cool-down. */
  async function flush(role) {
    const plan = await locked(() => claim(role));
    if (typeof plan === 'string') return plan;
    const outcomes = await Promise.all(plan.targets.map((t) => sendTo(t).catch(() => 'failed')));
    return locked(() => commit(plan, outcomes));
  }

  /** The time at which something that is waiting can be sent, or null. */
  async function nextFlushAt() {
    const subs = await subscriptions();
    const recent = await deliveriesInLastHour();
    const now = deps.now();
    let next = null;
    for (const role of ROLES) {
      const items = (await store.get(`pending:${role}`)) ?? [];
      let at = null;
      for (const sub of subs) {
        if (sub.role !== role || items.every((i) => has(i, sub))) continue;
        at = at === null ? dueAt(sub) : Math.min(at, dueAt(sub));
      }
      if (at === null) continue; // nobody to send to: sent when somebody subscribes
      // While another call sends for the role, that call schedules what is left.
      const lease = await store.get(`sending:${role}`);
      if (lease && lease.until > now) at = Math.max(at, lease.until);
      if (recent.length >= config.maxDeliveriesPerHour) at = Math.max(at, Math.min(...recent) + 3600_000);
      at = Math.max(at, now + 1000);
      next = next === null ? at : Math.min(next, at);
    }
    return next;
  }

  async function reschedule() {
    const at = await nextFlushAt();
    if (at !== null && deps.schedule) await deps.schedule(at);
  }

  async function flushAll() {
    await Promise.all(ROLES.map((role) => flush(role)));
    await locked(reschedule);
  }

  // ---- MCP -----------------------------------------------------------------

  const eventDefinition = {
    name: EVENT_NAME,
    description:
      `A role label (role:<role>) was put on an Issue or pull request of ${config.repo}: ` +
      'work is waiting for that role. Labels put on within a few minutes arrive as one event. ' +
      `count is the number of reports the event covers; items lists the newest ${config.maxItemsPerEvent} of them. ` +
      'A new subscription is taken only for a short time after a maintainer of the repository opens its role; refreshes are always taken.',
    delivery: ['webhook'],
    inputSchema: {
      type: 'object',
      properties: { role: { type: 'string', enum: config.subscriptionRoles, description: 'The role to watch.' } },
      required: ['role'],
      additionalProperties: false,
    },
    payloadSchema: {
      type: 'object',
      properties: {
        repo: { type: 'string' },
        role: { type: 'string', enum: ROLES },
        count: { type: 'integer' },
        items: {
          type: 'array',
          items: {
            type: 'object',
            properties: {
              number: { type: 'integer' },
              kind: { type: 'string', enum: ['issue', 'pull_request'] },
              title: { type: 'string' },
              url: { type: 'string' },
              at: { type: 'string' },
            },
            required: ['number', 'kind', 'title', 'url', 'at'],
          },
        },
      },
      required: ['repo', 'role', 'count', 'items'],
    },
  };

  const statusTool = {
    name: 'handoff_status',
    title: 'Hand-off status',
    description:
      'Lists, per role, the Issues and pull requests whose role label has been reported but not yet delivered, and when each role was last notified.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: false },
  };

  const serverInfo = { name: 'openut-handoff-events', title: 'OpenUT hand-off events', version: '1.0.0' };
  const capabilities = { tools: { listChanged: false }, events: {} };

  async function status() {
    const subs = await subscriptions();
    const now = deps.now();
    const roles = {};
    for (const role of ROLES) {
      const own = subs.filter((s) => s.role === role);
      const retries = own.filter((s) => s.retry).map((s) => s.retry.at);
      const lease = await store.get(`sending:${role}`);
      const until = await openUntil(role);
      roles[role] = {
        subscribers: own.length,
        // Until when a new subscription is taken (D-115), or null: closed.
        openUntil: until === null ? null : new Date(until).toISOString(),
        // How many subscribers each report reached (the subscription ids are not shown).
        pending: ((await store.get(`pending:${role}`)) ?? []).map((i) => ({
          ...publicItem(i),
          reached: own.filter((s) => has(i, s)).length,
        })),
        lastDelivery: (await store.get(`last:${role}`)) ?? null,
        retryAt: retries.length > 0 ? Math.min(...retries) : null,
        sending: Boolean(lease && lease.until > now),
      };
    }
    return {
      repo: config.repo,
      roles,
      deliveriesLastHour: (await deliveriesInLastHour()).length,
      log: (await store.get('log')) ?? [],
      mcp: (await store.get('mcplog')) ?? [],
    };
  }

  function subscribeArgs(params) {
    const args = params.arguments ?? {};
    const delivery = params.delivery ?? {};
    if (params.name !== EVENT_NAME) throw new RpcError(-32602, 'unknown event');
    if (typeof args !== 'object' || !ROLES.includes(args.role) || Object.keys(args).length !== 1) {
      throw new RpcError(-32602, 'arguments must be {role}');
    }
    if (delivery.mode !== 'webhook' || typeof delivery.url !== 'string') {
      throw new RpcError(-32602, 'delivery must be a webhook with a url');
    }
    if (!callbackAllowed(delivery.url, config.callbackHosts)) throw new RpcError(-32602, 'callback url is not allowed');
    return { role: args.role, args, url: delivery.url, delivery };
  }

  const instructions = `Subscribe to ${EVENT_NAME} with {"role": "<role>"} to be told when work is handed to that role in ${config.repo}.`;

  async function rpc(method, params) {
    switch (method) {
      case 'initialize': {
        const asked = String(params.protocolVersion ?? '');
        return {
          // An unknown version gets the newest legacy one this server speaks.
          protocolVersion: LEGACY.includes(asked) ? asked : LEGACY[LEGACY.length - 1],
          capabilities,
          serverInfo,
          instructions,
        };
      }
      case 'server/discover':
        return {
          supportedVersions: SUPPORTED,
          capabilities,
          _meta: { [META_SERVER]: { name: serverInfo.name, version: serverInfo.version } },
          instructions,
          ...CACHE,
        };
      case 'ping':
        return {};
      case 'tools/list':
        return { tools: [statusTool], ...CACHE };
      case 'tools/call': {
        if (params.name !== statusTool.name) throw new RpcError(-32602, 'unknown tool');
        const data = await status();
        return { content: [{ type: 'text', text: JSON.stringify(data) }], structuredContent: data };
      }
      case 'events/list':
        return { events: [eventDefinition], ...CACHE };
      case 'events/subscribe': {
        const { role, args, url, delivery } = subscribeArgs(params);
        const secret = delivery.secret;
        if (!secretBytes(secret)) throw new RpcError(-32602, 'invalid secret');
        const id = await subscriptionId(url, EVENT_NAME, args);
        // A refresh (a subscription on record for this callback URL and these
        // arguments) is always taken. A new subscription needs its role to be
        // open (D-115), and is refused before its callback is called.
        const closed = async (current) => {
          if (current || (await openUntil(role)) !== null) return;
          await note(`${role}: refused new subscription ${id.slice(0, 8)} (closed)`);
          throw new RpcError(-32000, 'new subscriptions are closed', { reason: 'closed' });
        };
        const stored = await store.get(`sub:${id}`);
        const existing = live(stored) ? stored : null;
        await closed(existing);
        let expiresAt = deps.now() + config.defaultTtlMs;
        if (params.ttlMs === null) expiresAt = null;
        else if (typeof params.ttlMs === 'number' && params.ttlMs > 0) {
          expiresAt = deps.now() + Math.max(config.minTtlMs, Math.min(params.ttlMs, config.defaultTtlMs));
        }
        const sub = { id, role, url, secret, createdAt: existing?.createdAt ?? deps.now(), expiresAt, rev: randomId('rev_') };
        const verified = !existing || existing.secret !== secret;
        if (verified) await verifyCallback(sub);
        const { renewed, replaced } = await locked(async () => {
          // Keep what the deliveries recorded meanwhile, and the event the
          // callback may already have (it is sent again with its id). A
          // callback that has just answered the challenge is tried again
          // without waiting.
          const found = await store.get(`sub:${id}`);
          const current = live(found) ? found : null;
          await closed(current); // the role may have closed meanwhile
          const replaced = [];
          if (!current) {
            // One new subscription per opening. It takes the place of the
            // role's oldest subscriptions beyond the limit (a task made again
            // replaces the one it follows).
            await store.delete(`open:${role}`);
            const others = (await subscriptions())
              .filter((s) => s.role === role && s.id !== id)
              .sort((a, b) => a.createdAt - b.createdAt);
            for (const old of others.slice(0, Math.max(0, others.length + 1 - config.maxSubscriptionsPerRole))) {
              await store.delete(`sub:${old.id}`);
              replaced.push(old.id.slice(0, 8));
            }
            if (found) sub.createdAt = deps.now(); // an expired record is not continued
          }
          if (current?.lastAt !== undefined) sub.lastAt = current.lastAt;
          if (current?.retry && !verified) sub.retry = current.retry;
          if (current?.outbox) sub.outbox = current.outbox;
          await store.put(`sub:${id}`, sub);
          return { renewed: Boolean(current), replaced };
        });
        const instead = replaced.length > 0 ? ` (replaces ${replaced.join(', ')})` : '';
        await note(`${role}: ${renewed ? 'refreshed' : 'subscribed'} ${id.slice(0, 8)}${instead}`);
        await locked(reschedule); // what was waiting for a subscriber goes out soon
        return {
          id,
          refreshBefore: expiresAt === null ? null : new Date(expiresAt).toISOString(),
          cursor: null,
          truncated: false,
        };
      }
      case 'events/unsubscribe': {
        const { role, args, url } = subscribeArgs(params);
        const id = await subscriptionId(url, EVENT_NAME, args);
        await locked(() => store.delete(`sub:${id}`));
        await note(`${role}: unsubscribed ${id.slice(0, 8)}`);
        return {};
      }
      default:
        throw new RpcError(-32601, `Method not found: ${method}`, undefined, 404);
    }
  }

  // The revision a request speaks: what its body declares, else its header.
  // A request that declares nothing is legacy (initialize, or a call after it).
  // This server is lenient about the mirrored headers of the modern revision:
  // a missing one is accepted, a contradicting one is refused.
  function era(message, headers) {
    const inBody = message.params?._meta?.[META_VERSION];
    const inHeader = headers.version;
    if (inBody !== undefined && inHeader !== undefined && inBody !== inHeader) {
      throw new RpcError(-32020, 'Header mismatch: MCP-Protocol-Version does not match the request body', undefined, 400);
    }
    if (headers.method !== undefined && headers.method !== message.method) {
      throw new RpcError(-32020, 'Header mismatch: Mcp-Method does not match the request body', undefined, 400);
    }
    const asked = inBody ?? inHeader;
    if (asked === undefined) return message.method === 'server/discover' ? MODERN : 'legacy';
    if (!SUPPORTED.includes(asked)) {
      throw new RpcError(-32022, 'Unsupported protocol version', { supported: SUPPORTED, requested: String(asked).slice(0, 40) }, 400);
    }
    return asked === MODERN ? MODERN : 'legacy';
  }

  // Returns { reply, http }. reply is null for a notification.
  async function answer(message, headers = {}) {
    const id = message?.id;
    if (!message || typeof message.method !== 'string') {
      return { reply: { jsonrpc: '2.0', id: id ?? null, error: { code: -32600, message: 'invalid request' } }, http: 400 };
    }
    if (id === undefined || id === null) return { reply: null, http: 202 }; // a notification
    let modern = false;
    try {
      modern = era(message, headers) === MODERN;
      const result = await rpc(message.method, message.params ?? {});
      // Every result of the modern revision says that it is complete.
      return { reply: { jsonrpc: '2.0', id, result: modern ? { resultType: 'complete', ...result } : result }, http: 200 };
    } catch (e) {
      if (e instanceof RpcError) {
        // Legacy clients get protocol errors with 200, as before; the modern
        // revision asks for 400 and 404 on the errors it defines.
        const http = modern || e.code === -32020 || e.code === -32022 ? e.http : 200;
        return { reply: { jsonrpc: '2.0', id, error: { code: e.code, message: e.message, data: e.data } }, http };
      }
      console.error(e);
      return { reply: { jsonrpc: '2.0', id, error: { code: -32603, message: 'internal error' } }, http: 200 };
    }
  }

  const json = (data, status = 200) =>
    new Response(JSON.stringify(data), { status, headers: { 'content-type': 'application/json' } });

  // ---- label reports from GitHub Actions ------------------------------------

  async function notify(req) {
    if (!(await verifyActionsToken(bearer(req), config.workflows))) return json({ error: 'unauthorized' }, 401);
    let body;
    try {
      body = await req.json();
    } catch {
      return json({ error: 'invalid json' }, 400);
    }
    const role = String(body?.role ?? '').replace(/^role:/, '');
    const number = Number(body?.number);
    if (!ROLES.includes(role) || !Number.isInteger(number) || number <= 0) {
      return json({ error: 'role and number are required' }, 400);
    }
    const kind = body.kind === 'pull_request' ? 'pull_request' : 'issue';
    const item = {
      number,
      kind,
      title: String(body.title ?? '').slice(0, 200),
      url: `https://github.com/${config.repo}/${kind === 'issue' ? 'issues' : 'pull'}/${number}`,
      at: new Date(deps.now()).toISOString(),
    };
    // A new report of a number replaces the waiting one, so it goes to every
    // subscriber again. Nothing is dropped: the list holds at most one report
    // per Issue or PR of the repository.
    await locked(async () => {
      const waiting = ((await store.get(`pending:${role}`)) ?? []).filter((i) => i.number !== number);
      await store.put(`pending:${role}`, [...waiting, item]);
    });
    const outcome = await flush(role);
    await note(`${role}: #${number} reported (${outcome})`);
    await locked(reschedule);
    return json({ ok: true, outcome });
  }

  // ---- opening a role to a new subscription (D-115) -------------------------

  /**
   * A writer of the repository starts the open workflow by hand (only a
   * writer can start a workflow_dispatch); its token opens one role for
   * openMs. Opening again extends the time.
   */
  async function open(req) {
    const claims = await verifyActionsToken(bearer(req), [config.openWorkflow]);
    if (!claims || claims.event_name !== 'workflow_dispatch') return json({ error: 'unauthorized' }, 401);
    let body;
    try {
      body = await req.json();
    } catch {
      return json({ error: 'invalid json' }, 400);
    }
    const role = String(body?.role ?? '').replace(/^role:/, '');
    if (!config.subscriptionRoles.includes(role)) {
      return json({ error: `role must be one of ${config.subscriptionRoles.join(', ')}` }, 400);
    }
    const until = deps.now() + config.openMs;
    await locked(() => store.put(`open:${role}`, { until }));
    const at = new Date(until).toISOString();
    await note(`${role}: open to a new subscription until ${at} (run ${String(claims.run_id ?? '-').slice(0, 20)})`);
    return json({ ok: true, role, openUntil: at });
  }

  async function handle(req) {
    const { pathname } = new URL(req.url);
    if (pathname === '/mcp') {
      const version = String(req.headers.get('mcp-protocol-version') ?? '-').slice(0, 20);
      if (req.method !== 'POST') {
        await trace(`${req.method} /mcp (version ${version}) -> 405`);
        return new Response(null, { status: 405, headers: { allow: 'POST' } });
      }
      let message;
      try {
        message = await req.json();
      } catch {
        await trace(`POST /mcp (version ${version}) -> parse error`);
        return json({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'parse error' } }, 400);
      }
      const seen = (Array.isArray(message) ? message : [message]).slice(0, 8).map((m) => {
        const method = String(m?.method ?? '?').slice(0, 40);
        const client = m?.params?.clientInfo?.name ?? m?.params?._meta?.[META_CLIENT]?.name;
        const asked = m?.params?.protocolVersion ?? m?.params?._meta?.[META_VERSION];
        const extra = [asked, client].filter((v) => typeof v === 'string').map((v) => v.slice(0, 40));
        return extra.length ? `${method}(${extra.join(', ')})` : method;
      });
      const headers = {
        version: req.headers.get('mcp-protocol-version') ?? undefined,
        method: req.headers.get('mcp-method') ?? undefined,
      };
      if (Array.isArray(message)) {
        // Batches exist only in the oldest legacy revision.
        const replies = [];
        for (const m of message) {
          const { reply } = await answer(m);
          if (reply) replies.push(reply);
        }
        await trace(`POST /mcp (version ${version}) batch ${seen.join(', ')}`);
        return replies.length ? json(replies) : new Response(null, { status: 202 });
      }
      const { reply, http } = await answer(message, headers);
      const outcome = reply?.error ? `error ${reply.error.code}` : 'ok';
      await trace(`POST /mcp (version ${version}) ${seen.join(', ')} -> ${http} ${outcome}`);
      return reply ? json(reply, http) : new Response(null, { status: 202 });
    }
    if (pathname === '/notify' && req.method === 'POST') return notify(req);
    if (pathname === '/open' && req.method === 'POST') return open(req);
    if (pathname === '/status' && req.method === 'GET') return json(await status());
    if (pathname === '/' && req.method === 'GET') {
      return new Response(
        'OpenUT hand-off events (MCP endpoint: /mcp). https://github.com/Rytaryu/OpenUT/tree/main/tools/handoff-events\n',
        { headers: { 'content-type': 'text/plain; charset=utf-8' } },
      );
    }
    return new Response('not found\n', { status: 404 });
  }

  return { handle, flush, flushAll, nextFlushAt, status };
}
