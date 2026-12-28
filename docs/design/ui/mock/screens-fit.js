// Usage: node docs/design/ui/mock/screens-fit.js   (prints the table in screens.md, chapter 6). Needs Playwright.
// Measures, in the font of the mockups, whether the words of the settings page, the dialogs and the pairing dialog fit
// at the minimum size of the main window (1000 x 600), and how many lines a serial number takes in a card (4.2).
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "dialogs.html") + "?s=pa");
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrapFromEnd, measure } = window.OpenUTWrap;
    const X = window.OpenUTText, W = X.words, T = W.set;
    const m = (w, px, s) => measure(`${w} ${px}px ${fam}`, s);
    const rows = [], lines = [];
    const add = (what, need, have) => rows.push({ what, need: Math.ceil(need), have });
    const btn = (s) => 16 + m(700, 14, s) + 16;
    // Settings (2.2): content 960 = side bar 200 + 20 + page 740. A row: 20 + name + 24 + control + 16.
    const PAGE = 1000 - 40 - 200 - 20;
    const sw = 12 + 40 + Math.max(m(400, 14, T.on), m(400, 14, T.off));
    // The head of the settings screen (2.2, #521): the back button 32, 8, then "設定" (22 Bold), in the content's width.
    add(`設定の上の行（戻るボタン 32 ＋ 8 ＋ 22 Bold「${T.title}」）`, 32 + 8 + m(700, 22, T.title), 1000 - 40);
    for (const k of ["general", "steamvr", "report", "about"]) add(`設定のサイドバー「${T.nav[k]}」（16 ＋ 14 Bold ＋ 16。幅 200）`, 16 + m(700, 14, T.nav[k]) + 16, 200);
    for (const s of [T.autostart, T.notifyVr, T.notifyDesktop, T.setupVoice, T.estimate]) add(`設定の行「${s}」（20 ＋ 14 ＋ 24 ＋ スイッチ ＋ 16）`, 20 + m(400, 14, s) + 24 + sw + 16, PAGE);
    add(`設定の行「${T.freq}」（20 ＋ 14 ＋ 24 ＋ 64 × 2 ＋ 16）`, 20 + m(400, 14, T.freq) + 24 + 128 + 16, PAGE);
    add("設定の 2 択の 1 つ（14 Bold「60Hz」。幅 64）", m(700, 14, T.freqs[1]) + 16, 64);
    // 問題の報告 and the OpenUT row of バージョン情報 changed with #583: measured by release-fit.js (release.md 7).
    add(`設定の行「${T.docs.name}」`, 20 + m(400, 14, T.docs.name) + 24 + btn(T.docs.button) + 16, PAGE);
    add(`設定の行「${T.license.name}」`, 20 + m(400, 14, T.license.name) + 24 + btn(T.license.button) + 16, PAGE);
    // The line under a row (2.7): 20 + mark 16 + 8 + the line (14) + 16, in one line.
    for (const s of [T.freqPending, T.saveFailed, T.licenseMissing, T.licenseCannotOpen]) add(`設定の行の下の 1 行「${s}」（20 ＋ 印 16 ＋ 8 ＋ 14 ＋ 16）`, 20 + 16 + 8 + m(400, 14, s) + 16, PAGE);
    // Dialogs (3.4): 440 wide, 24 inside, so 392 for the words.
    const IN = 440 - 48;
    // The trial dialog with each --try name (k5-pairing.md 5: K5; k6-setup.md: K6; settings-power.md 4.8: W14;
    // mvp-integrated.md 1.5: MVP for every operation once that name is in).
    const dlgs = { ...W.dlg, "trial（K6）": W.trialFor("K6"), "trial（W14）": W.trialFor("W14"), "trial（MVP）": W.trialFor("MVP") };
    for (const [k, t] of Object.entries(dlgs)) {
      add(`ダイアログ ${k} の題（16 Bold）`, m(700, 16, t.title), IN);
      add(`ダイアログ ${k} の 1 行（14）`, m(400, 14, t.body), IN);
      add(`ダイアログ ${k} のボタン（あいだ 8）`, (t.cancel ? btn(t.cancel) + 8 : 0) + btn(t.ok), IN);
    }
    // Quitting from the tray (3.6): 480 wide, 24 inside, so 432. The titles with the busy mark take 20 + 10 more.
    // n of the failed title is at most 5 (the dongle has five slots, k5-pairing.md), one digit.
    const XIN = 480 - 48, XW = W.exit;
    add(`終了のダイアログの題（16 Bold）`, m(700, 16, XW.title), XIN);
    add(`終了のダイアログのボタン 3 つ（あいだ 8）`, btn(XW.cancel) + 8 + btn(XW.restart) + 8 + btn(XW.off), XIN);
    add(`終了のダイアログ、電源を切っているあいだの題（処理中の印 20 ＋ 10 ＋ 16 Bold）`, 30 + m(700, 16, XW.offing), XIN);
    // The window's × when no tracker can be switched off (3.7, #500).
    add(`× の終了のダイアログの題（16 Bold）`, m(700, 16, XW.quitTitle), XIN);
    add(`× の終了のダイアログのボタン 3 つ（あいだ 8）`, btn(XW.cancel) + 8 + btn(XW.restart) + 8 + btn(XW.quit), XIN);
    add(`終了のダイアログ、切れなかったときの題（16 Bold。5 台）`, m(700, 16, XW.failed(5).title), XIN);
    add(`終了のダイアログ、切れなかったときの 1 行（14）`, m(400, 14, XW.failed(5).body), XIN);
    // The list of the trackers that did not go off: 12 inside on each side, so 408. A label is one phrase; it may break
    // before its "（" only (m1.md 5.4), so the label with a tail of 13 (the usual serial) must fit in one line.
    const XL = XIN - 24, lab = (hub, tail) => X.label({ hub, tail });
    add(`終了のダイアログ、切れなかったトラッカーの呼び名（14。番号 2 桁、末尾 13 文字）`, m(400, 14, lab(99, "00XX0000A0001")), XL);
    add(`終了のダイアログ、同じ（番号なし、末尾 13 文字）`, m(400, 14, lab(null, "00XX0000A0001")), XL);
    add(`終了のダイアログ、同じ（末尾 32 文字。「（」の後ろだけ）`, m(400, 14, `（…${window.OpenUTLong32[0]}）`), XL);
    // Pairing (4.2): 720 wide, 36 inside, so 648.
    const PIN = 720 - 72;
    add(`ペアリングの題（16 Bold）と閉じるボタン`, m(700, 16, W.pair.title) + 24 + 32, PIN);
    W.pair.steps.forEach((s, i) => add(`ペアリングの手順 ${i + 1}（印 16 ＋ 12 ＋ 番号 14 ＋ 8 ＋ 14）`, 16 + 12 + 14 + 8 + m(400, 14, s), PIN));
    add(`ペアリングの空きがない 1 行目（14 Bold）`, m(700, 14, W.pair.full[0]), PIN);
    add(`ペアリングの空きがない 2 行目（14）`, m(400, 14, W.pair.full[1]), PIN);
    add(`ペアリングの空きがない 2 行目、解除の入口がないとき（14）`, m(400, 14, W.pair.fullNoRemove[1]), PIN);
    add(`ペアリングの空きがない 2 行目、5 台がつながっているとき（14）`, m(400, 14, W.pair.fullFive[1]), PIN);
    add(`ペアリングの受け付けを終えた 1 行目（14 Bold）`, m(700, 14, W.pair.ended[0]), PIN);
    add(`ペアリングの受け付けを終えた 2 行目（14）`, m(400, 14, W.pair.ended[1]), PIN);
    // The list of records (4.3, #521): 12 + picture 30 + 12 + serial + 12 + button (12 + 13 Bold + 12) + 12, in 648.
    const UB = 12 + m(700, 13, W.pair.remove) + 12;
    add(`記録の一覧の 1 行（12 ＋ 絵 30 ＋ 12 ＋ シリアル番号 13 文字 ＋ 12 ＋ ボタン ＋ 12）`, 12 + 30 + 12 + m(700, 13, "00XX0000A0001") + 12 + UB + 12, PIN);
    add(`記録の一覧の 1 行（シリアル番号 32 文字。1 行で入れる）`, 12 + 30 + 12 + m(700, 13, window.OpenUTLong32[0]) + 12 + UB + 12, PIN);
    // The cards (4.2, #521): at most five at a time (four trackers and the waiting card, or five trackers).
    add("ペアリングのカード 5 つ（120 × 5 ＋ 12 × 4）", 120 * 5 + 12 * 4, PIN);
    add(`ペアリングの完了のボタン（14 Bold）`, btn(W.pair.done), PIN);
    // The line at the foot when an unpair pressed in the dialog did not go through (4.2; #683 C8): mark 16 + 8 + 14,
    // at least 16 before the button, on the row of the button.
    add(`ペアリングの解除できなかった 1 行（印 16 ＋ 8 ＋ 14 ＋ 16 ＋ 完了のボタン）`, 16 + 8 + m(400, 14, W.pair.unpairFailed) + 16 + btn(W.pair.done), PIN);
    // The row's actions (3.2, #500): power 32, 12, unpair 32 in the column of 96; later, with the menu, 12 and 32 more in 120.
    add("行の操作（電源 32 ＋ 12 ＋ 解除 32。列 96）", 32 + 12 + 32, 96);
    add("行の操作、3 つ目を足したとき（電源 32 ＋ 12 ＋ 解除 32 ＋ 12 ＋ メニュー 32。列 120）", 32 + 12 + 32 + 12 + 32, 120);
    add("同じとき、最初の列の文字の幅（最小の大きさ。名前 ★ 14 ＋ 4 ＋ 16 Bold「VIVE Ultimate Tracker 99」）",
      14 + 4 + m(700, 16, "VIVE Ultimate Tracker 99"), 1000 - 40 - 32 - 128 - 120 - 168 - 120 - 45 - 14);
    add("カードの「—」（13。幅 104）", m(400, 13, W.unknown), 104);
    // The strip at the top of the window (m1.md 2.1.1, #521), at the minimum width 1000: 20 + mark 16 + 8 + "OpenUT"
    // (12) on the left, three buttons of 46 on the right. The names of the buttons as tooltips (13, inside 8 + 8): the
    // tooltip under a button keeps inside the window (frame.js puts its right edge 6 from the window's under the ×).
    add("帯（20 ＋ マーク 16 ＋ 8 ＋ 12「OpenUT」＋ ボタン 46 × 3）", 20 + 16 + 8 + m(400, 12, "OpenUT") + 138, 1000);
    for (const k of ["minimize", "maximize", "restore", "close"]) add(`帯のツールチップ「${W.frame[k]}」（8 ＋ 13 ＋ 8）`, 8 + m(400, 13, W.frame[k]) + 8, 138);
    // A serial number in a card (4.2): 120 - 16 wide, cut into lines from the end like the table (m1.md 2.5).
    const SW = 104, S32 = window.OpenUTLong32[0];
    const E = (what, s, tailLen) => {
      const ls = wrapFromEnd(s, `700 13px ${fam}`, SW);
      lines.push({ what, n: ls.length, text: ls.join(" / ") });
    };
    E("カードのシリアル番号 13 文字（13。末尾 4 文字が Bold。Bold で測る）", "00XX0000A0001", 4);
    E("カードのシリアル番号 32 文字（13 Bold。見本 j）", S32, 32);
    E("カードのシリアル番号 32 文字（13 Bold。W だけ）", "W".repeat(32), 32);
    return { rows, lines };
  });
  console.log("| 確かめたこと | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|");
  for (const r of out.rows) console.log(`| ${r.what} | ${r.need} | ${r.have} | ${r.need <= r.have ? "OK" : "NG"} |`);
  console.log("");
  console.log("| 文言 | 行数 | 折り返した形 |");
  console.log("|---|---|---|");
  for (const l of out.lines) console.log(`| ${l.what} | ${l.n} | ${l.text} |`);
  const bad = out.rows.filter((r) => r.need > r.have).map((r) => r.what);
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  await browser.close();
})();
