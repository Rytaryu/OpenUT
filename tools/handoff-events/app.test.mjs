import assert from 'node:assert/strict';
import test from 'node:test';
import { canonicalJson, createApp, DEFAULT_CONFIG, EVENT_NAME, sign, subscriptionId } from './src/app.mjs';

const CALLBACK = 'https://connectors.api.openai.com/hooks/abc';
const SECRET = `whsec_${btoa('0123456789abcdef0123456789abcdef')}`;

const b64url = (bytes) => Buffer.from(bytes).toString('base64url');
const text = (s) => new TextEncoder().encode(s);

function memoryStore() {
  const data = new Map();
  return {
    data,
    get: async (key) => structuredClone(data.get(key)),
    put: async (key, value) => void data.set(key, structuredClone(value)),
    delete: async (key) => data.delete(key),
    list: async ({ prefix }) =>
      new Map([...data].filter(([k]) => k.startsWith(prefix)).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, v]) => [k, structuredClone(v)])),
  };
}

async function harness(overrides = {}) {
  const keys = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const jwk = await crypto.subtle.exportKey('jwk', keys.publicKey);
  const state = { now: Date.parse('2026-12-02T04:00:00Z'), calls: [], bodies: [], status: 200, echo: true, alarms: [] };
  const fakeFetch = async (input, init) => {
    const req = new Request(input, init);
    if (req.url.endsWith('/.well-known/jwks')) return Response.json({ keys: [{ ...jwk, kid: 'k1' }] });
    const body = await req.text();
    state.calls.push(req);
    state.bodies.push(body);
    const parsed = JSON.parse(body);
    if (parsed.type === 'verification') {
      return Response.json({ challenge: state.echo ? parsed.challenge : 'wrong' }, { status: state.status });
    }
    return new Response(null, { status: state.status });
  };
  const config = { ...DEFAULT_CONFIG, ...overrides };
  const store = memoryStore();
  const app = createApp({
    store,
    fetch: fakeFetch,
    now: () => state.now,
    schedule: async (at) => void state.alarms.push(at),
    sleep: async () => {},
    config,
  });
  const token = async (claims = {}) => {
    const header = b64url(text(JSON.stringify({ alg: 'RS256', kid: 'k1', typ: 'JWT' })));
    const payload = b64url(
      text(
        JSON.stringify({
          iss: config.oidcIssuer,
          aud: config.audience,
          exp: state.now / 1000 + 300,
          repository: config.repo,
          job_workflow_ref: `${config.repo}/.github/workflows/handoff-events.yml@refs/heads/main`,
          ...claims,
        }),
      ),
    );
    const sig = await crypto.subtle.sign('RSASSA-PKCS1-v1_5', keys.privateKey, text(`${header}.${payload}`));
    return `${header}.${payload}.${b64url(new Uint8Array(sig))}`;
  };
  const rpc = async (method, params = {}) => {
    const res = await app.handle(
      new Request('https://x.example/mcp', { method: 'POST', body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }) }),
    );
    return res.json();
  };
  const subscribe = (role = 'impl', extra = {}) =>
    rpc('events/subscribe', {
      name: EVENT_NAME,
      arguments: { role },
      delivery: { mode: 'webhook', url: CALLBACK, secret: SECRET },
      ...extra,
    });
  const notify = (body, bearer) =>
    app.handle(
      new Request('https://x.example/notify', {
        method: 'POST',
        headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
        body: JSON.stringify(body),
      }),
    );
  const report = async (role, number) => (await (await notify({ role, number, kind: 'issue' }, await token())).json()).outcome;
  return { app, store, state, token, rpc, subscribe, notify, report, config };
}

test('canonical JSON sorts keys', () => {
  assert.equal(canonicalJson({ b: 1, a: [2, { d: 1, c: 2 }] }), '{"a":[2,{"c":2,"d":1}],"b":1}');
});

test('initialize and events/list advertise the event; notifications get no reply', async () => {
  const h = await harness();
  const init = await h.rpc('initialize', { protocolVersion: '2025-03-26' });
  assert.deepEqual(init.result.capabilities.events, {});
  const list = await h.rpc('events/list');
  assert.equal(list.result.events[0].name, EVENT_NAME);
  assert.deepEqual(list.result.events[0].delivery, ['webhook']);
  assert.equal((await h.rpc('tools/list')).result.tools[0].name, 'handoff_status');
  const res = await h.app.handle(
    new Request('https://x.example/mcp', { method: 'POST', body: JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) }),
  );
  assert.equal(res.status, 202);
  assert.equal((await h.rpc('nope')).error.code, -32601);
});

test('subscribe verifies the callback with a signed challenge and is idempotent', async () => {
  const h = await harness();
  const first = await h.subscribe();
  assert.equal(first.result.id, await subscriptionId(CALLBACK, EVENT_NAME, { role: 'impl' }));
  assert.equal(first.result.cursor, null);
  assert.ok(Date.parse(first.result.refreshBefore) > h.state.now);
  assert.equal(h.state.calls.length, 1);
  const req = h.state.calls[0];
  const id = req.headers.get('webhook-id');
  const ts = Number(req.headers.get('webhook-timestamp'));
  assert.equal(req.headers.get('webhook-signature'), await sign(SECRET, id, ts, h.state.bodies[0]));
  assert.equal(req.headers.get('x-mcp-subscription-id'), first.result.id);
  assert.equal(JSON.parse(h.state.bodies[0]).type, 'verification');

  const again = await h.subscribe();
  assert.equal(again.result.id, first.result.id);
  assert.equal(h.state.calls.length, 1, 'a refresh with the same secret is not verified again');
  assert.equal((await h.subscribe('impl', { ttlMs: null })).result.refreshBefore, null);
});

test('subscribe refuses bad input and a failed challenge', async () => {
  const h = await harness();
  const bad = async (params) =>
    (
      await h.rpc('events/subscribe', {
        name: EVENT_NAME,
        arguments: { role: 'impl' },
        delivery: { mode: 'webhook', url: CALLBACK, secret: SECRET },
        ...params,
      })
    ).error?.code;
  assert.equal(await bad({ name: 'other' }), -32602);
  assert.equal(await bad({ arguments: { role: 'nobody' } }), -32602);
  assert.equal(await bad({ delivery: { mode: 'webhook', url: 'https://evil.example/x', secret: SECRET } }), -32602);
  assert.equal(await bad({ delivery: { mode: 'webhook', url: 'https://openai.com.evil.example/x', secret: SECRET } }), -32602);
  assert.equal(await bad({ delivery: { mode: 'webhook', url: 'http://connectors.api.openai.com/x', secret: SECRET } }), -32602);
  assert.equal(await bad({ delivery: { mode: 'webhook', url: CALLBACK, secret: 'whsec_c2hvcnQ=' } }), -32602);
  h.state.echo = false;
  const failed = await h.subscribe();
  assert.equal(failed.error.code, -32015);
  assert.equal(failed.error.data.reason, 'challenge_failed');
  assert.equal((await h.app.status()).roles.impl.subscribers, 0);
});

test('a label report needs a token from a main-branch workflow of the repository', async () => {
  const h = await harness();
  const body = { role: 'role:impl', number: 245, kind: 'issue', title: 't' };
  assert.equal((await h.notify(body)).status, 401);
  assert.equal((await h.notify(body, 'a.b.c')).status, 401);
  assert.equal((await h.notify(body, await h.token({ repository: 'someone/else' }))).status, 401);
  assert.equal((await h.notify(body, await h.token({ aud: 'other' }))).status, 401);
  assert.equal((await h.notify(body, await h.token({ exp: h.state.now / 1000 - 600 }))).status, 401);
  assert.equal(
    (await h.notify(body, await h.token({ job_workflow_ref: 'Rytaryu/OpenUT/.github/workflows/handoff-events.yml@refs/heads/feature' }))).status,
    401,
  );
  assert.equal(
    (await h.notify(body, await h.token({ job_workflow_ref: 'Rytaryu/OpenUT/.github/workflows/ci.yml@refs/heads/main' }))).status,
    401,
  );
  const forged = (await h.token()).split('.');
  forged[1] = b64url(text(JSON.stringify({ repository: h.config.repo })));
  assert.equal((await h.notify(body, forged.join('.'))).status, 401);
  assert.equal((await h.notify({ role: 'nobody', number: 1 }, await h.token())).status, 400);
  assert.deepEqual((await h.app.status()).roles.impl.pending, []);
});

test('reports are delivered once per cool-down and waiting ones are combined', async () => {
  const h = await harness();
  await h.subscribe('impl');
  h.state.calls.length = 0;
  h.state.bodies.length = 0;

  const first = await h.notify({ role: 'role:impl', number: 245, kind: 'issue', title: 'first' }, await h.token());
  assert.equal((await first.json()).outcome, 'delivered');
  assert.equal(h.state.calls.length, 1);
  const event = JSON.parse(h.state.bodies[0]);
  assert.equal(event.name, EVENT_NAME);
  assert.equal(event.cursor, null);
  assert.deepEqual(event.data.items.map((i) => i.number), [245]);
  assert.equal(event.data.items[0].url, 'https://github.com/Rytaryu/OpenUT/issues/245');
  assert.equal(h.state.calls[0].headers.get('webhook-id'), event.eventId);

  // Another role's report does not reach this subscriber, and waits for one.
  assert.equal(await h.report('review', 252), 'no-subscriber');
  assert.equal(h.state.calls.length, 1);

  h.state.now += 60_000;
  h.state.alarms.length = 0;
  for (const number of [246, 247, 246]) assert.equal(await h.report('impl', number), 'cooldown');
  assert.equal(h.state.calls.length, 1);
  assert.equal(h.state.alarms.at(-1), h.state.now - 60_000 + h.config.cooldownMs, 'the timer is set to the end of the cool-down');

  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 2);
  assert.deepEqual(JSON.parse(h.state.bodies[1]).data.items.map((i) => i.number), [247, 246]);
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 2, 'nothing is waiting any more');
  assert.equal(await h.app.nextFlushAt(), null, 'a report without a subscriber sets no timer');
});

test('what waited for a subscriber is sent after somebody subscribes', async () => {
  const h = await harness();
  assert.equal(await h.report('review', 253), 'no-subscriber');
  assert.deepEqual(h.state.alarms, []);
  await h.subscribe('review');
  assert.equal(h.state.alarms.length, 1);
  h.state.now = h.state.alarms[0];
  await h.app.flushAll();
  assert.deepEqual(JSON.parse(h.state.bodies.at(-1)).data.items.map((i) => i.number), [253]);
});

test('a failed delivery keeps the report, and the timer sends it later', async () => {
  const h = await harness();
  await h.subscribe('review');
  h.state.calls.length = 0;
  h.state.status = 503;
  assert.equal(await h.report('review', 253), 'failed');
  assert.equal(h.state.calls.length, 3, 'three attempts');
  assert.equal(h.state.alarms.at(-1), h.state.now + h.config.retryMs);
  h.state.status = 200;
  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 4);
  assert.deepEqual((await h.app.status()).roles.review.pending, []);

  h.state.now += h.config.cooldownMs;
  h.state.status = 410;
  assert.equal(await h.report('review', 254), 'failed');
  assert.equal((await h.app.status()).roles.review.subscribers, 0, 'a callback that is gone is forgotten');
});

test('unsubscribe, expiry and the hourly limit stop deliveries', async () => {
  const h = await harness({ cooldownMs: 0, maxDeliveriesPerHour: 2 });
  const sub = await h.subscribe('impl', { ttlMs: 2 * 3600_000 });
  assert.equal(Date.parse(sub.result.refreshBefore), h.state.now + 2 * 3600_000);
  const start = h.state.now;
  assert.equal(await h.report('impl', 1), 'delivered');
  h.state.now += 1000;
  assert.equal(await h.report('impl', 2), 'delivered');
  assert.equal(await h.report('impl', 3), 'hourly-limit');
  assert.equal(h.state.alarms.at(-1), start + 3600_000, 'the timer waits for the oldest delivery to leave the hour');
  h.state.now = start + 3600_000 + 1;
  assert.equal(await h.report('impl', 4), 'delivered');

  h.state.now = start + 2 * 3600_000; // the two hours that were granted are over
  assert.equal(await h.report('impl', 5), 'no-subscriber');

  await h.subscribe('impl');
  await h.rpc('events/unsubscribe', { name: EVENT_NAME, arguments: { role: 'impl' }, delivery: { mode: 'webhook', url: CALLBACK } });
  assert.equal(await h.report('impl', 6), 'no-subscriber');
});

test('the number of subscriptions is limited', async () => {
  const h = await harness({ maxSubscriptions: 2 });
  const at = (n) => ({ delivery: { mode: 'webhook', url: `${CALLBACK}${n}`, secret: SECRET } });
  assert.ok((await h.subscribe('impl', at(1))).result);
  assert.ok((await h.subscribe('impl', at(2))).result);
  assert.equal((await h.subscribe('impl', at(3))).error.code, -32000);
  assert.ok((await h.subscribe('impl', at(1))).result, 'a refresh is still accepted');
});

test('the 2026-07-28 revision: server/discover, complete results, and its own errors', async () => {
  const h = await harness();
  const post = async (method, params = {}, headers = {}) => {
    const res = await h.app.handle(
      new Request('https://events.example/mcp', {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...headers },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
      }),
    );
    return { status: res.status, body: await res.json() };
  };
  const meta = (version = '2026-07-28') => ({ _meta: { 'io.modelcontextprotocol/protocolVersion': version } });
  const modern = { 'mcp-protocol-version': '2026-07-28' };

  // ChatGPT opens with server/discover and no handshake.
  const found = await post('server/discover', meta(), { ...modern, 'mcp-method': 'server/discover' });
  assert.equal(found.status, 200);
  assert.equal(found.body.result.resultType, 'complete');
  assert.deepEqual(found.body.result.supportedVersions, ['2026-07-28', '2025-11-25', '2025-06-18', '2025-03-26']);
  assert.deepEqual(found.body.result.capabilities.events, {});
  assert.equal(found.body.result._meta['io.modelcontextprotocol/serverInfo'].name, 'openut-handoff-events');
  assert.equal(found.body.result.cacheScope, 'public');
  assert.ok(found.body.result.ttlMs > 0);

  const tools = await post('tools/list', meta(), modern);
  assert.equal(tools.body.result.resultType, 'complete');
  assert.equal(tools.body.result.tools[0].name, 'handoff_status');
  const events = await post('events/list', meta(), modern);
  assert.equal(events.body.result.resultType, 'complete');
  assert.equal(events.body.result.events[0].name, EVENT_NAME);

  // A legacy call gets no resultType.
  const legacy = await post('tools/list');
  assert.equal(legacy.body.result.resultType, undefined);

  const unknown = await post('resources/list', meta(), modern);
  assert.equal(unknown.status, 404);
  assert.equal(unknown.body.error.code, -32601);
  const old = await post('tools/list', meta('1900-01-01'), { 'mcp-protocol-version': '1900-01-01' });
  assert.equal(old.status, 400);
  assert.equal(old.body.error.code, -32022);
  assert.deepEqual(old.body.error.data, { supported: found.body.result.supportedVersions, requested: '1900-01-01' });
  const mismatch = await post('tools/list', meta(), { 'mcp-protocol-version': '2025-11-25' });
  assert.equal(mismatch.status, 400);
  assert.equal(mismatch.body.error.code, -32020);
  const wrongMethod = await post('tools/list', meta(), { ...modern, 'mcp-method': 'tools/call' });
  assert.equal(wrongMethod.status, 400);
  assert.equal(wrongMethod.body.error.code, -32020);

  // What clients asked is visible in the status, without arguments.
  const seen = (await h.app.status()).mcp;
  assert.match(seen.at(-1), /server\/discover\(2026-07-28\) -> 200 ok$/);
});
