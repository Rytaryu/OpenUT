import { assert, assertEquals } from "jsr:@std/assert@1";
import { canonicalJson, createApp, DEFAULT_CONFIG, EVENT_NAME, sign, subscriptionId } from "./app.ts";

const CALLBACK = "https://connectors.api.openai.com/hooks/abc";
const SECRET = "whsec_" + btoa("0123456789abcdef0123456789abcdef");

const b64url = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const text = (s: string) => new TextEncoder().encode(s);

async function harness(overrides: Partial<typeof DEFAULT_CONFIG> = {}) {
  const kv = await Deno.openKv(":memory:");
  const keys = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );
  const jwk = await crypto.subtle.exportKey("jwk", keys.publicKey);
  const state = {
    now: Date.parse("2026-12-02T04:00:00Z"),
    calls: [] as Request[],
    bodies: [] as string[],
    status: 200,
    echo: true,
  };
  const fakeFetch = async (input: string | URL | Request, init?: RequestInit) => {
    const req = new Request(input, init);
    if (req.url.endsWith("/.well-known/jwks")) {
      return Response.json({ keys: [{ ...jwk, kid: "k1" }] });
    }
    const body = await req.text();
    state.calls.push(req);
    state.bodies.push(body);
    const parsed = JSON.parse(body);
    if (parsed.type === "verification") {
      return Response.json({ challenge: state.echo ? parsed.challenge : "wrong" }, { status: state.status });
    }
    return new Response(null, { status: state.status });
  };
  const config = { ...DEFAULT_CONFIG, ...overrides };
  const app = createApp({ kv, fetch: fakeFetch as typeof fetch, now: () => state.now, config });

  const token = async (claims: Record<string, unknown> = {}) => {
    const header = b64url(text(JSON.stringify({ alg: "RS256", kid: "k1", typ: "JWT" })));
    const payload = b64url(text(JSON.stringify({
      iss: config.oidcIssuer,
      aud: config.audience,
      exp: state.now / 1000 + 300,
      repository: config.repo,
      job_workflow_ref: `${config.repo}/.github/workflows/handoff-events.yml@refs/heads/main`,
      ...claims,
    })));
    const sig = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", keys.privateKey, text(`${header}.${payload}`));
    return `${header}.${payload}.${b64url(new Uint8Array(sig))}`;
  };
  const rpc = async (method: string, params: unknown = {}) => {
    const res = await app.handle(
      new Request("https://x.example/mcp", {
        method: "POST",
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
      }),
    );
    return await res.json();
  };
  const subscribe = (role = "impl", extra: Record<string, unknown> = {}) =>
    rpc("events/subscribe", {
      name: EVENT_NAME,
      arguments: { role },
      delivery: { mode: "webhook", url: CALLBACK, secret: SECRET },
      ...extra,
    });
  const notify = async (body: unknown, bearer?: string) =>
    await app.handle(
      new Request("https://x.example/notify", {
        method: "POST",
        headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
        body: JSON.stringify(body),
      }),
    );
  return { kv, app, state, token, rpc, subscribe, notify, config };
}

Deno.test("canonical JSON sorts keys", () => {
  assertEquals(canonicalJson({ b: 1, a: [2, { d: 1, c: 2 }] }), '{"a":[2,{"c":2,"d":1}],"b":1}');
});

Deno.test("initialize and events/list advertise the event", async () => {
  const h = await harness();
  const init = await h.rpc("initialize", { protocolVersion: "2025-03-26" });
  assertEquals(init.result.capabilities.events, {});
  const list = await h.rpc("events/list");
  assertEquals(list.result.events[0].name, EVENT_NAME);
  assertEquals(list.result.events[0].delivery, ["webhook"]);
  h.kv.close();
});

Deno.test("subscribe verifies the callback with a signed challenge and is idempotent", async () => {
  const h = await harness();
  const first = await h.subscribe();
  assertEquals(first.result.id, await subscriptionId(CALLBACK, EVENT_NAME, { role: "impl" }));
  assertEquals(first.result.cursor, null);
  assert(Date.parse(first.result.refreshBefore) > h.state.now);
  assertEquals(h.state.calls.length, 1);
  const req = h.state.calls[0];
  const id = req.headers.get("webhook-id")!;
  const ts = Number(req.headers.get("webhook-timestamp"));
  assertEquals(req.headers.get("webhook-signature"), await sign(SECRET, id, ts, h.state.bodies[0]));
  assertEquals(req.headers.get("x-mcp-subscription-id"), first.result.id);
  assertEquals(JSON.parse(h.state.bodies[0]).type, "verification");

  const again = await h.subscribe();
  assertEquals(again.result.id, first.result.id);
  assertEquals(h.state.calls.length, 1, "a refresh with the same secret is not verified again");
  h.kv.close();
});

Deno.test("subscribe refuses bad input and a failed challenge", async () => {
  const h = await harness();
  const bad = async (params: Record<string, unknown>) =>
    (await h.rpc("events/subscribe", {
      name: EVENT_NAME,
      arguments: { role: "impl" },
      delivery: { mode: "webhook", url: CALLBACK, secret: SECRET },
      ...params,
    })).error?.code;
  assertEquals(await bad({ name: "other" }), -32602);
  assertEquals(await bad({ arguments: { role: "nobody" } }), -32602);
  assertEquals(
    await bad({ delivery: { mode: "webhook", url: "https://evil.example/x", secret: SECRET } }),
    -32602,
  );
  assertEquals(
    await bad({ delivery: { mode: "webhook", url: "http://connectors.api.openai.com/x", secret: SECRET } }),
    -32602,
  );
  assertEquals(await bad({ delivery: { mode: "webhook", url: CALLBACK, secret: "whsec_c2hvcnQ=" } }), -32602);
  h.state.echo = false;
  const failed = await h.subscribe();
  assertEquals(failed.error.code, -32015);
  assertEquals(failed.error.data.reason, "challenge_failed");
  assertEquals((await h.app.status()).roles.impl.subscribers, 0);
  h.kv.close();
});

Deno.test("a label report needs a token from a main-branch workflow of the repository", async () => {
  const h = await harness();
  const body = { role: "role:impl", number: 245, kind: "issue", title: "t" };
  assertEquals((await h.notify(body)).status, 401);
  assertEquals((await h.notify(body, "a.b.c")).status, 401);
  assertEquals((await h.notify(body, await h.token({ repository: "someone/else" }))).status, 401);
  assertEquals((await h.notify(body, await h.token({ aud: "other" }))).status, 401);
  assertEquals((await h.notify(body, await h.token({ exp: h.state.now / 1000 - 600 }))).status, 401);
  assertEquals(
    (await h.notify(
      body,
      await h.token({
        job_workflow_ref: "Rytaryu/OpenUT/.github/workflows/handoff-events.yml@refs/heads/feature",
      }),
    )).status,
    401,
  );
  const forged = (await h.token()).split(".");
  forged[1] = b64url(text(JSON.stringify({ repository: h.config.repo })));
  assertEquals((await h.notify(body, forged.join("."))).status, 401);
  assertEquals((await h.notify({ role: "nobody", number: 1 }, await h.token())).status, 400);
  h.kv.close();
});

Deno.test("reports are delivered once per cool-down and waiting ones are combined", async () => {
  const h = await harness();
  await h.subscribe("impl");
  h.state.calls.length = 0;
  h.state.bodies.length = 0;

  const first = await h.notify(
    { role: "role:impl", number: 245, kind: "issue", title: "first" },
    await h.token(),
  );
  assertEquals((await first.json()).outcome, "delivered");
  assertEquals(h.state.calls.length, 1);
  const event = JSON.parse(h.state.bodies[0]);
  assertEquals(event.name, EVENT_NAME);
  assertEquals(event.cursor, null);
  assertEquals(event.data.items.map((i: { number: number }) => i.number), [245]);
  assertEquals(event.data.items[0].url, "https://github.com/Rytaryu/OpenUT/issues/245");
  assertEquals(h.state.calls[0].headers.get("webhook-id"), event.eventId);

  // Another role's report does not reach this subscriber.
  await h.notify({ role: "role:review", number: 252, kind: "pull_request" }, await h.token());
  assertEquals(h.state.calls.length, 1);

  h.state.now += 60_000;
  for (const number of [246, 247, 246]) {
    const res = await h.notify({ role: "impl", number, kind: "issue" }, await h.token());
    assertEquals((await res.json()).outcome, "cooldown");
  }
  assertEquals(h.state.calls.length, 1);
  h.state.now += 5 * 60_000;
  await h.app.flushAll();
  assertEquals(h.state.calls.length, 2);
  assertEquals(JSON.parse(h.state.bodies[1]).data.items.map((i: { number: number }) => i.number), [247, 246]);
  await h.app.flushAll();
  assertEquals(h.state.calls.length, 2, "nothing is waiting any more");
  h.kv.close();
});

Deno.test("a failed delivery keeps the report, and a later flush sends it", async () => {
  const h = await harness();
  await h.subscribe("review");
  h.state.calls.length = 0;
  h.state.status = 503;
  const res = await h.notify({ role: "review", number: 253, kind: "pull_request" }, await h.token());
  assertEquals((await res.json()).outcome, "failed");
  assertEquals(h.state.calls.length, 3, "three attempts");
  h.state.status = 200;
  await h.app.flushAll();
  assertEquals(h.state.calls.length, 4);
  assertEquals((await h.app.status()).roles.review.pending, []);
  h.kv.close();
});

Deno.test("unsubscribe, expiry and the hourly limit stop deliveries", async () => {
  const h = await harness({ cooldownMs: 0, maxDeliveriesPerHour: 2 });
  const sub = await h.subscribe("impl", { ttlMs: 2 * 3600_000 });
  assertEquals(Date.parse(sub.result.refreshBefore), h.state.now + 2 * 3600_000);
  h.state.calls.length = 0;
  const report = async (number: number) =>
    (await (await h.notify({ role: "impl", number, kind: "issue" }, await h.token())).json()).outcome;
  assertEquals(await report(1), "delivered");
  assertEquals(await report(2), "delivered");
  assertEquals(await report(3), "hourly-limit");
  h.state.now += 3600_000 + 1;
  assertEquals(await report(4), "delivered");

  h.state.now += 3600_000; // past the two hours that were granted
  assertEquals(await report(5), "no-subscriber");

  await h.subscribe("impl");
  await h.rpc("events/unsubscribe", {
    name: EVENT_NAME,
    arguments: { role: "impl" },
    delivery: { mode: "webhook", url: CALLBACK },
  });
  assertEquals(await report(6), "no-subscriber");
  h.kv.close();
});
