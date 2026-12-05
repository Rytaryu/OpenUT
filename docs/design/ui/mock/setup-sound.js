// Usage: node docs/design/ui/mock/setup-sound.js   (prints the checks and "all OK"; exits 1 on a failure). Needs Playwright.
// Checks, on setup.html?s=try with the page's clock under control (Playwright's page.clock), two rules of setup.md:
//  - 5.2 and sound.md 4: connect and disconnect do not play again until 3 s have passed since the same sound last
//    played (2.999 s: held back; 3 s: plays). A sound held back does not move that time; the screen still follows lost.
//  - 2.5 "戻った直後": back from lost, the line at the top left is the line of the scan, wherever the tracker is (#597;
//    D-225). What armed changes is only whether a swing counts (design 4.9 2): held at the front, the next swing counts;
//    held towards the computer (on the left in the second area), nothing counts while left is reached, even a swing up
//    from there, and the next swing counts once the tracker has left it (no return to the front).
//  - 2.1 and 4.2, the turn (#597; D-226): the arrow line shows at once after the 8th mark and stays, however long the
//    user does not turn; the next area starts setup.turn_hold_s (1 s) after the turn (the right arrow key in the
//    mockup), and not before setup.next_area_s (4.4 s) after the 8th mark.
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

  // 4. Back from lost (2.5). One mark first (up), then lost at the front; back with the camera where it is.
  const marksOf = (page) => page.evaluate(() => window.__played.filter((p) => /^setup-mark/.test(p.name)).length);
  for (const [where, x, y] of [["正面で持って戻った", 0, 0], ["コンピューター（左）に向けて戻った", 84, -4]]) {
    const page = await open(browser);
    await aimAt(page, 0, 0, true);
    await page.clock.runFor(500);
    await aimAt(page, 0, 60, false);
    await page.clock.runFor(1600); // too fast for 1 s after the swing (setup.md 4.2), then held 0.2 s: the mark
    await aimAt(page, 0, 0, false);
    await page.clock.runFor(1600);
    const m0 = await marksOf(page);
    await page.keyboard.press("l");
    await page.clock.runFor(300);
    await aimAt(page, x, y, false);
    await page.clock.runFor(1500); // lost shows; the model follows the hand
    const during = await say(page);
    await page.keyboard.press("l"); // back, the camera where it is
    await page.clock.runFor(100);
    const after = await say(page);
    const U = await page.evaluate(() => window.OpenUTText.words.setup);
    check(`戻った直後（${where}）: 左上はスキャンの文「${plain(U.scan)}」`, m0 === 1 && during === plain(U.lost) && after === plain(U.scan), `印 ${m0}、${during} → ${after}`);
    if (x === 0) {
      await aimAt(page, -60, 0, false); // swing right
      await page.clock.runFor(1600);
      check("正面で戻ったあと: 右に振ると数える", (await marksOf(page)) === 2, `印 ${await marksOf(page)}`);
    } else {
      await aimAt(page, 84, 50, false); // still towards the computer, swung up from there: left is still reached
      await page.clock.runFor(1600);
      const held = await marksOf(page);
      await aimAt(page, 30, 0, false); // leaves left (30 deg < 45): reaches no direction, armed
      await page.clock.runFor(600);
      await aimAt(page, 0, 60, false); // up
      await page.clock.runFor(1600);
      const counted = await marksOf(page);
      check("左に向けて戻ったあと: 左に届いたまま上へ振っても数えない。左から離れたあと、上を数える（正面まで戻さなくてよい）",
        held === 1 && counted === 2 && (await say(page)) === plain(U.scan), `印 ${held} → ${counted}`);
    }
    await page.close();
  }

  // 5. The turn (2.1, 4.2): 8 marks, then the arrow line at once; it stays until the turn (the right arrow key);
  // the next area starts 1 s after the turn, and not before 4.4 s after the 8th mark.
  const eight = async (page) => {
    for (const [x, y] of [[0, 60], [0, -45], [60, 0], [-60, 0], [0, 60], [0, -45], [60, 0], [-60, 0]]) {
      await aimAt(page, x, y, false);
      await page.clock.runFor(1600);
      await aimAt(page, 0, 4, false);
      if ((await marksOf(page)) < 7) await page.clock.runFor(600);
    }
  };
  const starts = (page) => page.evaluate(() => window.__played.filter((p) => p.name === "setup-area-start").map((p) => p.t));
  const doneAt = (page) => page.evaluate(() => (window.__played.find((p) => p.name === "setup-area-done") || {}).t);
  for (const [late, waitMs] of [[true, 20000], [false, 100]]) {
    const page = await open(browser);
    await aimAt(page, 0, 4, true);
    await page.clock.runFor(500);
    await eight(page);
    const U = await page.evaluate(() => window.OpenUTText.words.setup);
    const d = await doneAt(page), s0 = (await starts(page)).length;
    const atDone = await say(page);
    await page.clock.runFor(waitMs);
    const waited = await say(page);
    await page.keyboard.press("ArrowRight");
    const tk = await now(page);
    const needAt = Math.max(tk + 1.0, d + 4.4);
    await page.clock.runFor(Math.max(0, Math.round((needAt - (await now(page))) * 1000) - 150));
    const before = (await starts(page)).length;
    await page.clock.runFor(300);
    const st = await starts(page), started = st.length === s0 + 1 ? st[st.length - 1] : null;
    const after = await say(page);
    const ok = (await marksOf(page)) === 7 && d != null && atDone === plain(U.turn) && waited === plain(U.turn) && before === s0 &&
      started != null && started >= needAt - 0.04 && started < needAt + 0.2 && after === plain(U.scan);
    check(late ? "8 回済んだあと、回らずに 20 秒: 右へ向きを変える文のまま。→ のあと 1 秒で次のエリア"
               : "8 回済んですぐに →: 8 回目から 4.4 秒たつまで、次のエリアは始まらない",
      ok, `済んだ直後「${atDone}」、待ったあと「${waited}」、始まり ${started == null ? "なし" : (started - d).toFixed(2) + " 秒（8 回目から）"}`);
    await page.close();
  }

  await browser.close();
  for (const r of results) console.log(`${r.ok ? "OK  " : "NG  "}${r.what}${r.got ? `（${r.got}）` : ""}`);
  const bad = results.filter((r) => !r.ok).length;
  console.log(bad ? `${bad} NG` : "all OK");
  process.exit(bad ? 1 : 0);
})();
