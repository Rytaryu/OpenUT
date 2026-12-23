// Usage: node docs/design/ui/mock/release-fit.js   (prints the table in release.md, chapter 7). Needs Playwright.
// Measures, in the font of the mockups, whether the words of #583 (version, update, help, the problem report, SteamVR,
// the question about VIVE Hub's driver, the cards of the main window) fit at the minimum size of the main window
// (1000 x 600), and computes the contrast of the pairs that are new in release.md (WCAG 2).
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "dialogs.html") + "?s=hq");
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { measure, wrap } = window.OpenUTWrap;
    const X = window.OpenUTText, W = X.words, T = W.set, R = W.rel;
    const m = (w, px, s) => measure(`${w} ${px}px ${fam}`, s);
    const rows = [], lines = [];
    const add = (what, need, have) => rows.push({ what, need: Math.ceil(need), have });
    const btn = (s) => 16 + m(700, 14, s) + 16;
    const small = (s) => 14 + m(700, 13, s) + 14;
    // Settings (screens.md 2.2): the page is 740 wide at the minimum size. A row: 20 + name + 24 + control + 16.
    const PAGE = 1000 - 40 - 200 - 20;
    const sw = 12 + 40 + Math.max(m(400, 14, T.on), m(400, 14, T.off));
    const V = "10.10.100-beta.10";
    add(`サイドバー「${T.nav.steamvr}」（16 ＋ 14 Bold ＋ 16。幅 200）`, 16 + m(700, 14, T.nav.steamvr) + 16, 200);
    // バージョン情報 (release.md 3.5)
    const newer = 20 + m(400, 14, R.newer) + 12 + m(700, 14, V) + 24;
    add(`「${R.newer} ${V}」と ${R.page}、${R.update}`, newer + btn(R.page) + 8 + btn(R.update) + 16, PAGE);
    add(`同じ、ダウンロードの途中（棒 160 ＋ 12 ＋「${R.mb("256.0", "256.0")}」＋ 12 ＋ ${R.cancel}）`,
      newer + 160 + 12 + m(400, 14, R.mb("256.0", "256.0")) + 12 + btn(R.cancel) + 16, PAGE);
    add(`同じ、準備（棒 160 ＋ 12 ＋「${R.preparing}」＋ 12 ＋ ${R.cancel}）`, newer + 160 + 12 + m(400, 14, R.preparing) + 12 + btn(R.cancel) + 16, PAGE);
    for (const k of ["release", "dev"])
      add(`「${T.app}」の行（${V}、16、${R.kind[k]}、16、${R.commit("9bcdaf2")}）`,
        20 + m(400, 14, T.app) + 24 + m(400, 14, V) + 16 + m(400, 14, R.kind[k]) + 16 + m(400, 14, R.commit("9bcdaf2")) + 16, PAGE);
    for (const s of [R.check, R.report.record]) add(`スイッチの行「${s}」`, 20 + m(400, 14, s) + 24 + sw + 16, PAGE);
    // #1112 (release.md 3.5): ベータ版を受け取る starts at 44 (a child of the check); the longer of its two lines sets the
    // width. The line under it: 44 + mark 16 + 8 + text + 4 + the small button + 16.
    const B = R.beta;
    add(`スイッチの行「${B.name}」と 2 行目「${B.desc}」（左 44）`, 44 + Math.max(m(400, 14, B.name), m(400, 14, B.desc)) + 24 + sw + 16, PAGE);
    add(`行の下の 1 行「${B.stay}」＋ 4 ＋ ${B.stable}（左 44）`, 44 + 16 + 8 + m(400, 14, B.stay) + 4 + small(B.stable) + 16, PAGE);
    add(`「${T.docs.name}」の行`, 20 + m(400, 14, T.docs.name) + 24 + btn(T.docs.button) + 16, PAGE);
    // SteamVR (release.md 3.3): value, 8 + 8, buttons 8 apart.
    const vr = R.vr;
    add(`「${vr.openut}」（${vr.registered}、${vr.reregister}、${vr.unregister}）`,
      20 + m(400, 14, vr.openut) + 24 + m(400, 14, vr.registered) + 16 + btn(vr.reregister) + 8 + btn(vr.unregister) + 16, PAGE);
    add(`「${vr.openut}」（${vr.noVr}）`, 20 + m(400, 14, vr.openut) + 24 + m(400, 14, vr.noVr) + 16, PAGE);
    // Until the check at start has come back (3.3; #683 C13): the value only, in the column of the state (176; copy.md 5).
    add(`「${vr.checking}」（状態の列 176）`, m(400, 14, vr.checking), 176);
    add(`「${vr.hub}」（${vr.disabled}、${vr.restore}）`, 20 + m(400, 14, vr.hub) + 24 + m(400, 14, vr.disabled) + 16 + btn(vr.restore) + 16, PAGE);
    // 問題の報告 (release.md 3.4)
    add(`「${R.report.file}」と ${R.report.make}`, 20 + m(400, 14, R.report.file) + 24 + btn(R.report.make) + 16, PAGE);
    add(`「${R.report.send}」と ${R.report.sendButton}`, 20 + m(400, 14, R.report.send) + 24 + btn(R.report.sendButton) + 16, PAGE);
    // Lines under a row (release.md 3.6): 20 + mark 16 + 8 + each sentence (14) + 16; with a small button, 4 + button.
    const NOTE = PAGE - 20 - 16 - 8 - 16;
    const noteLines = [R.cancelled, ...Object.values(R.why).map((f) => (typeof f === "function" ? f(V) : f)),
      ...Object.values(R.fail), vr.restartVr, vr.quitVr, vr.unregFailed, ...Object.values(vr.hubErr),
      R.report.recordPending, R.report.making, R.report.done, R.report.doneDongle,
      ...Object.values(R.report.what).map(R.report.left), R.report.tooBig, R.report.failed, R.report.notOpened];
    for (const s of noteLines) for (const l of s.split("\n")) add(`行の下の 1 行「${l}」`, m(400, 14, l), NOTE);
    for (const s of [vr.regFailed, vr.hubErr.record]) add(`行の下の 1 行「${s}」＋ 4 ＋ ${vr.howto}`, m(400, 14, s) + 4 + small(vr.howto), NOTE);
    // The strip at the minimum width (m1.md 2.1.1): 20 + mark 16 + 8 + "OpenUT" (12), the button (8 + 14 + 6 + 13 + 10),
    // 12, the window buttons 46 x 3.
    add(`帯（左 ＋「${R.strip}」のボタン ＋ 12 ＋ 46 × 3）`, 20 + 16 + 8 + m(400, 12, "OpenUT") + 24 + 8 + 14 + 6 + m(400, 13, R.strip) + 10 + 12 + 138, 1000);
    // The question about VIVE Hub's driver (release.md 4): 480 wide, 24 inside.
    const DIN = 480 - 48, H = R.hubAsk;
    add(`ダイアログの題「${H.title}」（16 Bold）`, m(700, 16, H.title), DIN);
    add(`ダイアログのボタン 3 つ（あいだ 8）`, btn(H.never) + 8 + btn(H.later) + 8 + btn(H.ok), DIN);
    for (const l of [vr.quitVr, ...Object.values(vr.hubErr).flatMap((s) => s.split("\n"))]) add(`ダイアログの中の 1 行「${l}」（印 16 ＋ 8 ＋ 14）`, 24 + m(400, 14, l), DIN);
    lines.push({ what: "ダイアログの文（14。文節で折り返す）", n: wrap(H.body, `400 14px ${fam}`, DIN).length, text: wrap(H.body, `400 14px ${fam}`, DIN).join(" / ") });
    // Cards of the main window (release.md 2.2): the width of a card's text at the minimum size (m1.md 2.3), less the
    // button. One line when the headline, 16 and the action fit; else the action goes under the headline.
    const CARD = 1000 - 40 - 32 - 16 - 12;
    const cards = [R.card.registered, R.card.registeredVr, R.card.noVr, R.card.regFailed, R.card.updated(V), R.card.firmware("1234567.1234567.1234567.12345678")];
    for (const c of cards) {
      const w = CARD - (c.button ? 12 + small(c.button) : 0);
      const one = !(c.action || "").includes("\n") && m(700, 14, X.plain(c.headline)) + (c.action ? 16 + m(400, 14, X.plain(c.action)) : 0) <= w;
      const hl = wrap(c.headline, `700 14px ${fam}`, w), ac = c.action ? wrap(c.action, `400 14px ${fam}`, w) : [];
      lines.push({ what: `カード「${X.plain(c.headline)}」`, n: one ? 1 : hl.length + ac.length, text: one ? "1 行" : hl.concat(ac).join(" / ") });
    }
    const adv = X.advice.firstPairHub, LW = 1000 - 40 - 168 - 296 - 2 - 40;
    const ah = wrap(adv.headline, `700 16px ${fam}`, LW), aa = wrap(adv.action, `400 14px ${fam}`, LW);
    lines.push({ what: "ステータスパネルの案内（FirstPairHub。見出し 16 Bold ＋ すること 14）", n: ah.length + aa.length, text: ah.concat(aa).join(" / ") });
    return { rows, lines };
  });
  // Contrast (WCAG 2) of the pairs new in release.md.
  const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  const L = (h) => { const [r, g, b] = hex(h); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
  const ratio = (a, b) => { const x = L(a), y = L(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
  const pairs = [
    ["帯のボタンの文字（ink_2 / bg）", "#A2ABBA", "#141821", 4.5],
    ["帯のボタンの文字、指を置いたとき（ink / panel_2）", "#ECEFF4", "#262C38", 4.5],
    ["帯のボタンの枠（idle / bg）", "#6B7588", "#141821", 3],
    ["知らせの印（ink_2 / panel）", "#A2ABBA", "#1C212B", 3],
    ["変更の要点（ink_2 / panel）", "#A2ABBA", "#1C212B", 4.5],
    ["進み具合の棒（ink / line）", "#ECEFF4", "#2F3644", 3],
    ["進み具合の棒の端（ink / panel。棒の地は飾りで、比べない）", "#ECEFF4", "#1C212B", 3],
    // #1112: the second line of ベータ版を受け取る, and the row while the check is off (disabled: WCAG 1.4.3 does not ask
    // for a ratio, but the words stay readable at 4.5).
    ["ベータ版を受け取るの 2 行目（ink_2 / panel）", "#A2ABBA", "#1C212B", 4.5],
    ["押せないときの名前と 2 行目、オン・オフ（muted / panel）", "#8B94A4", "#1C212B", 4.5],
  ];
  console.log("| 確かめたこと | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|");
  for (const r of out.rows) console.log(`| ${r.what} | ${r.need} | ${r.have} | ${r.need <= r.have ? "OK" : "NG"} |`);
  console.log("");
  console.log("| 文言 | 行数 | 折り返した形 |");
  console.log("|---|---|---|");
  for (const l of out.lines) console.log(`| ${l.what} | ${l.n} | ${l.text} |`);
  console.log("");
  console.log("| 組 | 比 | 要る比 | 結果 |");
  console.log("|---|---|---|---|");
  for (const [w, a, b, need] of pairs) { const r = ratio(a, b); console.log(`| ${w} | ${r.toFixed(2)}:1 | ${need}:1 | ${r >= need ? "OK" : "NG"} |`); }
  const bad = out.rows.filter((r) => r.need > r.have).map((r) => r.what);
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  await browser.close();
})();
