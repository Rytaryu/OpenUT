// Usage: node docs/design/ui/mock/calib-check.js   (prints the tables in calib.md 5 and 6). Needs Playwright.
// The calibration page on the SteamVR dashboard: contrast ratios (WCAG 2; text 4.5, marks and outlines 3), in the font
// of the mockups whether its words fit (calib.md 1.2, 1.6, 1.7), and what the page says for views that lack values or
// carry faulty trackers (calib.md 1.8, 3.2). Ends with "all OK", "all fit" and "all pass".
const { chromium } = require("playwright");
const path = require("path");

const hex = (h) => { const n = parseInt(h.slice(1), 16); return [(n >> 16) & 255, (n >> 8) & 255, n & 255]; };
const lin = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
const L = (rgb) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
const ratio = (a, b) => { const x = L(hex(a)), y = L(hex(b)); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
// m1.md 7.1 (the same values as contrast.js).
const t = { bg: "#141821", panel: "#1C212B", panel2: "#262C38", line: "#2F3644", ink: "#ECEFF4", ink2: "#A2ABBA",
  muted: "#8B94A4", idle: "#6B7588", onInk: "#10131A", ok: "#45C486", wait: "#4BA3FF", fault: "#FF7266" };

const rows = [];
const add = (what, kind, fg, bg, need) => { const r = ratio(fg, bg); rows.push([what, kind, fg, bg, r.toFixed(1), need, r >= need ? "OK" : "NG"]); };
add("見出し / 背景", "文字", t.ink, t.bg, 4.5);
add("すること / 背景", "文字", t.ink2, t.bg, 4.5);
add("進み具合の % / 枠", "文字", t.ink, t.panel, 4.5);
add("残りの秒数 / 枠", "文字", t.ink2, t.panel, 4.5);
add("状態の印（待機中）/ 背景", "図形", t.wait, t.bg, 3);
add("状態の印（正常）/ 背景", "図形", t.ok, t.bg, 3);
add("状態の印（異常）/ 背景", "図形", t.fault, t.bg, 3);
add("八の字の線 / 枠", "図形", t.idle, t.panel, 3);
add("八の字の点と、うしろの線（数に入っている。青）/ 枠", "図形", t.wait, t.panel, 3);
add("八の字の点（数に入っていない。輪）/ 枠", "図形", t.ink2, t.panel, 3);
add("八の字の点と、うしろの線（見本）/ 枠", "図形", t.ink2, t.panel, 3);
add("進み具合の棒（青）/ 棒の地", "図形", t.wait, t.line, 3);
add("塗ったボタンの文字 / ボタン", "文字", t.onInk, t.ink, 4.5);
add("枠線のボタンの枠 / 背景", "図形", t.idle, t.bg, 3);
add("枠線のボタンの文字 / 背景", "文字", t.ink, t.bg, 4.5);
// The devices row (calib.md 1.6).
add("機器の列: 番号・左右 / カード", "文字", t.ink, t.panel, 4.5);
add("機器の列: 末尾 / カード", "文字", t.ink2, t.panel, 4.5);
add("機器の列: 絵と揺れの線 / カード", "図形", t.ink, t.panel, 3);
add("機器の列: 状態の印（正常）/ カード", "図形", t.ok, t.panel, 3);
add("機器の列: 状態の印（待機中）/ カード", "図形", t.wait, t.panel, 3);
add("機器の列: 状態の印（異常）/ カード", "図形", t.fault, t.panel, 3);
add("機器の列: つながっていない印と絵の縁 / カード", "図形", t.idle, t.panel, 3);
add("機器の列: 組のカードの番号・左右 / 組のカード", "文字", t.ink, t.panel2, 4.5);
add("機器の列: 組のカードの末尾 / 組のカード", "文字", t.ink2, t.panel2, 4.5);
add("機器の列: 組のカードの青い枠 / 組のカード", "図形", t.wait, t.panel2, 3);
add("機器の列: 組のカードの青い枠 / 背景", "図形", t.wait, t.bg, 3);
add("機器の列: 組のカードの状態の印（正常）/ 組のカード", "図形", t.ok, t.panel2, 3);
add("機器の列: 組でないカードの番号・左右と揺れの線 / カード", "文字", t.ink2, t.panel, 4.5);
add("機器の列: 組でないカードの絵 / カード", "図形", t.muted, t.panel, 3);
// The steps before the start (calib.md 1.7).
add("手順の文字 / 枠", "文字", t.ink, t.panel, 4.5);
add("手順の絵 / 枠", "図形", t.ink, t.panel, 3);
add("手順の絵の青（ボタン、レーザー）/ 枠", "図形", t.wait, t.panel, 3);
add("手順のあいだの印 / 枠", "図形", t.idle, t.panel, 3);

(async () => {
  console.log("| 組み合わせ | 種類 | 前 | 後ろ | 比 | 基準 | 結果 |");
  console.log("|---|---|---|---|---|---|---|");
  for (const r of rows) console.log("| " + r.join(" | ") + " |");
  const badC = rows.filter((r) => r[6] === "NG").map((r) => r[0]);
  console.error(badC.length ? "NG: " + badC.join(", ") : "all OK");

  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "dashboard.html") + "?s=needed");
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrap, measure } = window.OpenUTWrap, K = window.OpenUTCalib, C = K.words;
    const m = (w, px, s) => Math.ceil(measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, "")));
    const fit = [], words = [], tails = [];
    // Words 1088 wide (1280 - 64 - 44 - 20 - 64); the headline and the line must end 24 above the devices row (190).
    const TW = 1280 - 64 - 64 - 44 - 20;
    const T = (hub, tail) => ({ hub, tail });
    const done = C.completed;
    const pages = [
      ["Needed（トラッカーのボタンで始める）", C.needed, C.hold.press], ["Needed（ボタンを読めない）", C.needed, C.hold.laser],
      ["NeedsRecalibration", C.recal, C.hold.press],
      ["Calibrated", C.calibrated.headline, C.calibrated.action],
      ["Completed（準備ができた）", done.ready, done.readyAction],
      ["Completed（1台が待機中）", done.headline, done.waitAction(K.waitNames([T(3, "0003")]))],
      ["Completed（3台が待機中）", done.headline, done.waitAction(K.waitNames([T(2, "0002"), T(3, "0003"), T(5, "0005")]))],
      ["Completed（5台が待機中）", done.headline, done.waitAction(K.waitNames([1, 2, 3, 4, 5].map((n) => T(n, `000${n}`))))],
      ["Completed（番号のない1台が待機中）", done.headline, done.waitAction(K.waitNames([T(null, "0003")]))],
      ["Completed（入らないときの形）", done.headline, done.waitAction(done.waitAll)],
      ["Completed（1台が異常）", done.headline, done.faultAction(K.waitNames([T(3, "0003")]))],
      ["Completed（3台が異常）", done.headline, done.faultAction(K.waitNames([T(2, "0002"), T(3, "0003"), T(5, "0005")]))],
      ["Completed（番号のない1台が異常）", done.headline, done.faultAction(K.waitNames([T(null, "0003")]))],
      ["Completed（異常で入らないときの形）", done.headline, done.faultAction(done.faultAll)],
      ["Completed（機器が分からない）", done.headline, done.readyAction],
      ["Collecting（動かしている）", C.collecting.headline, C.collecting.move],
      ["Collecting（同じ向きだけ）", C.collecting.headline, C.collecting.SameAxis],
      ["Collecting（重ねていない）", C.collecting.headline, C.collecting.Apart],
      ["Saving", C.collecting.headline, C.saving],
      ...Object.entries(C.reason).map(([k, a]) => [`Failed ${k}`, C.failed, a]),
      ["Failed SaveFailed（前の結果あり）", C.saveFailed, C.saveAction(true)], ["Failed SaveFailed（前の結果なし）", C.saveFailed, C.saveAction(false)],
    ];
    for (const [k, h, a] of pages) {
      const hl = wrap(h, `700 44px ${fam}`, TW), al = wrap(a, `400 30px ${fam}`, TW);
      words.push({ k, h: hl.length, a: al.length, bottom: 56 + 56 * hl.length + 12 + 42 * al.length });
    }
    // Two-digit numbers break the line, so the page falls back to "待機中のトラッカー" (calib.md 1.8); shown, not judged.
    const two = done.waitAction(K.waitNames([11, 12, 13, 14, 15].map((n) => T(n, `00${n}`))));
    const twoLines = wrap(two, `400 30px ${fam}`, TW).length;
    // The row over the bar (1.2): the widest % and the widest seconds, with at least 24 between them, in 440.
    fit.push(["% と残りの秒数の行（100% ＋ 24 ＋ 残り20秒）", m(700, 56, C.pct(100)) + 24 + m(400, 30, C.left(20)), 440]);
    for (const b of [C.start, C.again, C.stop]) fit.push([`ボタン「${b}」（40 ＋ 32 Bold ＋ 40）`, 40 + m(700, 32, b) + 40, 1280 - 128]);
    // The devices row (1.6): two controller chips, five tracker chips, 12 between, 36 between the groups, in 1152.
    fit.push(["機器の列（128 × 2 ＋ 160 × 5 ＋ 12 × 5 ＋ 36）", 128 * 2 + 160 * 5 + 12 * 5 + 36, 1152]);
    for (const h of Object.values(C.hand)) fit.push([`コントローラーのカード「${h}」（印 20 ＋ 6 ＋ 28 Bold）`, 20 + 6 + m(700, 28, h), 128 - 16]);
    // Tracker chips: the size the tail gets (24 down to 16), for one- and two-digit numbers and narrow and wide tails.
    for (const [hub, tail] of [[1, "0001"], [9, "A7K3"], [99, "0001"], [1, "WWWW"], [99, "WWWW"], [1, "00001"], [9, "WWWWW"], [null, "WWWWWW"]]) {
      const d = { hub, tail }, px = K.tailSize(d, (f, s) => measure(`${f} ${fam}`, s));
      const need = 20 + 6 + (hub ? m(700, 28, String(hub)) + 6 : 0) + m(400, px, "…" + tail);
      tails.push([hub ? String(hub) : "（なし）", tail, px, need, K.CHIP_IN]);
    }
    // The steps (1.7): each words in its 384 column, 12 clear on each side.
    for (const s of Object.values(C.steps)) fit.push([`手順「${s}」（28）`, m(400, 28, s), 384 - 24]);
    // What the page says for made-up views (calib.md 1.8, 3.2): [case, view, what to check, expected]. Each view is
    // drawn with dashboard.html's own content() and dash(); a view that throws fails.
    const { content, dash } = window.OpenUTDash;
    const flat = (s) => (s || "").replace(/\|/g, "");
    const dv = (L, R, ...ts) => [{ kind: "L", state: L, move: 0 }, { kind: "R", state: R, move: 0 },
      ...ts.map((st, i) => ({ kind: "T", hub: st === "none" ? null : i + 1, tail: `000${i + 1}`, state: st, move: 0 }))];
    const cases = [
      ["Completed: 正常 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "ok", "fault") }, "h", flat(done.headline)],
      ["Completed: 正常 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "ok", "fault") }, "a", flat(done.faultAction("トラッカー2"))],
      ["Completed: 待機中 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "wait", "fault") }, "a", flat(done.waitAction("トラッカー1"))],
      ["Completed: 機器の列が空", { status: "Completed", devices: [] }, "h", flat(done.headline)],
      ["Completed: 機器の列がない", { status: "Completed" }, "h", flat(done.headline)],
      ["Completed: トラッカーが全部未接続", { status: "Completed", devices: dv("ok", "ok", "none", "none") }, "h", flat(done.headline)],
      ["Completed: 全部が正常（未接続 1 を除く）", { status: "Completed", devices: dv("ok", "none", "ok", "ok", "none") }, "h", flat(done.ready)],
      ["Needed: start も devices もない", { status: "Needed" }, "a", flat(C.hold.laser)],
      ["Needed: start も devices もない", { status: "Needed" }, "btn", "fill"],
      ["Needed: start も devices もない", { status: "Needed" }, "chips", "0"],
      ["Needed: start が ByButton", { status: "Needed", start: "ByButton", devices: dv("ok", "ok", "ok") }, "a", flat(C.hold.press)],
      ["Failed(TimedOut): start がない", { status: "Failed", reason: "TimedOut" }, "step", C.steps.laser],
      ["Collecting: devices も pair もない", { status: "Collecting", progress: 40, left: 14, interim: true }, "chips", "0"],
    ];
    const judged = cases.map(([k, v, what, want]) => {
      let got;
      try {
        const c = content(v), box = document.createElement("div");
        box.innerHTML = dash(v);
        got = what === "h" ? flat(c.h) : what === "a" ? flat(c.a) : what === "btn" ? (c.btn && c.btn[1] ? "fill" : "outline")
          : what === "chips" ? String(box.querySelectorAll(".chip").length)
          : [...box.querySelectorAll(".step p")].map((p) => p.textContent)[1];
      } catch (e) { got = "例外: " + e.message; }
      return [k, what, want, got];
    });
    return { words, fit, tails, two, twoLines, judged };
  });
  await browser.close();
  console.log("\n| 確かめたこと | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|");
  for (const [w, need, have] of out.fit) console.log(`| ${w} | ${need} | ${have} | ${need <= have ? "OK" : "NG"} |`);
  console.log("\n| トラッカーのカードの番号 | 末尾 | 末尾の字の大きさ | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|---|---|");
  for (const [hub, tail, px, need, have] of out.tails) console.log(`| ${hub} | ${tail} | ${px} | ${need} | ${have} | ${need <= have ? "OK" : "NG"} |`);
  console.log("\n| 状態 | 見出しの行数 | することの行数 | 文字の下の端（166 まで） |");
  console.log("|---|---|---|---|");
  for (const d of out.words) console.log(`| ${d.k} | ${d.h} | ${d.a} | ${d.bottom} |`);
  console.log(`\n2 桁の番号の 5 台（${out.twoLines} 行になるので「待機中のトラッカー」にする）: ${out.two.replace(/\|/g, "")}`);
  const what = { h: "見出し", a: "すること", btn: "ボタン", chips: "機器の列のカードの数", step: "手順の 2 つめ" };
  console.log("\n| 渡した値 | 見るもの | 期待 | 結果 | 判定 |");
  console.log("|---|---|---|---|---|");
  for (const [k, w, want, got] of out.judged) console.log(`| ${k} | ${what[w]} | ${want} | ${got} | ${want === got ? "OK" : "NG"} |`);
  // The two widest tails at 16 with a number (two digits and four wide letters; one digit and five wide letters) must fit.
  const bad = out.fit.filter(([, need, have]) => need > have).map(([w]) => w)
    .concat(out.tails.filter(([, , , need, have]) => need > have).map(([h, tl]) => `カード ${h} ${tl}`))
    .concat(out.words.filter((d) => d.bottom > 190 - 24).map((d) => d.k));
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  const failed = out.judged.filter(([, , want, got]) => want !== got).map(([k, w]) => `${k}（${what[w]}）`);
  console.error(failed.length ? "NG: " + failed.join(", ") : "all pass");
})();
