// Usage: node docs/design/ui/mock/calib-check.js   (prints the tables in calib.md 5 and 6). Needs Playwright.
// The calibration page on the SteamVR dashboard: contrast ratios (WCAG 2; text 4.5, marks and outlines 3), and, in the
// font of the mockups, whether its words fit (calib.md 1.2). Ends with "all OK" and "all fit".
const { chromium } = require("playwright");
const path = require("path");

const hex = (h) => { const n = parseInt(h.slice(1), 16); return [(n >> 16) & 255, (n >> 8) & 255, n & 255]; };
const lin = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
const L = (rgb) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
const ratio = (a, b) => { const x = L(hex(a)), y = L(hex(b)); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
// m1.md 7.1 (the same values as contrast.js).
const t = { bg: "#141821", panel: "#1C212B", line: "#2F3644", ink: "#ECEFF4", ink2: "#A2ABBA", idle: "#6B7588", onInk: "#10131A",
  ok: "#45C486", wait: "#4BA3FF", fault: "#FF7266" };

const rows = [];
const add = (what, kind, fg, bg, need) => { const r = ratio(fg, bg); rows.push([what, kind, fg, bg, r.toFixed(1), need, r >= need ? "OK" : "NG"]); };
add("見出し / 背景", "文字", t.ink, t.bg, 4.5);
add("すること / 背景", "文字", t.ink2, t.bg, 4.5);
add("進み具合の % / 枠", "文字", t.ink, t.panel, 4.5);
add("残りの秒数 / 枠", "文字", t.ink2, t.panel, 4.5);
add("状態の印（待機中）/ 背景", "図形", t.wait, t.bg, 3);
add("状態の印（正常）/ 背景", "図形", t.ok, t.bg, 3);
add("状態の印（異常）/ 背景", "図形", t.fault, t.bg, 3);
add("8の字の線 / 枠", "図形", t.idle, t.panel, 3);
add("8の字の点と、うしろの線（数に入っている。青）/ 枠", "図形", t.wait, t.panel, 3);
add("8の字の点（数に入っていない。輪）/ 枠", "図形", t.ink2, t.panel, 3);
add("8の字の点と、うしろの線（見本）/ 枠", "図形", t.ink2, t.panel, 3);
add("進み具合の棒（青）/ 棒の地", "図形", t.wait, t.line, 3);
add("塗ったボタンの文字 / ボタン", "文字", t.onInk, t.ink, 4.5);
add("枠線のボタンの枠 / 背景", "図形", t.idle, t.bg, 3);
add("枠線のボタンの文字 / 背景", "文字", t.ink, t.bg, 4.5);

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
    const { wrap, measure } = window.OpenUTWrap, C = window.OpenUTCalib.words;
    const m = (w, px, s) => Math.ceil(measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, "")));
    const fit = [], words = [];
    // Words 1088 wide (1280 - 64 - 44 - 20 - 64); the headline and the line must end 24 above the middle panel (288).
    const TW = 1280 - 64 - 64 - 44 - 20;
    const pages = [
      ["Needed", C.needed, C.hold], ["NeedsRecalibration", C.recal, C.hold],
      ["Calibrated", C.calibrated.headline, C.calibrated.action], ["Completed", C.completed.headline, C.completed.action],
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
    // The row over the bar (1.2): the widest % and the widest seconds, with at least 24 between them, in 440.
    fit.push(["% と残りの秒数の行（100% ＋ 24 ＋ 残り20秒）", m(700, 56, C.pct(100)) + 24 + m(400, 30, C.left(20)), 440]);
    for (const b of [C.start, C.again, C.stop]) fit.push([`ボタン「${b}」（40 ＋ 32 Bold ＋ 40）`, 40 + m(700, 32, b) + 40, 1280 - 128]);
    return { words, fit };
  });
  await browser.close();
  console.log("\n| 確かめたこと | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|");
  for (const [w, need, have] of out.fit) console.log(`| ${w} | ${need} | ${have} | ${need <= have ? "OK" : "NG"} |`);
  console.log("\n| 状態 | 見出しの行数 | することの行数 | 文字の下の端（264 まで） |");
  console.log("|---|---|---|---|");
  for (const d of out.words) console.log(`| ${d.k} | ${d.h} | ${d.a} | ${d.bottom} |`);
  const bad = out.fit.filter(([, need, have]) => need > have).map(([w]) => w)
    .concat(out.words.filter((d) => d.bottom > 288 - 24).map((d) => d.k));
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
})();
