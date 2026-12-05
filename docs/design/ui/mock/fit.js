// Usage: node docs/design/ui/mock/fit.js   (prints the tables in m1.md, 2.8). Needs Playwright.
// Measures, in the font of the mockups, whether the words fit the main window at its minimum size.
// The VR notice overlay is measured by notify-fit.js (notify.md, chapter 7).
// The longest tails and firmware versions are 32 characters (design 3.2, 4.4): the two made-up serials of window.html?s=j,
// and, as a bound, 32 times "W" (the widest letter of the font).
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "vr.html"));
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrap, wrapFromEnd, measure } = window.OpenUTWrap;
    const [SA, SB] = window.OpenUTLong32, SW = "W".repeat(32);
    const X = window.OpenUTText, W = X.words;
    const m = (w, px, s) => measure(`${w} ${px}px ${fam}`, s);
    // Main window (2.7). At the minimum width 1000 the content is 960 wide; the table's inner width is 928.
    // Columns: PCトラッカー (what is left), 状態 128, バッテリー 120, ファームウェア 168, アクション 96 (2.5).
    const MIN_W = 1000, DEF_W = 1120;
    const whoText = (w) => w - 40 - 32 - 128 - 120 - 168 - 96 - 45 - 14;
    const lineW = (w, pick) => w - 40 - 168 - 296 - 2 - 40 - (pick ? 128 + 20 : 0);
    const rows = [];
    const add = (what, need, have) => rows.push({ what, need: Math.ceil(need), have });
    const widest = (w, px, list) => Math.max(...list.map((t) => m(w, px, t)));
    const cardWords = ["未接続", "同期中", "接続済み", "USB接続", "異常", "準備中", "スタンバイ"];
    add(`名前（★ 14 ＋ 4 ＋ 16 Bold「${X.rowName(99)}」）`, 14 + 4 + m(700, 16, X.rowName(99)), whoText(MIN_W));
    add("シリアル番号（13。13 文字、末尾 5 文字が Bold）", m(400, 13, "00XX0000") + m(700, 13, "A0001"), whoText(MIN_W));
    add("状態（印 12 ＋ 8 ＋ 14 Bold。最も広い語。列 128）", 12 + 8 + widest(700, 14, cardWords), 128 - 16);
    add("バッテリー（電池 26 ＋ 6 ＋ 14「100%」＋ 8 ＋ USB 16。列 120）", 26 + 6 + m(400, 14, "100%") + 8 + 16, 120 - 16);
    add("ファームウェア（14「10.10.9999.9999」。列 168）", m(400, 14, "10.10.9999.9999"), 168 - 16);
    add("アクション（ボタン 32 ＋ 4 ＋ 32。列 96）", 32 + 4 + 32, 96);
    for (const [k, w] of [["状態", 128], ["バッテリー", 120], ["ファームウェア", 168], ["アクション", 96]])
      add(`列の見出し「${W.cols[k === "状態" ? "state" : k === "バッテリー" ? "battery" : k === "ファームウェア" ? "firmware" : "actions"]}」（13）`,
        m(400, 13, k === "状態" ? W.cols.state : k === "バッテリー" ? W.cols.battery : k === "ファームウェア" ? W.cols.firmware : W.cols.actions), w - 16);
    // The advice band under a row (2.5 "行の案内"; #648): from the name's left edge to the firmware text's right edge,
    // padding 12 on each side: 928 - 96 - 16 - 45 - 14 - 24 = 733 at the minimum size. Lead 14 Bold + 16 + action 14.
    const hintText = (w) => w - 40 - 32 - 96 - 16 - 45 - 14 - 24;
    for (const [k, d] of [["準備中", { hint: "identify" }], ["スタンバイ", { hint: "standby" }],
                          ["位置を見失って 59 分", { hint: "loss", lostS: 59 * 60 }]]) {
      const h = X.rowHint(d);
      add(`行の案内（${h.lead ? "14 Bold ＋ 16 ＋ " : ""}14。${k}。1 行）`,
        (h.lead ? m(700, 14, X.plain(h.lead)) + 16 : 0) + m(400, 14, X.plain(h.action)), hintText(MIN_W));
    }
    add("全体（左 20 ＋ 印 22 ＋ 10 ＋ 22 Bold「待機中」。列 168）", 20 + 22 + 10 + m(700, 22, "待機中"), 168 - 12);
    // Dongle, tracker map, calibration (2.3): 20 + pictogram 45 + 12 + names 112 + 12 + mark 12 + 6 + the widest word + 20.
    const SPW = [W.dongle.on, W.dongle.off, ...["map", "calib"].flatMap((k) => ["ok", "wait", "fault"].map((v) => W.space[k][v]))];
    add("ドングルの列の名前（12。最も広い名前。幅 112）", widest(400, 12, [W.dongleName, W.space.map.name, W.space.calib.name]), 112);
    add("ドングルの列（20 ＋ 絵 45 ＋ 12 ＋ 名前 112 ＋ 12 ＋ 印 12 ＋ 6 ＋ 14 Bold の最も広い語 ＋ 20。列 296）",
      20 + 45 + 12 + 112 + 12 + 12 + 6 + widest(700, 14, SPW) + 20, 296);
    const opW = (k) => 20 + m(400, 14, W.ops[k].name) + 24 + (16 + m(700, 14, W.ops[k].button) + 16) + 9;
    add("ペアリングの行（20 ＋ 名前 14 ＋ 24 以上 ＋ ボタン ＋ 9。幅は (960 − 52 − 24) ÷ 2）", Math.max(opW("pair"), opW("setup")), Math.floor((MIN_W - 40 - 52 - 24) / 2));
    add("台数とすべてオフにする（14 ＋ 40 以上 ＋ ボタン 13 Bold）", m(400, 14, X.tracking(16, 16)) + 40 + 14 + m(700, 13, W.allOff) + 14, MIN_W - 40);
    add("メニュー（14 の項目 ＋ 内側 12 × 2 ＋ 4 × 2。幅 160）", m(400, 14, W.menu.unpair) + 24 + 8, 160);
    // Lines of the serial number and the firmware version in a row (2.5), and of the status panel's line (2.3).
    const lines = [];
    const L = (what, s, font, w) => lines.push({ what, n: wrap(s, font, w).length, text: wrap(s, font, w).join(" / ") });
    const E = (what, s, font, w) => lines.push({ what, n: wrapFromEnd(s, font, w).length, text: wrapFromEnd(s, font, w).join(" / ") });
    E("シリアル番号 32 文字（13 Bold。すべて末尾。見本 j）", SA, `700 13px ${fam}`, whoText(MIN_W));
    E("シリアル番号 32 文字（13 Bold。すべて末尾。W だけ。最小の大きさ）", SW, `700 13px ${fam}`, whoText(MIN_W));
    E("シリアル番号 32 文字（13 Bold。すべて末尾。W だけ。最初の大きさ）", SW, `700 13px ${fam}`, whoText(DEF_W));
    const fwLines = (v, w) => { const F = `400 14px ${fam}`, out = []; let cur = "";
      for (const tok of v.split(/(?<=\.)/)) { if (measure(F, cur + tok) <= w) { cur += tok; continue; } if (cur) { out.push(cur); cur = ""; }
        for (const ch of tok) { if (cur && measure(F, cur + ch) > w) { out.push(cur); cur = ""; } cur += ch; } }
      out.push(cur); return out; };
    for (const v of ["1234567.1234567.1234567.12345678", "9".repeat(32)]) {
      const f = fwLines(v, 168 - 16);
      lines.push({ what: `ファームウェア 32 文字（14。列 168。${v[7] === "." ? "数字とピリオド" : "数字だけ"}）`, n: f.length, text: f.join(" / ") });
    }
    L("ステータスパネルの 1 行 VIVE Hub（16。「フォルダーを選ぶ」あり）", X.hubLine, `400 16px ${fam}`, lineW(MIN_W, true));
    for (const k of Object.keys(X.health)) L(`ステータスパネルの 1 行 ${k}（16）`, X.health[k], `400 16px ${fam}`, lineW(MIN_W));
    const R1 = X.notice("R1", "Raised", "", "トラッカー5（…00XX0000A0001）");
    L("ステータスパネルの見出し R1（16 Bold。末尾 13 文字の呼び名）", R1.headline, `700 16px ${fam}`, lineW(MIN_W));
    L("ステータスパネルのすること R1（14。末尾 13 文字の呼び名）", R1.action, `400 14px ${fam}`, lineW(MIN_W));
    L("ステータスパネルのすること R1（14。★マークのトラッカー）", X.notice("R1", "Raised", "", X.label({ host: true })).action, `400 14px ${fam}`, lineW(MIN_W));
    for (const [r, T] of [["R2", "トラッカー5（…00XX0000A0001）"], ["R3", "トラッカー5（…00XX0000A0001）"], ["R4", "トラッカー（…00XX0000A0001）"], ["R5", "トラッカー5（…00XX0000A0001）"]]) {
      const n = X.notice(r, "Raised", T, "トラッカー1（…00XX0000A0002）", { more: 99, wait: 86399 });
      lines.push({ what: `ステータスパネル ${r}（見出し 16 Bold ＋ すること 14。末尾 13 文字、ほか 99 件）`,
        n: wrap(n.headline, `700 16px ${fam}`, lineW(MIN_W)).length + wrap(n.action, `400 14px ${fam}`, lineW(MIN_W)).length, text: "" });
    }
    // Connection advice (2.3, 3.2): in the line (headline 16 Bold + action 14), or, when the line is taken, one card
    // of the list (headline 14 Bold + 16 + action 14 on one line).
    const ADV = { powerOn: "電源を入れる", retry: "30 秒つながらない", pair: "起こせなかった", reconnect: "ペアリングが範囲にない",
      firstPair: "記録がない", firstPairHub: "記録がない。この版ではペアリングが使えない", firstPairTry: "記録がない（前の文。#584 で消す）", unknownHost: "起動前につながったトラッカー" };
    for (const k of Object.keys(X.advice)) {
      const a = X.advice[k], hl = wrap(a.headline, `700 16px ${fam}`, lineW(MIN_W)), ac = wrap(a.action, `400 14px ${fam}`, lineW(MIN_W));
      lines.push({ what: `ステータスパネルの案内（見出し 16 Bold ＋ すること 14。${ADV[k]}）`, n: hl.length + ac.length, text: hl.concat(ac).join(" / ") });
      add(`案内の一覧の案内（14 Bold ＋ 16 ＋ 14。${ADV[k]}。1 行）`, m(700, 14, X.plain(a.headline)) + 16 + m(400, 14, X.plain(a.action)), MIN_W - 40 - 32 - 16 - 12);
    }
    // ClientWifiFailed (2.3, 3.1; #529): a notice like R4, in the line or as a card of the list. The runtime has no
    // VIVE Hub number, so the label is "トラッカー（…{tail}）".
    for (const [k, S] of [["末尾 13 文字", "00XX0000A0001"], ["末尾 32 文字、見本 j", SA], ["末尾 32 文字、W だけ", SW]]) {
      const n = X.clientWifi(X.label({ tail: S })), hl = wrap(n.headline, `700 16px ${fam}`, lineW(MIN_W)), ac = wrap(n.action, `400 14px ${fam}`, lineW(MIN_W));
      lines.push({ what: `ステータスパネルの案内 つながらないクライアント（見出し 16 Bold ＋ すること 14。${k}）`, n: hl.length + ac.length, text: hl.concat(ac).join(" / ") });
    }
    add("案内の一覧 つながらないクライアント（14 Bold ＋ 16 ＋ 14。末尾 13 文字。1 行）",
      m(700, 14, X.plain(X.clientWifi(X.label({ tail: "00XX0000A0001" })).headline)) + 16 + m(400, 14, X.plain(X.clientWifi("").action)), MIN_W - 40 - 32 - 16 - 12);
    for (const [k, S] of [["見本 j", SA], ["W だけ", SW]]) {
      const r1 = X.notice("R1", "Raised", "", X.label({ hub: 99, tail: S }));
      L(`ステータスパネルのすること R1（14。末尾 32 文字、${k}）`, r1.action, `400 14px ${fam}`, lineW(MIN_W));
      const r4 = X.notice("R4", "Raised", X.label({ tail: S }), "");
      L(`案内の一覧の見出し R4（14 Bold、${MIN_W - 40 - 32 - 16 - 12}。番号のない台、末尾 32 文字、${k}）`, r4.headline, `700 14px ${fam}`, MIN_W - 40 - 32 - 16 - 12);
    }
    // The advice band under a row (#648) when the loss has gone on for an hour or more: one line when the lead and the
    // action fit side by side, else the lead on its own line(s) and the action under it (window.html).
    for (const [k, sec, w] of [["1 時間 59 分。最小の大きさ", 7199, MIN_W], ["23 時間 59 分。最小の大きさ", 86399, MIN_W],
                               ["23 時間 59 分。最初の大きさ", 86399, DEF_W]]) {
      const h = X.rowHint({ hint: "loss", lostS: sec }), HB = `700 14px ${fam}`, AR = `400 14px ${fam}`;
      const one = m(700, 14, X.plain(h.lead)) + 16 + m(400, 14, X.plain(h.action)) <= hintText(w);
      const t = one ? [X.plain(h.lead) + "　" + X.plain(h.action)] : wrap(h.lead, HB, hintText(w)).concat(wrap(h.action, AR, hintText(w)));
      lines.push({ what: `行の案内（14 Bold ＋ 16 ＋ 14。位置を見失って ${k}。幅 ${hintText(w)}）`, n: t.length, text: t.join(" / ") });
    }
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
