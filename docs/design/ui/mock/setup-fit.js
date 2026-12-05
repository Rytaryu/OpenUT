// Usage: node docs/design/ui/mock/setup-fit.js   (prints the tables in setup.md, chapter 8). Needs Playwright.
// Measures, in the font of the mockups, whether the parts of the setup screen fit at the minimum size of the main window
// (1000 x 600) and at the first size (1120 x 640), and how many lines each sentence takes (wrap.js, m1.md 5.4).
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "setup.html") + "?s=s4");
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrap, measure } = window.OpenUTWrap;
    const X = window.OpenUTText, U = X.words.setup;
    const m = (w, px, s) => measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, "").replace(/\n/g, ""));
    const F = (w, px) => `${w} ${px}px ${fam}`;
    // 3.1: the left column and the square at the two sizes (zoom 1).
    const geo = (W, H) => {
      const iw = W - 40 - 64, ih = H - 32 - 40 - 8 - 32 - 12 - 56, side = Math.min(ih, Math.round(iw * 0.48));
      return { iw, ih, side, left: iw - side - 40 };
    };
    const MIN = geo(1000, 600), FIRST = geo(1120, 640);
    const rows = [];
    const add = (what, need, have) => rows.push({ what, need: Math.ceil(need), have: Math.floor(have) });
    const btn = (s) => 16 + m(700, 14, s) + 16;

    // Steps (3.3): circle 24 + 8 + name, joins of at least 16 with 12 on each side. The current step is Bold.
    const names = U.steps.map((s) => 24 + 8 + m(700, 14, s));
    add("手順の並び（6 つ。名前はどれも Bold で測る。線は 16 以上、左右に 12）", names.reduce((a, b) => a + b, 0) + 5 * (12 + 16 + 12), 1000 - 40);
    // Top row (3.2): title, host (tracker 30 + 10 + the longer of name and serial), buttons on the right (24 at least between).
    const long = "A7KWM3X9QH2VT8ND4ZR6BY0PC5FJ0001";
    const hostW = 30 + 10 + Math.max(14 + 4 + m(700, 14, X.rowName(99)), m(400, 13, long.slice(0, -4)) + m(700, 13, long.slice(-4)));
    add("上の行（題 ＋ 24 ＋ 作るトラッカー〔32 文字のシリアル番号〕＋ 24 ＋ 閉じる・やり直す）",
      m(700, 22, U.title) + 24 + hostW + 24 + btn(U.close) + 8 + btn(U.retry), 1000 - 40);
    // Hint pill (3.4): 14 + mark 22 + 10 + words + 16. The words wrap in the left column less 62 (setup.html, setup.rs);
    // the need is the widest line.
    const hintLines = (s, g) => wrap(s, F(700, 22), g.left - 62);
    for (const [k, s] of Object.entries(U.hint)) {
      const ls = hintLines(s, MIN);
      add(`ヒント「${s.replace(/\|/g, "")}」（14 ＋ 22 ＋ 10 ＋ 22 Bold ＋ 16。${ls.length} 行）`, 62 + Math.max(...ls.map((l) => m(700, 22, l))), MIN.left);
    }
    // Result head (4.5): mark 22 + 10 + 22 Bold, in the square.
    for (const q of Object.values(U.quality)) add(`結果の行「${U.overall(q)}」（22 ＋ 10 ＋ 22 Bold）`, 22 + 10 + m(700, 22, U.overall(q)), MIN.side);
    // The room as a box (4.3): in the left column under 3 lines and a hint; in the square between the result row and
    // the legend. aspect: width / height of the box (400 x 338.4).
    const aspect = 400 / 338.4, roomH = (g) => Math.min(240, g.ih - 3 * 42 - 24 - 50 - 16);
    add("左の列の部屋の箱（幅。高さ " + roomH(MIN) + " のとき）", roomH(MIN) * aspect, MIN.left);
    add("左の列の高さ（いますること 3 行 ＋ ヒント ＋ 16 ＋ 部屋の箱）", 3 * 42 + 24 + 50 + 16 + roomH(MIN), MIN.ih);
    // The hints of the scan (too fast, not tracking) show only under the lines of the scan (setup.md 2.1; setup/model.rs).
    // A hint of 2 lines must still leave the room box its place.
    const scanLines = Math.max(...[U.scan, U.back, U.face, U.turn].map((s) => wrap(s, F(700, 30), MIN.left).length));
    const scanHint = Math.max(hintLines(U.hint.slow, MIN).length, hintLines(U.hint.room, MIN).length);
    add(`左の列の高さ（スキャン。いますること ${scanLines} 行 ＋ ヒント ${scanHint} 行 ＋ 16 ＋ 部屋の箱）`,
      scanLines * 42 + 24 + 20 + 30 * scanHint + 16 + roomH(MIN), MIN.ih);
    const boxH = Math.min(MIN.side - 92, MIN.side / aspect);
    add("結果の部屋の箱（幅。高さ " + Math.floor(boxH) + " のとき）", boxH * aspect, MIN.side);
    add("結果の高さ（結果の行 30 ＋ 18 ＋ 箱 ＋ 18 ＋ 凡例 22）", 30 + 18 + boxH + 18 + 22, MIN.side);
    // Legend (4.5): 3 items (or 4, with 分からない): swatch 22 + 8 + word 16, 24 between.
    const item = (q) => 22 + 8 + m(400, 16, q);
    add("凡例（良好・普通・悪い・分からない。16。あいだ 24）", [U.quality.good, U.quality.fair, U.quality.poor, U.quality.unknown].map(item).reduce((x, y) => x + y, 0) + 3 * 24, MIN.side);
    add("左の列の高さ（見出し 2 行 ＋ 次にすること 3 行。止まったとき）", 2 * 42 + 10 + 3 * 30, MIN.ih);
    // Step 3 has the line under the big one (how to hold the tracker) and may show the hint; it has no room picture.
    const c3 = wrap(U.center, F(700, 30), MIN.left).length, n3 = wrap(U.centerNote, F(400, 22), MIN.left).length;
    add(`左の列の高さ（手順 3。いますること ${c3} 行 ＋ 1 行 ${n3} 行 ＋ ヒント）`, c3 * 42 + 10 + n3 * 30 + 24 + 50, MIN.ih);
    // Lost (2.5): the mark, the heading, the line under it; at stages 5 and 7 the picture of what to do takes the place
    // of the room box (as high, 376 / 274 as wide; setup.html LOSTPIC).
    const l1 = wrap(U.lost, F(700, 30), MIN.left - 44).length, l2 = wrap(U.lostNext, F(400, 22), MIN.left - 44).length;
    add("左の列の絵（位置を見失った。幅。高さ " + roomH(MIN) + " のとき）", (roomH(MIN) * 376) / 274, MIN.left);
    add(`左の列の高さ（位置を見失った。見出し ${l1} 行 ＋ 次にすること ${l2} 行 ＋ 16 ＋ 絵）`, l1 * 42 + 10 + l2 * 30 + 16 + roomH(MIN), MIN.ih);
    // The reasons setup did not start (2.3): the dialog of screens.md 1.4, 440 wide, 24 inside, so 392 for the words.
    for (const [k, t] of Object.entries({ noTracker: U.noTracker, adopted: U.adopted })) {
      add(`始められない ${k} の題（16 Bold）`, m(700, 16, t.title), 440 - 48);
      add(`始められない ${k} の 1 行（14）`, m(400, 14, t.body), 440 - 48);
    }

    // Lines of each sentence at the two widths.
    const lines = [];
    const say = (name, s, px, w, mark) => {
      const a = wrap(s, F(px === 16 ? 400 : px === 22 && !mark ? 400 : 700, px), MIN.left - (mark ? 44 : 0));
      const b = wrap(s, F(px === 16 ? 400 : px === 22 && !mark ? 400 : 700, px), FIRST.left - (mark ? 44 : 0));
      lines.push({ name, min: a, first: b });
    };
    const say30 = (n, s, mark) => {
      const a = wrap(s, F(700, 30), MIN.left - (mark ? 44 : 0)), b = wrap(s, F(700, 30), FIRST.left - (mark ? 44 : 0));
      lines.push({ name: n, size: "30 Bold", min: a, first: b });
    };
    const say22 = (n, s, mark) => {
      const a = wrap(s, F(400, 22), MIN.left - (mark ? 44 : 0)), b = wrap(s, F(400, 22), FIRST.left - (mark ? 44 : 0));
      lines.push({ name: n, size: "22", min: a, first: b });
    };
    say30("手順 1", U.identify);
    lines.push({ name: "手順 1 の 1 行", size: "16", min: wrap(U.identifyNote, F(400, 16), MIN.left), first: wrap(U.identifyNote, F(400, 16), FIRST.left) });
    say30("手順 2", U.starting);
    say30("手順 3", U.center);
    say22("手順 3 の 1 行", U.centerNote);
    say30("しゃがむ", U.lowIntro);
    say30("立つ", U.highIntro);
    say30("スキャン", U.scan);
    say30("正面に戻す", U.back);
    say30("コンピューターに向ける（エリア 0・4）", U.face);
    say30("右へ", U.turn);
    // The hints, in the pill (22 Bold, the left column less 62).
    for (const [k, n] of [["slow", "速すぎる"], ["room", "位置を出せていない"], ["level", "水平でない"]])
      lines.push({ name: `ヒント（${n}）`, size: "22 Bold", min: hintLines(U.hint[k], MIN), first: hintLines(U.hint[k], FIRST) });
    say30("位置を見失った", U.lost, true);
    say22("位置を見失った（次にすること）", U.lostNext, true);
    say30("スキャンが終わった", U.scanned);
    say30("保存している", U.saving, true);
    say30("保存した", U.saved, true);
    say22("保存した（次にすること）", U.savedNext, true);
    say30("確かめている", U.unconfirmed, true);
    say22("確かめている（次にすること）", U.unconfirmedNext, true);
    say30("確かめられなかった", U.unknown, true);
    say22("確かめられなかった（次にすること）", U.unknownNext, true);
    say30("保存できなかった", U.saveFailed, true);
    say30("取り消した", U.cancelled, true);
    say30("取り消した（確かめている）", U.cancelledPending, true);
    say30("取り消した（始める前のまま。印なし）", U.cancelledKept, false);
    const T = X.label({ tail: "0001", hub: 2 }), TL = X.label({ tail: "A7KWM3X9QH2VT8ND4ZR6BY0PC5FJ0001", hub: 2 });
    say30("止まった（接続）", U.fail.host(T), true);
    say30("止まった（接続。末尾が 32 文字）", U.fail.host(TL), true);
    for (const k of ["hub", "dongle", "data", "noPose", "timeout", "lost"]) { say30(`止まった（${k}）`, U.fail[k], true); say22(`止まった（${k}。次にすること）`, U.failNext[k], true); }
    say22("もう一度", U.again, true);
    return { MIN, FIRST, rows, lines };
  });
  await browser.close();
  console.log(`寸法: 最小 左の列 ${out.MIN.left}・四角 ${out.MIN.side}・高さ ${out.MIN.ih} / 最初 左の列 ${out.FIRST.left}・四角 ${out.FIRST.side}・高さ ${out.FIRST.ih}\n`);
  console.log("| 確かめたこと | 要る幅・高さ | ある幅・高さ | 結果 |\n|---|---|---|---|");
  for (const r of out.rows) console.log(`| ${r.what} | ${r.need} | ${r.have} | ${r.need <= r.have ? "OK" : "NG"} |`);
  console.log("\n| 文言 | 大きさ | 最小の大きさ | 最初の大きさ |\n|---|---|---|---|");
  const fmt = (ls) => (ls.length === 1 ? "1 行" : `${ls.length} 行（${ls.map((l) => "`" + l + "`").join(" / ")}）`);
  for (const l of out.lines) console.log(`| ${l.name} | ${l.size} | ${fmt(l.min)} | ${fmt(l.first)} |`);
})();
