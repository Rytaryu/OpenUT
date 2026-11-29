// Usage: node docs/design/ui/mock/notify-fit.js   (prints the tables in notify.md 7). Needs Playwright.
// Measures, in the font of the mockups, how many lines the VR notice overlay needs for the longest labels
// (wrap.js, m1.md 5.4), and whether the words of the calibration page on the SteamVR dashboard fit above its middle panel.
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "vr.html"));
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrap, measure } = window.OpenUTWrap;
    const X = window.OpenUTText, C = X.words.calib;
    const m = (w, px, s) => measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, ""));
    const rows = [], vr = [], dash = [];
    const add = (what, need, have) => rows.push({ what, need: Math.ceil(need), have });

    // VR notice overlay (notify.md 2.1): only the notices that go into VR (1.1). Set 1: tails of 4, 5 and 13 characters.
    // Set 2: tails of 32 characters (the two made-up serials of window.html?s=j, and 32 times "W").
    const [SA, SB] = window.OpenUTLong32, SW = "W".repeat(32);
    const sets = [
      ["トラッカー5（…0001）", "トラッカー5（…A0001）", "トラッカー（…A0001）", "トラッカー5（…00XX0000A0001）"],
      [X.label({ hub: 1, tail: SA }), X.label({ tail: SB }), X.label({ hub: 99, tail: SW }), X.label({ tail: SW })],
    ];
    const HEAD = `700 52px ${fam}`, ACT = `400 44px ${fam}`, PW = 932;
    const height = (h, a) => 40 + 66 * h + (a ? 8 + 60 * a : 0) + 44;
    const kinds = [
      ["R4 Raised", (T, o) => X.notice("R4", "Raised", T, "", o)],
      ["R5 Raised", (T, o) => X.notice("R5", "Raised", T, "", o)],
      ["バッテリー", (T, o) => X.battery(T, o.pct)],
    ];
    for (const labels of sets) {
      vr.push(kinds.map(([name, make]) => {
        let worst = null;
        for (const T of labels) for (const more of [0, 99]) for (const wait of (name.startsWith("R5") ? [60, 90, 3599, 5400, 86399] : [60])) for (const pct of [5, 100]) {
          // A battery notice is not merged with others in the mockup's wording; it takes "（ほか{n}件）" the same way if merged.
          const n = make(T, { more, wait, pct });
          if (more && name === "バッテリー") n.headline += `|（ほか${more}件）`;
          const hl = wrap(n.headline, HEAD, PW), al = n.action ? wrap(n.action, ACT, PW) : [];
          const over = [...hl.map((l) => measure(HEAD, l)), ...al.map((l) => measure(ACT, l))].some((w) => w > PW);
          const c = { rule: name, h: hl.length, a: al.length, px: height(hl.length, al.length), over, ex: [...hl, "/", ...al].join(" ") };
          if (!worst || c.px > worst.px || c.over) worst = c;
        }
        return worst;
      }));
    }

    // Dashboard (notify.md 3.2): words 1088 wide; the heading and the line must end above the middle panel (top 288).
    const TW = 1280 - 64 - 64 - 44 - 20;
    const pages = [
      ["Needed", C.needed, C.hold], ["NeedsRecalibration", C.recal, C.hold],
      ["Calibrated", C.calibrated.headline, C.calibrated.action], ["Completed", C.completed.headline, C.completed.action],
      ["Collecting None", C.collecting.headline, C.collecting.None], ["Collecting OneAxis", C.collecting.headline, C.collecting.OneAxis],
      ["Collecting Ready", C.collecting.headline, C.collecting.Ready], ["Saving", C.collecting.headline, C.saving],
      ...Object.entries(C.reason).map(([k, a]) => [`Failed ${k}`, C.failed, a]),
      ["Failed SaveFailed（前の結果あり）", C.saveFailed, C.saveAction(true)], ["Failed SaveFailed（前の結果なし）", C.saveFailed, C.saveAction(false)],
    ];
    for (const [k, h, a] of pages) {
      const hl = wrap(h, `700 44px ${fam}`, TW), al = wrap(a, `400 30px ${fam}`, TW);
      dash.push({ k, h: hl.length, a: al.length, bottom: 56 + 56 * hl.length + 12 + 42 * al.length, ex: [...hl, "/", ...al].join(" ") });
    }
    for (const b of [C.start, C.again, C.stop]) add(`ダッシュボードのボタン「${b}」（40 ＋ 32 Bold ＋ 40）`, 40 + m(700, 32, b) + 40, 1280 - 128);
    return { rows, vr, dash };
  });
  console.log("| 確かめたこと | 要る幅・高さ | ある幅・高さ | 結果 |");
  console.log("|---|---|---|---|");
  for (const r of out.rows) console.log(`| ${r.what} | ${r.need} | ${r.have} | ${r.need <= r.have ? "OK" : "NG"} |`);
  for (const [i, set] of out.vr.entries()) {
    console.log("\n" + (i === 0 ? "VR: 末尾が 4〜13 文字" : "VR: 末尾が 32 文字"));
    console.log("| 案内 | 見出しの行数 | することの行数 | オーバーレイの高さ | 最も高くなる例（「/」の前が見出し） |");
    console.log("|---|---|---|---|---|");
    for (const r of set) console.log(`| ${r.rule} | ${r.h} | ${r.a || "—"} | ${r.px} | ${r.ex} |`);
  }
  const tallest = Math.max(...out.vr.flat().map((r) => r.px));
  const hm = (0.56 * tallest) / 1120, t = (10.6 * Math.PI) / 180;
  const deg = (Math.atan((0.28 - (hm / 2) * Math.cos(t)) / (1.5 + (hm / 2) * Math.sin(t))) * 180) / Math.PI;
  console.log(`\n最も高いオーバーレイ: 1120 × ${tallest}（0.56 m × ${hm.toFixed(2)} m）。上の端は視線の ${deg.toFixed(1)}° 下。RGBA ${(1120 * tallest * 4 / 1e6).toFixed(1)} MB`);
  console.log("\n| ダッシュボードの状態 | 見出しの行数 | することの行数 | 文字の下の端（288 より上） | 折り返した形 |");
  console.log("|---|---|---|---|---|");
  for (const d of out.dash) console.log(`| ${d.k} | ${d.h} | ${d.a} | ${d.bottom} | ${d.ex} |`);
  const bad = out.rows.filter((r) => r.need > r.have).map((r) => r.what)
    .concat(out.vr.flat().filter((r) => r.over).map((r) => "VR " + r.rule))
    .concat(out.dash.filter((d) => d.bottom > 288 - 24).map((d) => "dashboard " + d.k));
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  await browser.close();
})();
