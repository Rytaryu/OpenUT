// OpenUT hand-off events: a small MCP server that tells ChatGPT when a role
// label (role:impl, role:review, ...) is put on an Issue or PR of the
// repository. GitHub Actions reports the label with its OIDC token; ChatGPT
// subscribes through MCP Events and receives a signed webhook.
//
// No secret is configured on this server. Senders are checked with GitHub's
// OIDC signing keys, and subscribers must answer a signed challenge.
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
  // Host names (or ".suffix") that a callback URL may use.
  callbackHosts: ['.openai.com', '.chatgpt.com'],
  cooldownMs: 5 * 60_000,
  retryMs: 2 * 60_000,
  maxSubscriptions: 8,
  maxDeliveriesPerHour: 20,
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

  /** Accepts only a token that GitHub issued to a main-branch workflow of the repository. */
  async function verifyActionsToken(token) {
    const parts = token.split('.');
    if (parts.length !== 3) return false;
    let header;
    let claims;
    let signature;
    try {
      header = JSON.parse(new TextDecoder().decode(unb64(parts[0])));
      claims = JSON.parse(new TextDecoder().decode(unb64(parts[1])));
      signature = unb64(parts[2]);
    } catch {
      return false;
    }
    if (header?.alg !== 'RS256' || typeof header.kid !== 'string' || !claims) return false;
    const key = await signingKey(header.kid);
    if (!key) return false;
    const ok = await crypto.subtle.verify('RSASSA-PKCS1-v1_5', key, signature, enc.encode(`${parts[0]}.${parts[1]}`));
    if (!ok) return false;
    const now = deps.now() / 1000;
    const audiences = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
    const workflowRef = String(claims.job_workflow_ref ?? '');
    return (
      claims.iss === config.oidcIssuer &&
      audiences.includes(config.audience) &&
      typeof claims.exp === 'number' &&
      claims.exp > now - 60 &&
      (typeof claims.nbf !== 'number' || claims.nbf < now + 60) &&
      claims.repository === config.repo &&
      config.workflows.some((w) => workflowRef === `${config.repo}/.github/workflows/${w}@refs/heads/main`)
    );
  }

  // ---- storage -------------------------------------------------------------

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

  /** Sends what is waiting for a role, at most once per cool-down. */
  async function flush(role) {
    const items = (await store.get(`pending:${role}`)) ?? [];
    if (items.length === 0) return 'nothing';
    const last = (await store.get(`last:${role}`)) ?? 0;
    if (deps.now() - last < config.cooldownMs) return 'cooldown';
    const recent = await deliveriesInLastHour();
    if (recent.length >= config.maxDeliveriesPerHour) return 'hourly-limit';
    const subs = (await subscriptions()).filter((s) => s.role === role);
    if (subs.length === 0) return 'no-subscriber';

    const eventId = randomId('evt_');
    const body = JSON.stringify({
      eventId,
      name: EVENT_NAME,
      timestamp: new Date(deps.now()).toISOString(),
      data: { repo: config.repo, role, count: items.length, items },
      cursor: null,
    });
    let delivered = 0;
    for (const sub of subs) {
      for (let attempt = 0; attempt < 3; attempt++) {
        if (attempt > 0) await sleep(500 * 2 ** attempt);
        try {
          const res = await post(sub, eventId, body);
          await res.body?.cancel();
          if (res.status >= 200 && res.status < 300) {
            delivered++;
            break;
          }
          if (res.status === 410) await store.delete(`sub:${sub.id}`);
          // Only a time-out, 429 and 5xx are worth another attempt.
          if (res.status < 500 && res.status !== 408 && res.status !== 429) break;
        } catch {
          /* tried again */
        }
      }
    }
    if (delivered === 0) {
      await store.put(`failed:${role}`, deps.now());
      await note(`${role}: delivery failed for ${items.length} item(s)`);
      return 'failed';
    }
    // Reports that arrived while the event was being sent stay for the next one.
    const sent = new Set(items.map((i) => `${i.number}@${i.at}`));
    const rest = ((await store.get(`pending:${role}`)) ?? []).filter((i) => !sent.has(`${i.number}@${i.at}`));
    if (rest.length > 0) await store.put(`pending:${role}`, rest);
    else await store.delete(`pending:${role}`);
    await store.delete(`failed:${role}`);
    await store.put(`last:${role}`, deps.now());
    await store.put('deliveries', [...recent, deps.now()]);
    await note(`${role}: delivered ${items.map((i) => `#${i.number}`).join(' ')} to ${delivered}`);
    return 'delivered';
  }

  /** The time at which something that is waiting can be sent, or null. */
  async function nextFlushAt() {
    const subs = await subscriptions();
    const recent = await deliveriesInLastHour();
    let next = null;
    for (const role of ROLES) {
      if (((await store.get(`pending:${role}`)) ?? []).length === 0) continue;
      if (!subs.some((s) => s.role === role)) continue; // sent when somebody subscribes
      let at = ((await store.get(`last:${role}`)) ?? 0) + config.cooldownMs;
      const failed = await store.get(`failed:${role}`);
      if (failed) at = Math.max(at, failed + config.retryMs);
      if (recent.length >= config.maxDeliveriesPerHour) at = Math.max(at, Math.min(...recent) + 3600_000);
      at = Math.max(at, deps.now() + 1000);
      next = next === null ? at : Math.min(next, at);
    }
    return next;
  }

  async function reschedule() {
    const at = await nextFlushAt();
    if (at !== null && deps.schedule) await deps.schedule(at);
  }

  async function flushAll() {
    for (const role of ROLES) await flush(role);
    await reschedule();
  }

  // ---- MCP -----------------------------------------------------------------

  const eventDefinition = {
    name: EVENT_NAME,
    description:
      `A role label (role:<role>) was put on an Issue or pull request of ${config.repo}: ` +
      'work is waiting for that role. Labels put on within a few minutes arrive as one event.',
    delivery: ['webhook'],
    inputSchema: {
      type: 'object',
      properties: { role: { type: 'string', enum: ROLES, description: 'The role to watch.' } },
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
    const roles = {};
    for (const role of ROLES) {
      roles[role] = {
        subscribers: subs.filter((s) => s.role === role).length,
        pending: (await store.get(`pending:${role}`)) ?? [],
        lastDelivery: (await store.get(`last:${role}`)) ?? null,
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
        const existing = await store.get(`sub:${id}`);
        if (!existing && (await subscriptions()).length >= config.maxSubscriptions) {
          throw new RpcError(-32000, 'too many subscriptions');
        }
        let expiresAt = deps.now() + config.defaultTtlMs;
        if (params.ttlMs === null) expiresAt = null;
        else if (typeof params.ttlMs === 'number' && params.ttlMs > 0) {
          expiresAt = deps.now() + Math.max(config.minTtlMs, Math.min(params.ttlMs, config.defaultTtlMs));
        }
        const sub = { id, role, url, secret, createdAt: existing?.createdAt ?? deps.now(), expiresAt };
        if (!existing || existing.secret !== secret) await verifyCallback(sub);
        await store.put(`sub:${id}`, sub);
        await note(`${role}: ${existing ? 'refreshed' : 'subscribed'} ${id.slice(0, 8)}`);
        await reschedule(); // what was waiting for a subscriber goes out soon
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
        await store.delete(`sub:${id}`);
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
    const token = (req.headers.get('authorization') ?? '').replace(/^Bearer\s+/i, '');
    if (!token || !(await verifyActionsToken(token))) return json({ error: 'unauthorized' }, 401);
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
    const waiting = ((await store.get(`pending:${role}`)) ?? []).filter((i) => i.number !== number);
    await store.put(`pending:${role}`, [...waiting, item].slice(-50));
    const outcome = await flush(role);
    await note(`${role}: #${number} reported (${outcome})`);
    await reschedule();
    return json({ ok: true, outcome });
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
