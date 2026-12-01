// OpenUT hand-off events: a small MCP server that tells ChatGPT when a role
// label (role:impl, role:review, ...) is put on an Issue or PR of the
// repository. GitHub Actions reports the label with its OIDC token; ChatGPT
// subscribes through MCP Events and receives a signed webhook.
//
// No secret is configured on this server. Senders are checked with GitHub's
// OIDC signing keys, and subscribers must answer a signed challenge.

export type Role = "impl" | "review" | "design" | "ux" | "docs" | "pm";
export const ROLES: Role[] = ["impl", "review", "design", "ux", "docs", "pm"];
export const EVENT_NAME = "handoff.requested";

export interface Config {
  repo: string;
  audience: string;
  oidcIssuer: string;
  /** Workflow files of the repository's main branch that may report labels. */
  workflows: string[];
  /** Host names (or ".suffix") that a callback URL may use. */
  callbackHosts: string[];
  cooldownMs: number;
  maxSubscriptions: number;
  maxDeliveriesPerHour: number;
  defaultTtlMs: number;
  minTtlMs: number;
}

export const DEFAULT_CONFIG: Config = {
  repo: "Rytaryu/OpenUT",
  audience: "openut-handoff-events",
  oidcIssuer: "https://token.actions.githubusercontent.com",
  workflows: ["handoff.yml", "handoff-events.yml", "owner-reply.yml"],
  callbackHosts: [".openai.com", ".chatgpt.com"],
  cooldownMs: 5 * 60_000,
  maxSubscriptions: 8,
  maxDeliveriesPerHour: 20,
  defaultTtlMs: 7 * 24 * 3600_000,
  minTtlMs: 3600_000,
};

export interface Item {
  number: number;
  kind: "issue" | "pull_request";
  title: string;
  url: string;
  at: string;
}

interface Subscription {
  id: string;
  role: Role;
  url: string;
  secret: string;
  createdAt: number;
  expiresAt: number | null;
}

interface Deps {
  kv: Deno.Kv;
  fetch: typeof fetch;
  now: () => number;
  config: Config;
}

const enc = new TextEncoder();

function b64(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s);
}

function unb64(text: string): Uint8Array<ArrayBuffer> {
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  const bytes = new Uint8Array(new ArrayBuffer(s.length));
  for (let i = 0; i < s.length; i++) bytes[i] = s.charCodeAt(i);
  return bytes;
}

/** JSON with sorted keys, so equal arguments give equal text. */
export function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    const o = value as Record<string, unknown>;
    return `{${Object.keys(o).sort().map((k) => `${JSON.stringify(k)}:${canonicalJson(o[k])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

export function secretBytes(secret: string): Uint8Array<ArrayBuffer> | null {
  if (!secret.startsWith("whsec_")) return null;
  try {
    const bytes = unb64(secret.slice("whsec_".length));
    return bytes.length >= 24 && bytes.length <= 64 ? bytes : null;
  } catch {
    return null;
  }
}

/** Standard Webhooks: v1,<base64 HMAC-SHA256 of "id.timestamp.body">. */
export async function sign(secret: string, id: string, timestamp: number, body: string) {
  const raw = secretBytes(secret);
  if (!raw) throw new Error("invalid secret");
  const key = await crypto.subtle.importKey("raw", raw, { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
  ]);
  const mac = await crypto.subtle.sign("HMAC", key, enc.encode(`${id}.${timestamp}.${body}`));
  return `v1,${b64(new Uint8Array(mac))}`;
}

export async function subscriptionId(url: string, name: string, args: unknown) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    enc.encode(`public\n${url}\n${name}\n${canonicalJson(args)}`),
  );
  return b64(new Uint8Array(digest)).replace(/[+/=]/g, "").slice(0, 32);
}

function randomId(prefix: string) {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return prefix + Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function timingSafeEqual(a: string, b: string) {
  const x = enc.encode(a), y = enc.encode(b);
  let diff = x.length ^ y.length;
  for (let i = 0; i < Math.max(x.length, y.length); i++) diff |= (x[i] ?? 0) ^ (y[i] ?? 0);
  return diff === 0;
}

function callbackAllowed(raw: string, hosts: string[]): boolean {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (url.protocol !== "https:" || url.username || url.password) return false;
  const host = url.hostname.toLowerCase();
  return hosts.some((h) => h.startsWith(".") ? host.endsWith(h) : host === h);
}

class RpcError extends Error {
  constructor(public code: number, message: string, public data?: unknown) {
    super(message);
  }
}

// ---- GitHub OIDC -----------------------------------------------------------

interface Jwk {
  kid: string;
  kty: string;
  n: string;
  e: string;
  alg?: string;
}

export function createApp(deps: Deps) {
  const { kv, config } = deps;
  let jwks: { at: number; keys: Jwk[] } | null = null;

  async function signingKey(kid: string): Promise<CryptoKey | null> {
    if (!jwks || deps.now() - jwks.at > 3600_000 || !jwks.keys.some((k) => k.kid === kid)) {
      const res = await deps.fetch(`${config.oidcIssuer}/.well-known/jwks`);
      if (!res.ok) return null;
      jwks = { at: deps.now(), keys: (await res.json()).keys ?? [] };
    }
    const jwk = jwks.keys.find((k) => k.kid === kid && k.kty === "RSA");
    if (!jwk) return null;
    return await crypto.subtle.importKey(
      "jwk",
      { kty: "RSA", n: jwk.n, e: jwk.e, alg: "RS256", ext: true },
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      false,
      ["verify"],
    );
  }

  /** Accepts only a token that GitHub issued to a main-branch workflow of the repository. */
  async function verifyActionsToken(token: string): Promise<boolean> {
    const parts = token.split(".");
    if (parts.length !== 3) return false;
    let header, claims;
    try {
      header = JSON.parse(new TextDecoder().decode(unb64(parts[0])));
      claims = JSON.parse(new TextDecoder().decode(unb64(parts[1])));
    } catch {
      return false;
    }
    if (header.alg !== "RS256" || typeof header.kid !== "string") return false;
    const key = await signingKey(header.kid);
    if (!key) return false;
    const ok = await crypto.subtle.verify(
      "RSASSA-PKCS1-v1_5",
      key,
      unb64(parts[2]),
      enc.encode(`${parts[0]}.${parts[1]}`),
    );
    if (!ok) return false;
    const now = deps.now() / 1000;
    const audiences = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
    const workflowRef = String(claims.job_workflow_ref ?? "");
    return claims.iss === config.oidcIssuer &&
      audiences.includes(config.audience) &&
      typeof claims.exp === "number" && claims.exp > now - 60 &&
      (typeof claims.nbf !== "number" || claims.nbf < now + 60) &&
      claims.repository === config.repo &&
      config.workflows.some((w) => workflowRef === `${config.repo}/.github/workflows/${w}@refs/heads/main`);
  }

  // ---- storage -------------------------------------------------------------

  async function subscriptions(): Promise<Subscription[]> {
    const out: Subscription[] = [];
    for await (const entry of kv.list<Subscription>({ prefix: ["sub"] })) {
      const sub = entry.value;
      if (sub.expiresAt !== null && sub.expiresAt <= deps.now()) {
        await kv.delete(entry.key); // delivery stops at expiry
      } else {
        out.push(sub);
      }
    }
    return out;
  }

  async function note(text: string) {
    const entry = await kv.get<string[]>(["log"]);
    const lines = [`${new Date(deps.now()).toISOString()} ${text}`, ...(entry.value ?? [])];
    await kv.set(["log"], lines.slice(0, 60));
  }

  async function deliveriesInLastHour(): Promise<number[]> {
    const entry = await kv.get<number[]>(["deliveries"]);
    return (entry.value ?? []).filter((t) => t > deps.now() - 3600_000);
  }

  // ---- delivery ------------------------------------------------------------

  async function post(sub: Subscription, id: string, body: string): Promise<Response> {
    const timestamp = Math.floor(deps.now() / 1000);
    return await deps.fetch(sub.url, {
      method: "POST",
      redirect: "manual",
      signal: AbortSignal.timeout(10_000),
      headers: {
        "content-type": "application/json",
        "webhook-id": id,
        "webhook-timestamp": String(timestamp),
        "webhook-signature": await sign(sub.secret, id, timestamp, body),
        "x-mcp-subscription-id": sub.id,
      },
      body,
    });
  }

  async function verifyCallback(sub: Subscription) {
    const challenge = randomId("ch_");
    let res: Response;
    try {
      res = await post(sub, randomId("msg_"), JSON.stringify({ type: "verification", challenge }));
    } catch (e) {
      const reason = e instanceof DOMException && e.name === "TimeoutError" ? "timeout" : "unreachable";
      throw new RpcError(-32015, "CallbackEndpointError", { reason });
    }
    let echoed: unknown = null;
    try {
      echoed = (await res.json())?.challenge;
    } catch { /* not JSON */ }
    if (
      res.status < 200 || res.status >= 300 || typeof echoed !== "string" ||
      !timingSafeEqual(echoed, challenge)
    ) {
      throw new RpcError(-32015, "CallbackEndpointError", { reason: "challenge_failed" });
    }
  }

  /** Sends what is waiting for a role, at most once per cool-down. */
  async function flush(role: Role): Promise<string> {
    const pending = await kv.get<Item[]>(["pending", role]);
    const items = pending.value ?? [];
    if (items.length === 0) return "nothing";
    const last = (await kv.get<number>(["last", role])).value ?? 0;
    if (deps.now() - last < config.cooldownMs) return "cooldown";
    const recent = await deliveriesInLastHour();
    if (recent.length >= config.maxDeliveriesPerHour) return "hourly-limit";
    const subs = (await subscriptions()).filter((s) => s.role === role);
    if (subs.length === 0) return "no-subscriber";

    const eventId = randomId("evt_");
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
        try {
          const res = await post(sub, eventId, body);
          await res.body?.cancel();
          if (res.status >= 200 && res.status < 300) {
            delivered++;
            break;
          }
          if (res.status === 410) await kv.delete(["sub", sub.id]);
          if (
            res.status === 410 || res.status === 413 ||
            (res.status >= 300 && res.status < 500 && res.status !== 429)
          ) {
            break;
          }
        } catch { /* retried below */ }
        await new Promise((r) => setTimeout(r, 500 * 2 ** attempt));
      }
    }
    if (delivered === 0) {
      await note(`${role}: delivery failed for ${items.length} item(s)`);
      return "failed";
    }
    await kv.atomic()
      .check(pending)
      .delete(["pending", role])
      .set(["last", role], deps.now())
      .set(["deliveries"], [...recent, deps.now()])
      .commit();
    await note(`${role}: delivered ${items.map((i) => `#${i.number}`).join(" ")} to ${delivered}`);
    return "delivered";
  }

  async function flushAll() {
    for (const role of ROLES) await flush(role);
  }

  // ---- MCP -----------------------------------------------------------------

  const eventDefinition = {
    name: EVENT_NAME,
    description: `A role label (role:<role>) was put on an Issue or pull request of ${config.repo}: ` +
      "work is waiting for that role. Labels put on within a few minutes arrive as one event.",
    delivery: ["webhook"],
    inputSchema: {
      type: "object",
      properties: { role: { type: "string", enum: ROLES, description: "The role to watch." } },
      required: ["role"],
      additionalProperties: false,
    },
    payloadSchema: {
      type: "object",
      properties: {
        repo: { type: "string" },
        role: { type: "string", enum: ROLES },
        count: { type: "integer" },
        items: {
          type: "array",
          items: {
            type: "object",
            properties: {
              number: { type: "integer" },
              kind: { type: "string", enum: ["issue", "pull_request"] },
              title: { type: "string" },
              url: { type: "string" },
              at: { type: "string" },
            },
            required: ["number", "kind", "title", "url", "at"],
          },
        },
      },
      required: ["repo", "role", "count", "items"],
    },
  };

  const statusTool = {
    name: "handoff_status",
    title: "Hand-off status",
    description:
      "Lists, per role, the Issues and pull requests whose role label has been reported but not yet delivered, and when each role was last notified.",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: false },
  };

  async function status() {
    const subs = await subscriptions();
    const roles: Record<string, { subscribers: number; pending: Item[]; lastDelivery: number | null }> = {};
    for (const role of ROLES) {
      roles[role] = {
        subscribers: subs.filter((s) => s.role === role).length,
        pending: (await kv.get<Item[]>(["pending", role])).value ?? [],
        lastDelivery: (await kv.get<number>(["last", role])).value ?? null,
      };
    }
    return {
      repo: config.repo,
      roles,
      deliveriesLastHour: (await deliveriesInLastHour()).length,
      log: (await kv.get<string[]>(["log"])).value ?? [],
    };
  }

  function subscribeArgs(params: Record<string, unknown>) {
    const args = (params.arguments ?? {}) as Record<string, unknown>;
    const delivery = (params.delivery ?? {}) as Record<string, unknown>;
    if (params.name !== EVENT_NAME) throw new RpcError(-32602, "unknown event");
    if (!ROLES.includes(args.role as Role) || Object.keys(args).length !== 1) {
      throw new RpcError(-32602, "arguments must be {role}");
    }
    if (delivery.mode !== "webhook" || typeof delivery.url !== "string") {
      throw new RpcError(-32602, "delivery must be a webhook with a url");
    }
    if (!callbackAllowed(delivery.url, config.callbackHosts)) {
      throw new RpcError(-32602, "callback url is not allowed");
    }
    return { role: args.role as Role, args, url: delivery.url, delivery };
  }

  async function rpc(method: string, params: Record<string, unknown>): Promise<unknown> {
    switch (method) {
      case "initialize": {
        const asked = String(params.protocolVersion ?? "");
        const known = ["2025-03-26", "2025-06-18", "2025-11-25"];
        return {
          protocolVersion: known.includes(asked) ? asked : "2025-03-26",
          capabilities: { tools: { listChanged: false }, events: {} },
          serverInfo: { name: "openut-handoff-events", title: "OpenUT hand-off events", version: "1.0.0" },
          instructions:
            `Subscribe to ${EVENT_NAME} with {"role": "<role>"} to be told when work is handed to that role in ${config.repo}.`,
        };
      }
      case "server/discover":
        return {
          protocolVersion: "2026-07-28",
          capabilities: { tools: { listChanged: false }, events: {} },
          serverInfo: { name: "openut-handoff-events", title: "OpenUT hand-off events", version: "1.0.0" },
        };
      case "ping":
        return {};
      case "tools/list":
        return { tools: [statusTool] };
      case "tools/call": {
        if (params.name !== statusTool.name) throw new RpcError(-32602, "unknown tool");
        const data = await status();
        return { content: [{ type: "text", text: JSON.stringify(data) }], structuredContent: data };
      }
      case "events/list":
        return { events: [eventDefinition] };
      case "events/subscribe": {
        const { role, args, url, delivery } = subscribeArgs(params);
        const secret = String(delivery.secret ?? "");
        if (!secretBytes(secret)) throw new RpcError(-32602, "invalid secret");
        const id = await subscriptionId(url, EVENT_NAME, args);
        const existing = (await kv.get<Subscription>(["sub", id])).value;
        if (!existing && (await subscriptions()).length >= config.maxSubscriptions) {
          throw new RpcError(-32000, "too many subscriptions");
        }
        let expiresAt: number | null = deps.now() + config.defaultTtlMs;
        if (params.ttlMs === null) expiresAt = null;
        else if (typeof params.ttlMs === "number" && params.ttlMs > 0) {
          expiresAt = deps.now() + Math.max(config.minTtlMs, Math.min(params.ttlMs, config.defaultTtlMs));
        }
        const sub: Subscription = {
          id,
          role,
          url,
          secret,
          createdAt: existing?.createdAt ?? deps.now(),
          expiresAt,
        };
        if (!existing || existing.secret !== secret) await verifyCallback(sub);
        await kv.set(["sub", id], sub);
        await note(`${role}: ${existing ? "refreshed" : "subscribed"} ${id.slice(0, 8)}`);
        return {
          id,
          refreshBefore: expiresAt === null ? null : new Date(expiresAt).toISOString(),
          cursor: null,
          truncated: false,
        };
      }
      case "events/unsubscribe": {
        const { role, args, url } = subscribeArgs(params);
        const id = await subscriptionId(url, EVENT_NAME, args);
        await kv.delete(["sub", id]);
        await note(`${role}: unsubscribed ${id.slice(0, 8)}`);
        return {};
      }
      default:
        throw new RpcError(-32601, `method not found: ${method}`);
    }
  }

  async function answer(message: Record<string, unknown>) {
    const id = message.id;
    if (typeof message.method !== "string") {
      return { jsonrpc: "2.0", id: id ?? null, error: { code: -32600, message: "invalid request" } };
    }
    if (id === undefined || id === null) return null; // a notification
    try {
      const result = await rpc(message.method, (message.params ?? {}) as Record<string, unknown>);
      return { jsonrpc: "2.0", id, result };
    } catch (e) {
      if (e instanceof RpcError) {
        return { jsonrpc: "2.0", id, error: { code: e.code, message: e.message, data: e.data } };
      }
      console.error(e);
      return { jsonrpc: "2.0", id, error: { code: -32603, message: "internal error" } };
    }
  }

  const json = (data: unknown, status = 200) =>
    new Response(JSON.stringify(data), { status, headers: { "content-type": "application/json" } });

  // ---- label reports from GitHub Actions ------------------------------------

  async function notify(req: Request): Promise<Response> {
    const token = (req.headers.get("authorization") ?? "").replace(/^Bearer\s+/i, "");
    if (!token || !(await verifyActionsToken(token))) return json({ error: "unauthorized" }, 401);
    let body: Record<string, unknown>;
    try {
      body = await req.json();
    } catch {
      return json({ error: "invalid json" }, 400);
    }
    const role = String(body.role ?? "").replace(/^role:/, "") as Role;
    const number = Number(body.number);
    if (!ROLES.includes(role) || !Number.isInteger(number) || number <= 0) {
      return json({ error: "role and number are required" }, 400);
    }
    const kind = body.kind === "pull_request" ? "pull_request" : "issue";
    const item: Item = {
      number,
      kind,
      title: String(body.title ?? "").slice(0, 200),
      url: `https://github.com/${config.repo}/${kind === "issue" ? "issues" : "pull"}/${number}`,
      at: new Date(deps.now()).toISOString(),
    };
    for (let attempt = 0; attempt < 5; attempt++) {
      const pending = await kv.get<Item[]>(["pending", role]);
      const items = [...(pending.value ?? []).filter((i) => i.number !== number), item].slice(-50);
      if ((await kv.atomic().check(pending).set(["pending", role], items).commit()).ok) break;
    }
    const outcome = await flush(role);
    await note(`${role}: #${number} reported (${outcome})`);
    return json({ ok: true, outcome });
  }

  async function handle(req: Request): Promise<Response> {
    const { pathname } = new URL(req.url);
    if (pathname === "/mcp") {
      if (req.method !== "POST") return new Response(null, { status: 405, headers: { allow: "POST" } });
      let message: unknown;
      try {
        message = await req.json();
      } catch {
        return json({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "parse error" } }, 400);
      }
      if (Array.isArray(message)) {
        const replies = (await Promise.all(message.map((m) => answer(m)))).filter((r) => r !== null);
        return replies.length ? json(replies) : new Response(null, { status: 202 });
      }
      const reply = await answer(message as Record<string, unknown>);
      return reply ? json(reply) : new Response(null, { status: 202 });
    }
    if (pathname === "/notify" && req.method === "POST") return await notify(req);
    if (pathname === "/status" && req.method === "GET") return json(await status());
    if (pathname === "/" && req.method === "GET") {
      return new Response(
        "OpenUT hand-off events (MCP endpoint: /mcp). https://github.com/Rytaryu/OpenUT/tree/main/tools/handoff-events\n",
        { headers: { "content-type": "text/plain; charset=utf-8" } },
      );
    }
    return new Response("not found\n", { status: 404 });
  }

  return { handle, flush, flushAll, status };
}
