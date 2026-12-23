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
  // statusFor(url, body) overrides status for one callback or kind of message;
  // while hold is set, an event (not a challenge) waits for it, as a slow
  // callback would.
  const state = {
    now: Date.parse('2026-12-02T04:00:00Z'),
    calls: [],
    bodies: [],
    status: 200,
    statusFor: null,
    hold: null,
    challengeBarrier: null,
    echo: true,
    alarms: [],
  };
  const fakeFetch = async (input, init) => {
    const req = new Request(input, init);
    if (req.url.endsWith('/.well-known/jwks')) return Response.json({ keys: [{ ...jwk, kid: 'k1' }] });
    const body = await req.text();
    state.calls.push(req);
    state.bodies.push(body);
    const parsed = JSON.parse(body);
    const status = state.statusFor?.(req.url, parsed) ?? state.status;
    if (parsed.type === 'verification') {
      if (state.challengeBarrier) await state.challengeBarrier();
      return Response.json({ challenge: state.echo ? parsed.challenge : 'wrong' }, { status });
    }
    if (state.hold) await state.hold;
    return new Response(null, { status });
  };
  const config = { ...DEFAULT_CONFIG, ...overrides };
  const store = memoryStore();
  const deps = {
    store,
    fetch: fakeFetch,
    now: () => state.now,
    schedule: async (at) => void state.alarms.push(at),
    sleep: async () => {},
    config,
  };
  const app = createApp(deps);
  // A new instance on the same storage, as after a restart of the Durable Object.
  const restart = () => createApp(deps);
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
  // Opens a role to a new subscription, as the open workflow does (D-115).
  const openWorkflowRef = `${config.repo}/.github/workflows/${config.openWorkflow}@refs/heads/main`;
  const open = async (role, claims = {}) =>
    app.handle(
      new Request('https://x.example/open', {
        method: 'POST',
        headers: { authorization: `Bearer ${await token({ job_workflow_ref: openWorkflowRef, event_name: 'workflow_dispatch', ...claims })}` },
        body: JSON.stringify({ role }),
      }),
    );
  // events/subscribe as it comes; subscribe() opens the role first.
  const subscribeClosed = (role = 'impl', extra = {}) =>
    rpc('events/subscribe', {
      name: EVENT_NAME,
      arguments: { role },
      delivery: { mode: 'webhook', url: CALLBACK, secret: SECRET },
      ...extra,
    });
  const subscribe = async (role = 'impl', extra = {}) => {
    assert.equal((await open(role)).status, 200);
    return subscribeClosed(role, extra);
  };
  const notify = (body, bearer) =>
    app.handle(
      new Request('https://x.example/notify', {
        method: 'POST',
        headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
        body: JSON.stringify(body),
      }),
    );
  const report = async (role, number) => (await (await notify({ role, number, kind: 'issue' }, await token())).json()).outcome;
  // Events (not challenges) sent so far, optionally to one callback.
  const events = (url) =>
    state.calls
      .map((req, n) => ({ url: req.url, id: req.headers.get('webhook-id'), body: JSON.parse(state.bodies[n]) }))
      .filter((e) => e.body.type !== 'verification' && (!url || e.url === url));
  // Holds the next events until release() is called.
  const hold = () => {
    let release;
    state.hold = new Promise((r) => {
      release = () => {
        state.hold = null;
        r();
      };
    });
    return release;
  };
  // Holds challenge replies until count callbacks have reached verification.
  const holdChallenges = (count) => {
    let release;
    const ready = new Promise((r) => {
      release = r;
    });
    state.challengeBarrier = () => {
      if (--count === 0) {
        state.challengeBarrier = null;
        release();
      }
      return ready;
    };
  };
  // Lets the pending promises (and Web Crypto) run until cond() holds, for up to 10 s.
  const until = async (cond) => {
    const end = Date.now() + 10_000;
    while (!cond() && Date.now() < end) await new Promise((r) => setTimeout(r, 2));
    assert.ok(cond(), 'the condition was not reached');
  };
  return { app, store, state, token, rpc, open, subscribe, subscribeClosed, notify, report, events, hold, holdChallenges, until, config, restart };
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
  assert.equal(h.config.cooldownMs, 10 * 60_000, 'the default cool-down is ten minutes');
  await h.subscribe('impl');
  h.state.calls.length = 0;
  h.state.bodies.length = 0;
  const start = h.state.now;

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

  h.state.now = start + 10 * 60_000 - 1;
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 1, 'one millisecond before ten minutes is still in the cool-down');
  h.state.now++;
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 2, 'the combined event is sent at exactly ten minutes');
  assert.deepEqual(JSON.parse(h.state.bodies[1]).data.items.map((i) => i.number), [247, 246]);
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 2, 'nothing is waiting any more');
  assert.equal(await h.app.nextFlushAt(), null, 'a report without a subscriber sets no timer');
});

test('each role has its own ten-minute cool-down from its first immediate delivery', async () => {
  const h = await harness();
  await h.subscribe('impl');
  await h.subscribe('review');
  const start = h.state.now;
  assert.equal(await h.report('impl', 1), 'delivered');
  h.state.now = start + 60_000;
  assert.equal(await h.report('review', 2), 'delivered', 'impl does not delay the first review delivery');
  assert.equal(await h.report('impl', 3), 'cooldown');
  assert.equal(await h.report('review', 4), 'cooldown');

  h.state.now = start + 10 * 60_000;
  await h.app.flushAll();
  assert.deepEqual(h.events().map((e) => [e.body.data.role, e.body.data.items.map((i) => i.number)]), [
    ['impl', [1]], ['review', [2]], ['impl', [3]],
  ]);
  h.state.now = start + 11 * 60_000 - 1;
  await h.app.flushAll();
  assert.equal(h.events().length, 3, 'review waits for its own cool-down');
  h.state.now++;
  await h.app.flushAll();
  assert.equal(h.events().length, 4);
  assert.equal(h.events()[3].body.data.role, 'review');
  assert.deepEqual(h.events()[3].body.data.items.map((i) => i.number), [4]);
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
  h.state.bodies.length = 0;
  h.state.status = 503;
  assert.equal(await h.report('review', 253), 'failed');
  assert.equal(h.state.calls.length, 3, 'three attempts');
  assert.equal(h.state.alarms.at(-1), h.state.now + h.config.retryMs);
  assert.equal((await h.app.status()).deliveriesLastHour, 0, 'a failed delivery does not count');
  h.state.status = 200;
  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 4);
  assert.equal(h.events()[3].id, h.events()[0].id, 'the retry of the same reports keeps the event id');
  assert.deepEqual((await h.app.status()).roles.review.pending, []);
  assert.equal((await h.app.status()).deliveriesLastHour, 1);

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

test('a new subscription is taken only while a writer has opened its role (D-115)', async () => {
  const h = await harness();
  const at = (url, secret = SECRET) => ({ delivery: { mode: 'webhook', url, secret } });
  const refused = async (role, extra) => {
    const res = await h.subscribeClosed(role, extra);
    assert.equal(res.error?.code, -32000);
    assert.equal(res.error.data.reason, 'closed');
  };

  // Closed: refused before the callback is called, and written in the log.
  await refused('impl');
  assert.equal(h.state.calls.length, 0, 'no challenge is sent');
  let status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 0);
  assert.equal(status.roles.impl.openUntil, null);
  assert.match(status.log[0], /impl: refused new subscription \S+ \(closed\)$/);

  // Only the open workflow of the main branch, started by hand, opens a role.
  const tries = { method: 'POST', body: JSON.stringify({ role: 'impl' }) };
  assert.equal((await h.app.handle(new Request('https://x.example/open', tries))).status, 401);
  const label = await h.token({ event_name: 'workflow_dispatch' }); // handoff-events.yml
  assert.equal((await h.app.handle(new Request('https://x.example/open', { ...tries, headers: { authorization: `Bearer ${label}` } }))).status, 401);
  assert.equal((await h.open('impl', { event_name: 'push' })).status, 401);
  assert.equal((await h.open('impl', { event_name: undefined })).status, 401);
  const branch = `${h.config.repo}/.github/workflows/${h.config.openWorkflow}@refs/heads/feature`;
  assert.equal((await h.open('impl', { job_workflow_ref: branch })).status, 401);
  assert.equal((await h.open('impl', { repository: 'someone/else' })).status, 401);
  assert.equal((await h.open('design')).status, 400, 'only impl and review are subscribed');
  // The token of the open workflow reports no label.
  const opener = await h.token({ job_workflow_ref: `${h.config.repo}/.github/workflows/${h.config.openWorkflow}@refs/heads/main`, event_name: 'workflow_dispatch' });
  assert.equal((await h.notify({ role: 'role:impl', number: 1 }, opener)).status, 401);
  assert.equal((await h.app.status()).roles.impl.openUntil, null);

  // Open: one role, for openMs, and only until its first new subscription.
  const opened = await h.open('impl');
  assert.equal(opened.status, 200);
  const until = new Date(h.state.now + h.config.openMs).toISOString();
  assert.equal((await opened.json()).openUntil, until);
  assert.equal((await h.app.status()).roles.impl.openUntil, until);
  await refused('review');
  assert.ok((await h.subscribeClosed('impl')).result);
  status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 1);
  assert.equal(status.roles.impl.openUntil, null, 'the first new subscription closes the role');
  await refused('impl', at(`${CALLBACK}2`));

  // A refresh is taken while closed: the same secret, and a new one (verified again).
  h.state.calls.length = 0;
  assert.ok((await h.subscribeClosed('impl')).result);
  assert.equal(h.state.calls.length, 0);
  const renewed = `whsec_${btoa('fedcba9876543210fedcba9876543210')}`;
  assert.ok((await h.subscribeClosed('impl', at(CALLBACK, renewed))).result);
  assert.equal(h.state.calls.length, 1, 'a new secret is verified with a challenge');
  h.state.echo = false;
  assert.equal((await h.subscribeClosed('impl', at(CALLBACK, SECRET))).error.code, -32015);
  h.state.echo = true;

  // Unsubscribing needs no opening (it names the callback URL).
  await h.rpc('events/unsubscribe', { name: EVENT_NAME, arguments: { role: 'impl' }, delivery: { mode: 'webhook', url: CALLBACK } });
  assert.equal((await h.app.status()).roles.impl.subscribers, 0);
  await refused('impl');

  // The opening ends by itself.
  assert.equal((await h.open('review')).status, 200);
  h.state.now += h.config.openMs;
  await refused('review');
  assert.equal((await h.app.status()).roles.review.openUntil, null);
  // An expired subscription is gone: it comes back only as a new one.
  assert.equal((await h.open('review')).status, 200);
  assert.ok((await h.subscribeClosed('review', { ttlMs: h.config.minTtlMs })).result);
  h.state.now += h.config.minTtlMs;
  await refused('review');

  // events/list offers the roles that can be subscribed.
  const list = await h.rpc('events/list');
  assert.deepEqual(list.result.events[0].inputSchema.properties.role.enum, ['impl', 'review']);
});

test('a role has one subscription; a new one replaces it, and gets what waits', async () => {
  const h = await harness();
  const OLD = `${CALLBACK}old`;
  const NEW = `${CALLBACK}new`;
  const at = (url) => ({ delivery: { mode: 'webhook', url, secret: SECRET } });
  await h.subscribe('impl', at(OLD));
  await h.subscribe('review', at(OLD));
  h.state.status = 503;
  assert.equal(await h.report('impl', 7), 'failed');
  h.state.status = 200;

  await h.subscribe('impl', at(NEW));
  let status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 1);
  assert.equal(status.roles.review.subscribers, 1, 'the other role keeps its subscription');
  assert.match(status.log[0], /impl: subscribed \S+ \(replaces \S+\)$/);
  assert.deepEqual(status.roles.impl.pending.map((i) => [i.number, i.reached]), [[7, 0]]);

  // What waited goes to the new subscription, without waiting for the retry of the old one.
  await h.app.flushAll();
  assert.deepEqual(h.events(NEW).map((e) => e.body.data.items.map((i) => i.number)), [[7]]);
  status = await h.app.status();
  assert.deepEqual(status.roles.impl.pending, []);
  assert.equal(status.roles.impl.retryAt, null);

  // Two new subscriptions at once: both answer the challenge, the first one
  // closes the role, and the other is refused.
  assert.equal((await h.open('review')).status, 200);
  h.state.calls.length = 0;
  h.state.bodies.length = 0;
  h.holdChallenges(2);
  const both = await Promise.all([h.subscribeClosed('review', at(`${CALLBACK}x`)), h.subscribeClosed('review', at(`${CALLBACK}y`))]);
  assert.equal(h.state.calls.length, 2, 'both were open when they came in');
  assert.equal(both.filter((r) => r.result).length, 1);
  assert.equal(both.filter((r) => r.error?.data?.reason === 'closed').length, 1);
  status = await h.app.status();
  assert.equal(status.roles.review.subscribers, 1);
  assert.equal(status.roles.review.openUntil, null);
});

test('the subscriptions written before D-115 are refreshed while closed', async () => {
  // As on the server: written by the earlier version (no rev, no outbox), and nothing opened.
  const h = await harness();
  const id = await subscriptionId(CALLBACK, EVENT_NAME, { role: 'impl' });
  const created = h.state.now - 3600_000;
  h.store.data.set(`sub:${id}`, { id, role: 'impl', url: CALLBACK, secret: SECRET, createdAt: created, expiresAt: h.state.now + 3600_000 });
  const refreshed = await h.subscribeClosed('impl');
  assert.equal(refreshed.result.id, id);
  assert.equal(h.state.calls.length, 0, 'the same secret: no challenge');
  assert.equal((await h.app.status()).roles.impl.subscribers, 1);
  assert.equal(h.store.data.get(`sub:${id}`).createdAt, created);
  assert.equal(await h.report('impl', 1), 'delivered');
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

test('a report that comes in while its role is being sent goes in the next event', async () => {
  const h = await harness();
  await h.subscribe('impl');
  h.state.calls.length = 0;
  h.state.bodies.length = 0;
  const start = h.state.now;

  const release = h.hold();
  const first = h.report('impl', 1);
  await h.until(() => h.state.calls.length === 1);
  // The label path and the timer find the role busy and send nothing.
  assert.equal(await h.report('impl', 2), 'sending');
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 1);
  assert.equal((await h.app.status()).roles.impl.sending, true);
  release();
  assert.equal(await first, 'delivered');

  assert.deepEqual(h.events()[0].body.data.items.map((i) => i.number), [1]);
  const after = await h.app.status();
  assert.equal(after.deliveriesLastHour, 1);
  assert.equal(after.roles.impl.sending, false);
  assert.deepEqual(after.roles.impl.pending.map((i) => i.number), [2]);
  assert.equal(await h.app.nextFlushAt(), start + h.config.cooldownMs, 'the rest waits for the cool-down');

  h.state.now = start + h.config.cooldownMs;
  await h.app.flushAll();
  assert.equal(h.events().length, 2);
  assert.deepEqual(h.events()[1].body.data.items.map((i) => i.number), [2]);
  assert.notEqual(h.events()[1].id, h.events()[0].id);
  assert.equal((await h.app.status()).deliveriesLastHour, 2);
  assert.deepEqual((await h.app.status()).roles.impl.pending, []);
});

test('roles that are sent at the same time share the hourly limit', async () => {
  // Both fit: each delivery is counted.
  const h = await harness();
  await h.subscribe('impl');
  await h.subscribe('review');
  h.state.calls.length = 0;
  h.state.bodies.length = 0;
  let release = h.hold();
  const impl = h.report('impl', 1);
  await h.until(() => h.state.calls.length === 1);
  const review = h.report('review', 2);
  await h.until(() => h.state.calls.length === 2);
  release();
  assert.deepEqual(await Promise.all([impl, review]), ['delivered', 'delivered']);
  assert.equal((await h.app.status()).deliveriesLastHour, 2);

  // One room left: the role that comes second waits, because the first reserved it.
  const g = await harness({ maxDeliveriesPerHour: 1 });
  await g.subscribe('impl');
  await g.subscribe('review');
  g.state.calls.length = 0;
  g.state.bodies.length = 0;
  release = g.hold();
  const first = g.report('impl', 1);
  await g.until(() => g.state.calls.length === 1);
  assert.equal(await g.report('review', 2), 'hourly-limit');
  release();
  assert.equal(await first, 'delivered');
  assert.equal(g.state.calls.length, 1);
  assert.equal((await g.app.status()).deliveriesLastHour, 1);
  assert.equal(await g.app.nextFlushAt(), g.state.now + 3600_000, 'review waits until the delivery leaves the hour');
});

test('a subscriber whose delivery failed gets the reports later, and only it', async () => {
  // Keep this retry-isolation scenario's five-minute ordering explicit.
  const h = await harness({ maxSubscriptionsPerRole: 2, cooldownMs: 5 * 60_000 });
  const A = `${CALLBACK}a`;
  const B = `${CALLBACK}b`;
  const at = (url) => ({ delivery: { mode: 'webhook', url, secret: SECRET } });
  await h.subscribe('impl', at(A));
  await h.subscribe('impl', at(B));
  h.state.calls.length = 0;
  h.state.bodies.length = 0;
  h.state.statusFor = (url) => (url === B ? 503 : 204);
  const start = h.state.now;

  assert.equal(await h.report('impl', 1), 'delivered');
  assert.equal(h.events(A).length, 1);
  assert.equal(h.events(B).length, 3, 'three attempts');
  let status = (await h.app.status()).roles.impl;
  assert.deepEqual(
    status.pending.map((i) => [i.number, i.reached]),
    [[1, 1]],
    'the report waits for B',
  );
  assert.equal(status.retryAt, start + h.config.retryMs);
  assert.equal((await h.app.status()).deliveriesLastHour, 1, 'only the delivery that arrived counts');
  assert.equal(await h.app.nextFlushAt(), start + h.config.retryMs);

  // Before the retry time, neither a new label nor the timer sends anything.
  h.state.now = start + 60_000;
  assert.equal(await h.report('impl', 2), 'retry-wait');
  await h.app.flushAll();
  assert.equal(h.state.calls.length, 4);

  // At the retry time only B is tried (A is in its cool-down), with the same
  // event as before (B may have it): #2 waits for the next one.
  h.state.now = start + h.config.retryMs;
  await h.app.flushAll();
  assert.equal(h.events(A).length, 1);
  assert.equal(h.events(B).length, 6);
  assert.equal(h.events(B)[3].id, h.events(B)[0].id, 'the same webhook id');
  assert.deepEqual(h.events(B)[3].body, h.events(B)[0].body, 'the same event');
  status = (await h.app.status()).roles.impl;
  assert.equal(status.retryAt, start + h.config.retryMs + 2 * h.config.retryMs, 'the wait doubles');

  // B comes back. A gets #2 after its cool-down; B gets its event again at its
  // retry time, and #2 after its own cool-down.
  h.state.statusFor = null;
  h.state.now = start + h.config.cooldownMs;
  await h.app.flushAll();
  assert.equal(h.events(A).length, 2);
  assert.deepEqual(h.events(A)[1].body.data.items.map((i) => i.number), [2]);
  assert.equal(h.events(B).length, 6);
  const back = start + 3 * h.config.retryMs;
  h.state.now = back;
  await h.app.flushAll();
  assert.equal(h.events(B).length, 7);
  assert.equal(h.events(B)[6].id, h.events(B)[0].id, 'the same event keeps its id');
  assert.deepEqual(h.events(B)[6].body.data.items.map((i) => i.number), [1]);
  status = await h.app.status();
  assert.deepEqual(status.roles.impl.pending.map((i) => [i.number, i.reached]), [[2, 1]]);
  assert.equal(status.roles.impl.retryAt, null);
  assert.equal(await h.app.nextFlushAt(), back + h.config.cooldownMs);
  h.state.now = back + h.config.cooldownMs;
  await h.app.flushAll();
  assert.equal(h.events(B).length, 8);
  assert.deepEqual(h.events(B)[7].body.data.items.map((i) => i.number), [2]);
  assert.notEqual(h.events(B)[7].id, h.events(B)[0].id);
  status = await h.app.status();
  assert.deepEqual(status.roles.impl.pending, []);
  assert.equal(status.deliveriesLastHour, 4);
  assert.equal(await h.app.nextFlushAt(), null);
});

test('a subscriber that answers the challenge again is retried without waiting', async () => {
  const h = await harness();
  await h.subscribe('impl');
  h.state.status = 503;
  assert.equal(await h.report('impl', 1), 'failed');
  h.state.status = 200;
  h.state.now += 10_000;
  const renewed = `whsec_${btoa('abcdef0123456789abcdef0123456789')}`;
  await h.subscribe('impl', { delivery: { mode: 'webhook', url: CALLBACK, secret: renewed } });
  assert.equal(h.state.alarms.at(-1), h.state.now + 1000);
  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  assert.deepEqual((await h.app.status()).roles.impl.pending, []);
});

test('no report is dropped; an event lists the newest ones and counts them all', async () => {
  const h = await harness();
  for (let n = 1; n <= 60; n++) assert.equal(await h.report('impl', n), 'no-subscriber');
  assert.equal((await h.app.status()).roles.impl.pending.length, 60);
  await h.subscribe('impl');
  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  const event = h.events().at(-1).body;
  assert.equal(event.data.count, 60);
  assert.equal(event.data.items.length, h.config.maxItemsPerEvent);
  assert.equal(event.data.items[0].number, 11);
  assert.deepEqual((await h.app.status()).roles.impl.pending, [], 'the event covers all of them');
});

test('the answer to a send that started before the subscription was renewed is not applied to it', async () => {
  const h = await harness();
  await h.subscribe('impl');
  const renewed = `whsec_${btoa('abcdef0123456789abcdef0123456789')}`;
  const renew = (secret) => h.subscribe('impl', { delivery: { mode: 'webhook', url: CALLBACK, secret } });
  // The callback answers challenges; its answer to events is set per step.
  const events = (status) => {
    h.state.statusFor = (url, body) => (body.type === 'verification' ? 200 : status);
  };

  // A 410 to the earlier revision does not remove the renewed subscription.
  events(410);
  let release = h.hold();
  const gone = h.report('impl', 1);
  await h.until(() => h.events().length === 1);
  assert.ok((await renew(renewed)).result, 'renewed (and verified) while the event is being sent');
  release();
  assert.equal(await gone, 'failed');
  let status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 1);
  assert.deepEqual(status.roles.impl.pending.map((i) => [i.number, i.reached]), [[1, 0]]);
  assert.equal(status.roles.impl.retryAt, null);
  assert.equal(status.roles.impl.sending, false);
  assert.equal(status.deliveriesLastHour, 0, 'the reserved delivery is given back');
  assert.equal(await h.app.nextFlushAt(), h.state.now + 1000, 'the renewed subscription gets the report soon');
  events(204);
  h.state.now = h.state.alarms.at(-1);
  await h.app.flushAll();
  const sent = h.state.calls.at(-1);
  const id = sent.headers.get('webhook-id');
  const ts = Number(sent.headers.get('webhook-timestamp'));
  assert.equal(sent.headers.get('webhook-signature'), await sign(renewed, id, ts, h.state.bodies.at(-1)), 'signed for the renewed one');
  assert.equal(id, h.events()[0].id, 'the same event, with its id (the callback may have it)');
  assert.deepEqual(h.events().at(-1).body.data.items.map((i) => i.number), [1]);
  assert.deepEqual((await h.app.status()).roles.impl.pending, []);

  // A failure of the earlier revision sets no retry time on the renewed one.
  h.state.now += h.config.cooldownMs;
  events(503);
  release = h.hold();
  const failed = h.report('impl', 2);
  const before = h.events().length;
  await h.until(() => h.events().length === before + 1);
  assert.ok((await renew(SECRET)).result);
  release();
  assert.equal(await failed, 'failed');
  status = await h.app.status();
  assert.equal(status.roles.impl.retryAt, null);
  assert.deepEqual(status.roles.impl.pending.map((i) => i.number), [2]);
  assert.equal(await h.app.nextFlushAt(), h.state.now + 1000);

  // A 410 to the current revision removes it.
  events(410);
  assert.equal(await h.report('impl', 3), 'failed');
  status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 0);
  assert.deepEqual(status.roles.impl.pending.map((i) => i.number), [2, 3], 'the reports wait for a new subscriber');
});

test('a send that never comes back is sent again, unchanged, when its lease ends', async () => {
  const h = await harness();
  await h.subscribe('impl');
  const start = h.state.now;
  // The callback receives the event, but the instance stops before the answer.
  h.hold(); // never released
  void h.report('impl', 1);
  await h.until(() => h.events().length === 1);
  h.state.hold = null;
  assert.equal(h.state.alarms.at(-1), start + h.config.sendLeaseMs, 'the claim set the timer to the end of its lease');
  assert.equal((await h.app.status()).roles.impl.sending, true);
  h.state.now += 10_000;
  assert.equal(await h.report('impl', 2), 'sending');

  // A new instance on the same storage, as after a restart.
  const app = h.restart();
  h.state.now = h.state.alarms.at(-1);
  await app.flushAll();
  assert.equal(h.events().length, 2);
  const [lost, again] = h.events();
  assert.equal(again.id, lost.id, 'the same webhook id');
  assert.deepEqual(again.body, lost.body, 'the same event (id, time and reports)');
  let status = await app.status();
  assert.deepEqual(status.roles.impl.pending.map((i) => i.number), [2], 'what came in meanwhile goes in the next event');
  assert.equal(status.roles.impl.sending, false);
  assert.equal(await app.nextFlushAt(), h.state.now + h.config.cooldownMs);

  h.state.now += h.config.cooldownMs;
  await app.flushAll();
  assert.equal(h.events().length, 3);
  assert.deepEqual(h.events()[2].body.data.items.map((i) => i.number), [2]);
  assert.notEqual(h.events()[2].id, lost.id);
  status = await app.status();
  assert.deepEqual(status.roles.impl.pending, []);
  assert.equal(await app.nextFlushAt(), null);
});

test('the late answer of a send whose lease ran out is not applied', async () => {
  // A 410 that comes back after a later send of the same event was delivered
  // does not remove the subscription.
  const h = await harness();
  await h.subscribe('impl');
  const start = h.state.now;
  const later = start + h.config.sendLeaseMs;
  h.state.status = 410;
  let release = h.hold();
  const slow = h.report('impl', 1);
  await h.until(() => h.events().length === 1);
  h.state.hold = null; // only the first send hangs
  h.state.status = 204;
  h.state.now = later;
  await h.app.flushAll(); // the timer at the end of the lease
  assert.equal(h.events().length, 2);
  assert.equal(h.events()[1].id, h.events()[0].id);
  release();
  assert.equal(await slow, 'superseded');
  let status = await h.app.status();
  assert.equal(status.roles.impl.subscribers, 1, 'the subscription stays');
  assert.deepEqual(status.roles.impl.pending, []);
  assert.equal(status.roles.impl.lastDelivery, later);
  assert.equal(status.roles.impl.retryAt, null);
  assert.equal(status.roles.impl.sending, false);
  assert.equal(status.deliveriesLastHour, 1, 'the reservation of the send that failed is given back');
  assert.ok(status.log.some((line) => /impl: a send that lost its lease came back \(gone\); not applied/.test(line)));

  // A late 2xx does not move the time of delivery back: the cool-down runs
  // from the later send.
  const g = await harness();
  await g.subscribe('impl');
  release = g.hold();
  const first = g.report('impl', 1);
  await g.until(() => g.events().length === 1);
  g.state.hold = null;
  g.state.now = later;
  await g.app.flushAll();
  assert.equal(g.events().length, 2);
  release();
  assert.equal(await first, 'superseded');
  status = await g.app.status();
  assert.equal(status.roles.impl.lastDelivery, later);
  assert.equal(status.deliveriesLastHour, 2, 'both sends arrived');
  g.state.now = later + g.config.cooldownMs - 1;
  assert.equal(await g.report('impl', 2), 'cooldown');
  assert.equal(g.events().length, 2);
});

test('a stop between the writes that record a delivery never sends its reports again under another id', async () => {
  // The storage as it was after each write that followed the callback's 2xx
  // (the instance stops there), then a new instance on it: the timers run
  // past the lease and the cool-down, and a new report comes in.
  const h = await harness();
  await h.subscribe('impl');
  const snapshots = [];
  let recording = false;
  const { put, delete: remove } = h.store;
  const snap = () => recording && snapshots.push(structuredClone(h.store.data));
  h.store.put = async (key, value) => {
    await put(key, value);
    snap();
  };
  h.store.delete = async (key) => {
    const out = await remove(key);
    snap();
    return out;
  };
  h.state.statusFor = (_url, body) => {
    if (body.type !== 'verification') recording = true;
    return null;
  };
  assert.equal(await h.report('impl', 1), 'delivered');
  recording = false;
  const [sent] = h.events();
  assert.ok(snapshots.length >= 4, 'the delivery is recorded in several writes');

  for (const [n, data] of snapshots.entries()) {
    const g = await harness();
    g.store.data.clear();
    for (const [key, value] of data) g.store.data.set(key, value);
    g.state.now = h.state.now + h.config.sendLeaseMs + h.config.cooldownMs;
    await g.app.flushAll();
    await g.report('impl', 2);
    g.state.now += h.config.cooldownMs;
    await g.app.flushAll();
    for (const e of g.events()) {
      if (e.body.data.items.some((i) => i.number === 1)) {
        assert.equal(e.id, sent.id, `stop after write ${n + 1}: report 1 is sent again only under its own id`);
        assert.deepEqual(e.body, sent.body, `stop after write ${n + 1}: the same event`);
      }
    }
    assert.ok(
      g.events().some((e) => e.body.data.items.some((i) => i.number === 2)),
      `stop after write ${n + 1}: the next report is delivered`,
    );
    assert.deepEqual((await g.app.status()).roles.impl.pending, [], `stop after write ${n + 1}: nothing is left`);
  }
});
