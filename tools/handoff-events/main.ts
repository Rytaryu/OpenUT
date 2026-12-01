import { createApp, DEFAULT_CONFIG } from "./app.ts";

const config = { ...DEFAULT_CONFIG };
const hosts = Deno.env.get("CALLBACK_HOSTS");
if (hosts) config.callbackHosts = hosts.split(",").map((h) => h.trim()).filter(Boolean);
const cooldown = Number(Deno.env.get("COOLDOWN_SEC"));
if (Number.isFinite(cooldown) && cooldown >= 0) config.cooldownMs = cooldown * 1000;

const kv = await Deno.openKv();
const app = createApp({ kv, fetch, now: () => Date.now(), config });

// Labels that arrived during a cool-down are sent by this timer.
if (typeof Deno.cron === "function") {
  Deno.cron("flush waiting hand-offs", "*/5 * * * *", () => app.flushAll());
}

Deno.serve((req) => app.handle(req));
