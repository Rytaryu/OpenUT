// Usage: node docs/design/ui/mock/setup-sound.js   (prints the checks and "all OK"; exits 1 on a failure). Needs Playwright.
// Checks, on setup.html?s=try with the page's clock under control (Playwright's page.clock), two rules of setup.md:
//  - 5.2 and sound.md 4: connect and disconnect do not play again until 3 s have passed since the same sound last
//    played (2.999 s: held back; 3 s: plays). A sound held back does not move that time; the screen still follows lost.
//  - 2.5 "戻った直後": back from lost, the line at the top left follows armed at that moment (design 4.9 2): held at
//    the front, armed rises with the first report and the swing line shows; held towards the computer (on the left in
//    the second area), the line asks to come back to the front first.
// The sounds are recorded instead of played (Audio is replaced), with the time of the page's clock.
const { chromium } = require("playwright");
const path = require("path");

const URL = "file://" + path.resolve(__dirname, "setup.html") + "?s=try";
const results = [];
const check = (what, ok, got) => results.push({ what, ok: !!ok, got });

async function open(browser) {
  const page = await browser.newPage({ viewport: { width: 1800, height: 1400 } });
  await page.clock.install({ time: 0 });
  await page.addInitScript(() => {
    window.__played = [];
    window.Audio = class {
      constructor(src) { this.src = String(src); }
      play() {
        window.__played.push({ name: this.src.replace(/^.*\//, "").replace(/\.wav$/, ""), t: performance.now() / 1000 });
        return Promise.resolve();
      }
    };
  });
  await page.goto(URL);
  await page.clock.pauseAt(10000); // from here, time moves only with runFor
  await page.clock.runFor(200);
  return page;
}

// The camera towards a point of the plane of aim (setup.md 4.2; x left +, y up +, degrees): the pointer over #aimbox.
// The first press also lets the page make sounds (as a person's first click does).
async function aimAt(page, x, y, press) {
  const r = await page.evaluate(() => { const b = document.getElementById("aimbox").getBoundingClientRect(); return { l: b.left, t: b.top, w: b.width, h: b.height }; });
  const k = 184 / 120; // FIELD.ring / FIELD.deg in setup.html
  const px = r.l + ((200 - x * k) / 400) * r.w, py = r.t + ((200 - y * k) / 400) * r.h;
  await page.mouse.move(px, py);
  if (press) { await page.mouse.down(); await page.mouse.up(); }
}
const now = (page) => page.evaluate(() => performance.now() / 1000);
const say = (page) => page.evaluate(() => (document.querySelector(".say") || {}).innerText.replace(/\s/g, ""));
const played = (page, names) => page.evaluate((n) => window.__played.filter((p) => n.includes(p.name)), names);
const plain = (s) => s.replace(/\|/g, "");

(async () => {
  const browser = await chromium.launch();

  // 1. The rule itself (soundGate in setup.html), at the edges.
  {
    const page = await open(browser);
    const g = await page.evaluate(() => {
      const f = window.__soundGate, out = {};
      for (const name of ["connect", "disconnect"]) {
        for (const base of [0, 0.5, 12.3, 1003.7]) {
          const last = {};
          f(last, name, base);
          out[`${name} ${base}: 2.999 s`] = f(Object.assign({}, last), name, base + 2.999);
          out[`${name} ${base}: 3 s`] = f(Object.assign({}, last), name, base + 3);
        }
        // Held back at 2 s: the time stays at 0, so 3 s plays.
        const last = {};
        f(last, name, 0);
        out[`${name}: held at 2 s, then 3 s`] = [f(last, name, 2), f(last, name, 3)];
      }
      const last = {};
      out["setup-mark-1, 0.1 s apart"] = [f(last, "setup-mark-1", 0), f(last, "setup-mark-1", 0.1)];
      out["connect does not hold back disconnect"] = [f(last, "connect", 1), f(last, "disconnect", 1.1)];
      return out;
    });
    for (const [k, v] of Object.entries(g)) {
      const want = k.endsWith("2.999 s") ? false : k.endsWith(": 3 s") ? true : k.includes("held at 2 s") ? [false, true] : [true, true];
      check(`規則: ${k}`, JSON.stringify(v) === JSON.stringify(want), JSON.stringify(v));
    }
    await page.close();
  }

  // 2. The review's case on the live page: lost, back, lost, back within about 1.5 s; then again after 3 s.
  {
    const page = await open(browser);
    await aimAt(page, 0, 0, true);
    await page.clock.runFor(500);
    const t0 = await now(page);
    const at = async (s) => { const d = Math.round((t0 + s - (await now(page))) * 1000); if (d > 0) await page.clock.runFor(d); };
    await page.keyboard.press("l"); // lost
    await at(0.8); await page.keyboard.press("l"); // back
    await at(1.0); await page.keyboard.press("l"); // lost again
    await at(1.7);
    const screenLost = await say(page);
    await at(1.8); await page.keyboard.press("l"); // back again
    await at(4.0); await page.keyboard.press("l"); // lost, 3.5 s after the first disconnect
    await at(5.0); await page.keyboard.press("l"); // back, 4.2 s after the first connect
    await at(5.5);
    const p = (await played(page, ["connect", "disconnect"])).map((x) => `${x.name} ${(x.t - t0).toFixed(2)}`);
    check("見失う→戻る→見失う→戻る（約 1.5 秒）: 2 回目の切れた・つながったは鳴らない。3 秒あとは鳴る",
      p.length === 4 && /^disconnect 0\.5/.test(p[0]) && p[1] === "connect 0.80" && /^disconnect 4\.5/.test(p[2]) && p[3] === "connect 5.00", p.join(", "));
    check("2 回目に見失ったとき（音は鳴らさない）も、画面は見失った見え方", screenLost === plain(await page.evaluate(() => window.OpenUTText.words.setup.lost)), screenLost);
    await page.close();
  }

  // 3. connect at the edge, with the key at an exact time: back 2.999 s after the last connect (held), then 3 s.
  for (const gap of [2.999, 3]) {
    const page = await open(browser);
    await aimAt(page, 0, 0, true);
    await page.clock.runFor(500);
    const t0 = await now(page);
    const at = async (s) => { const d = Math.round((t0 + s - (await now(page))) * 1000); if (d > 0) await page.clock.runFor(d); };
    await page.keyboard.press("l");
    await at(1.0); await page.keyboard.press("l"); // back: connect at 1.0
    await at(1.2); await page.keyboard.press("l");
    await at(1.0 + gap); await page.keyboard.press("l"); // back at 1.0 + gap
    await at(1.0 + gap + 0.1);
    const c = (await played(page, ["connect"])).map((x) => (x.t - t0).toFixed(3));
    const want = gap < 3 ? ["1.000"] : ["1.000", "4.000"];
    check(`つながった: 前に鳴らしてから ${gap} 秒で戻る → ${gap < 3 ? "鳴らさない" : "鳴らす"}`, JSON.stringify(c) === JSON.stringify(want), c.join(", "));
    await page.close();
  }

  // 4. Back from lost (2.5): the line at the top left follows armed at that moment. One mark first (up), so that the
  // line of the first area is no longer "towards the computer" (2.1); then at the front, lost there.
  for (const [where, x, y, want] of [["正面で持って戻った", 0, 0, "scan"], ["コンピューター（左）に向けて戻った", 84, -4, "back"]]) {
    const page = await open(browser);
    await aimAt(page, 0, 0, true);
    await page.clock.runFor(500);
    await aimAt(page, 0, 90, false);
    await page.clock.runFor(1600); // too fast for 1 s after the swing (setup.md 4.2), then held 0.2 s: the mark
    await aimAt(page, 0, 0, false);
    await page.clock.runFor(1600);
    const marks = await page.evaluate(() => window.__played.filter((p) => /^setup-mark/.test(p.name)).length);
    await page.keyboard.press("l");
    await page.clock.runFor(300);
    await aimAt(page, x, y, false);
    await page.clock.runFor(1500); // lost shows; the model follows the hand
    const during = await say(page);
    await page.keyboard.press("l"); // back, the camera where it is
    await page.clock.runFor(100);
    const after = await say(page);
    const U = await page.evaluate(() => window.OpenUTText.words.setup);
    check(`戻った直後（${where}）: 左上は「${plain(U[want])}」`, marks === 1 && during === plain(U.lost) && after === plain(U[want]), `印 ${marks}、${during} → ${after}`);
    await page.close();
  }

  await browser.close();
  for (const r of results) console.log(`${r.ok ? "OK  " : "NG  "}${r.what}${r.got ? `（${r.got}）` : ""}`);
  const bad = results.filter((r) => !r.ok).length;
  console.log(bad ? `${bad} NG` : "all OK");
  process.exit(bad ? 1 : 0);
})();
