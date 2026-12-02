// Cloudflare Workers entry. One Durable Object holds all state (subscriptions,
// waiting reports) and runs the logic of app.mjs; its alarm sends what waited
// for a cool-down.
import { DurableObject } from 'cloudflare:workers';
import { createApp, DEFAULT_CONFIG } from './app.mjs';

export class HandoffHub extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    const config = { ...DEFAULT_CONFIG };
    if (env.CALLBACK_HOSTS) {
      config.callbackHosts = String(env.CALLBACK_HOSTS)
        .split(',')
        .map((h) => h.trim())
        .filter(Boolean);
    }
    const cooldown = Number(env.COOLDOWN_SEC);
    if (env.COOLDOWN_SEC !== undefined && Number.isFinite(cooldown) && cooldown >= 0) config.cooldownMs = cooldown * 1000;
    this.app = createApp({
      store: ctx.storage,
      fetch: (input, init) => fetch(input, init),
      now: () => Date.now(),
      schedule: (at) => ctx.storage.setAlarm(at),
      config,
    });
  }

  fetch(request) {
    return this.app.handle(request);
  }

  async alarm() {
    await this.app.flushAll();
  }
}

export default {
  fetch(request, env) {
    return env.HUB.get(env.HUB.idFromName('main')).fetch(request);
  },
};
