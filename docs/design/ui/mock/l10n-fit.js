// Usage: node docs/design/ui/mock/l10n-fit.js   (prints the tables of languages.md, 4). Needs Playwright, fonts-noto-cjk
// and Selawik (languages.md 5). Measures the words that have a fixed place, in Japanese and in the drafts of l10n.js:
// the settings, the dialogs, the main window, the setup steps, the SteamVR dashboard and the notice in VR. It fails when a
// fixed English word of l10n.js is not a text of docs/design/ui/text/*.toml (#1187).
const { chromium } = require("playwright");
const fs = require("fs");
const path = require("path");
const LANGS = ["ja", "en", "zh-Hans", "zh-Hant", "ko"];
const url = (file, lang) => "file://" + path.resolve(__dirname, file) + (lang === "ja" ? "?s=" : `?lang=${lang}&s=`);

// Runs in the page. Each entry: [table, place, words (or [weight, size, words]), room, extra (added to the words)].
function measureDesktop() {
  const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
  const m = (w, px, s) => window.OpenUTWrap.measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, ""));
  const X = window.OpenUTText, W = X.words, T = W.set, R = W.rel, V = R.vr, E = W.exit, en = window.OpenUTLang === "en", ja = window.OpenUTLang === "ja";
  const rows = [];
  const add = (place, w, px, list, room, extra) => {
    const all = list.map((s) => [s.replace(/\|/g, ""), m(w, px, s) + (extra || 0)]).sort((a, b) => b[1] - a[1]);
    rows.push({ place, words: all[0][0], need: Math.ceil(all[0][1]), room });
  };
  add("設定のサイドバー（幅 200。左右 16）", 700, 14, Object.values(T.nav), 200, 32);
  add("設定の行の名前とスイッチ（最小の大きさ 740）", 400, 14, [T.autostart, T.notifyVr, T.notifyDesktop, T.estimate], 740,
    20 + 24 + Math.max(m(400, 14, T.on), m(400, 14, T.off)) + 12 + 40 + 16);
  add("言語の行（最小の大きさ 740。部品を含む）", 400, 14, [T.languageAuto], 740, 20 + m(400, 14, T.language) + 24 + 68 + 16);
  add("言語の行の下の 1 行（740）", 400, 14, [T.languageFailed], 740, 20 + 16 + 8 + 16);
  add("電源周波数の 2 択の 1 つ（64。左右 8）", 700, 14, T.freqs, 64, 16);
  add("SteamVR の行の状態の列（176）", 400, 14, [V.registered, V.unregistered, V.noVr, V.checking, V.enabled, V.disabled, V.none], 176);
  add("SteamVR の行のボタン（112。左右 16）", 700, 14, [V.register, V.unregister, V.disable, V.restore], 112, 32);
  add("［作成］（いま 60）", 700, 14, [R.report.make], 60, 32);
  add("［GitHubで開く］（いま 120）", 700, 14, [R.report.sendButton], 120, 32);
  add("［更新して再起動］（いま 132）", 700, 14, [R.update], 132, 32);
  add("［ダウンロードページを開く］（いま 200）", 700, 14, [R.page], 200, 32);
  add("［手順を開く］（いま 104。左右 14）", 700, 13, [V.howto], 104, 28);
  add("［安定版のページを開く］（いま 160。左右 14）", 700, 13, [R.beta.stable], 160, 28);
  add("終了のダイアログの題（432）", 700, 16, [E.title, E.quitTitle, E.failed(5).title], 432);
  const btns = (a) => a.reduce((x, s) => x + m(700, 14, s) + 32, 0) + 8 * (a.length - 1);
  rows.push({ place: "終了のダイアログのボタン 3 つ（432）", words: [E.cancel, E.restart, E.off].join("、"), need: Math.ceil(btns([E.cancel, E.restart, E.off])), room: 432 });
  if (en || ja) {
    const D = W.dlg, keys = ["hub", "dongle", "stopHub", "stopData", "stopDongle"];
    add("操作を始められないときのダイアログの題（392）", 700, 16, keys.map((k) => D[k].title), 392);
    add("同じダイアログの本文（392）", 400, 14, keys.map((k) => D[k].body), 392);
    const H = R.hubAsk;
    rows.push({ place: "VIVE Hub のドライバーを聞くダイアログのボタン 3 つ（432）", words: [H.never, H.later, H.ok].join("、"), need: Math.ceil(btns([H.never, H.later, H.ok])), room: 432 });
    add("メインウィンドウの全体の状態（168。左 20、印 22、間 10）", 700, 22, Object.values(W.overall), 168, 52);
    add("ドングルの列の名前（112）", 400, 12, [W.dongleName, W.space.map.name, W.space.calib.name], 112);
    const cw = (o) => X.cardWord(o);
    add("行の状態（列 128。印 12、間 8）", 700, 14, [cw({ link: "none" }), cw({ link: "dongle", state: "fault" }), cw({ link: "dongle", state: "wait" }),
      cw({ link: "dongle", state: "wait", estimating: true }), cw({ link: "dongle", state: "ok" }), cw({ link: "usb", state: "ok" }), cw({ hint: "standby" }), cw({ hint: "identify", link: "dongle" })], 128, 20);
    add("操作の行のボタン（いま 132）", 700, 14, [W.ops.pair.button, W.ops.setup.button], 132, 32);
    add("［すべてオフにする］（いま 132。左右 14）", 700, 13, [W.allOff], 132, 28);
    add("帯の新しいバージョンのボタン（最小の大きさ。印と余白を含む）", 400, 13, [R.strip], 700, 38);
    rows.push({ place: "セットアップの手順の並び（960）", words: W.setup.steps.join("、"), need: Math.ceil(W.setup.steps.reduce((x, s) => x + 32 + m(700, 14, s), 0) + 5 * 40), room: 960 });
    add("ペアリングの手順（648）", 400, 14, W.pair.steps, 648, 50);
  }
  return rows;
}
function measureDashboard() {
  const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
  const C = window.OpenUTCalib.words, m = (w, px, s) => window.OpenUTWrap.measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, ""));
  const rows = [];
  const add = (place, w, px, list, room, extra) => {
    const all = list.map((s) => [s.replace(/\|/g, ""), m(w, px, s) + (extra || 0)]).sort((a, b) => b[1] - a[1]);
    rows.push({ place, words: all[0][0], need: Math.ceil(all[0][1]), room });
  };
  add("見出し（44 Bold。1,088）", 700, 44, [C.needed, C.recal, C.retry, C.calibrated.headline, C.collecting.headline, C.completed.ready, C.completed.headline, C.failed, C.saveFailed], 1088);
  add("案内（30。1,088）", 400, 30, [C.hold, C.calibrated.action, C.collecting.move, C.collecting.Apart, C.collecting.Small, C.saving, C.completed.readyAction, C.completed.waitAction,
    C.completed.faultAction, C.otherReason, C.saveAction(true), C.saveAction(false), ...Object.values(C.reason)], 1088);
  add("手順の段（28。360）", 400, 28, Object.values(C.steps), 360);
  add("残りの秒数（30。440 から % を引いた 300）", 400, 30, [C.left(20)], 300);
  add("ボタン（32 Bold。左右 40。左の端と右の端で 1 つずつ、1,152 の半分）", 700, 32, [C.start, C.finish, C.again, C.back, C.stop, C.saveAgain], 576, 80);
  return rows;
}
// The notice in VR: the lines of the headline and of the action, for the three forms of the label.
function measureNotice() {
  const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
  const X = window.OpenUTText, { wrap, measure } = window.OpenUTWrap, H = `700 52px ${fam}`, A = `400 44px ${fam}`;
  const cases = [["末尾 4 文字", { hub: 3, tail: "0003" }, 18, 0], ["末尾 13 文字、ほか 99 件", { hub: 5, tail: "00XX0000A0001" }, 12, 99], ["末尾 32 文字", { hub: 1, tail: window.OpenUTLong32[0] }, 5, 0], ["末尾が分からないホスト", { host: true }, 5, 0]];
  return cases.map(([place, d, p, more]) => {
    const n = X.battery(X.label(d), p, more), h = wrap(n.headline, H, 932), a = wrap(n.action, A, 932);
    return { place, words: h.join(" / "), lines: h.length, height: 40 + 66 * h.length + 8 + 60 * a.length + 44, wide: Math.ceil(Math.max(...h.map((l) => measure(H, l)), ...a.map((l) => measure(A, l)))) };
  });
}

// The English texts of the .toml files. Their strings are written the same way as in JSON.
const TEXT = path.resolve(__dirname, "../text");
const english = new Set(fs.readdirSync(TEXT).filter((f) => f.endsWith(".toml") && !/^(glossary|languages|lock)\./.test(f))
  .flatMap((f) => [...fs.readFileSync(path.join(TEXT, f), "utf8").matchAll(/^en = (".*")\r?$/gm)].map((m) => JSON.parse(m[1]))));
// Not in the .toml files: the page SteamVR has the same name in every language, and the app does not show recalib
// (notify.md 2.6).
const ELSEWHERE = /^(words\.set\.nav\.steamvr$|recalib\.)/;
function strings(o, at) {
  return Object.entries(o).flatMap(([k, v]) => (typeof v === "string" ? [[at + k, v]] : v && typeof v === "object" ? strings(v, `${at}${k}.`) : []));
}

(async () => {
  const browser = await chromium.launch();
  const run = async (file, scene, lang, fn) => {
    const page = await browser.newPage();
    await page.goto(url(file, lang) + scene);
    await page.evaluate(() => document.fonts.ready);
    const r = await page.evaluate(fn);
    await page.close();
    return r;
  };
  const all = async (file, scene, fn) => Object.fromEntries(await Promise.all(LANGS.map(async (l) => [l, await run(file, scene, l, fn)])));
  const [desk, dash, note] = await Promise.all([all("dialogs.html", "hub", measureDesktop), all("dashboard.html", "needed", measureDashboard), all("vr.html", "", measureNotice)]);
  const words = strings(await run("dialogs.html", "hub", "en", () => JSON.parse(JSON.stringify(window.OpenUTL10n))), "");
  await browser.close();
  const other = words.filter(([at, s]) => !ELSEWHERE.test(at) && !english.has(s));
  for (const [at, s] of other) console.error(`${at}: "${s}" is not a text of docs/design/ui/text/*.toml`);
  if (other.length) process.exitCode = 1;
  const esc = (s) => s.replace(/\u00A0/g, " ").replace(/[\\|]/g, "\\$&");
  let bad = 0;
  const table = (t) => {
    console.log("| 場所 | 幅 | 日本語 | 英語（いちばん長い語） | 簡体字 | 繁体字 | 韓国語 |\n|---|---|---|---|---|---|---|");
    for (const row of t.ja) {
      const cell = (l) => { const r = t[l].find((x) => x.place === row.place); if (!r) return "—"; const over = r.need > r.room; if (over) bad++; return `${over ? "**" : ""}${r.need}${over ? "**" : ""}${l === "en" ? `（\`${esc(r.words)}\`）` : ""}`; };
      console.log(`| ${row.place} | ${row.room} | ${LANGS.map(cell).join(" | ")} |`);
    }
  };
  table(desk);
  console.log("");
  table(dash);
  console.log("\n| 呼び名 | 日本語 | 英語 | 簡体字 | 繁体字 | 韓国語 |\n|---|---|---|---|---|---|");
  for (const row of note.ja) console.log(`| ${row.place} | ` + LANGS.map((l) => { const r = note[l].find((x) => x.place === row.place); return `${r.lines} 行、${r.height}${r.wide > 932 ? "（幅を超える）" : ""}`; }).join(" | ") + " |");
  console.log(`\n幅を超えた数: ${bad}`);
})();
