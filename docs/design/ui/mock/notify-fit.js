// Usage: node docs/design/ui/mock/notify-fit.js   (prints the tables in notify.md 7). Needs Playwright.
// Measures, in the font of the mockups, how many lines the VR notice overlay needs for the longest labels
// (wrap.js, m1.md 5.4). The calibration page on the SteamVR dashboard is checked by its own PR (calib.md).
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
    const X = window.OpenUTText;
    const vr = [];

    // VR notice overlay (notify.md 2.1): only the notice that goes into VR (1.1; D-62), the low battery.
    // Set 1: tails of 4, 5 and 13 characters. Set 2: tails of 32 characters (the two made-up serials of
    // window.html?s=j, and 32 times "W").
    const [SA, SB] = window.OpenUTLong32, SW = "W".repeat(32);
    const sets = [
      ["トラッカー5（…0001）", "トラッカー5（…A0001）", "トラッカー（…A0001）", "トラッカー5（…00XX0000A0001）"],
      [X.label({ hub: 1, tail: SA }), X.label({ tail: SB }), X.label({ hub: 99, tail: SW }), X.label({ tail: SW })],
    ];
    const HEAD = `700 52px ${fam}`, ACT = `400 44px ${fam}`, PW = 932;
    const height = (h, a) => 40 + 66 * h + (a ? 8 + 60 * a : 0) + 44;
    const kinds = [["バッテリー", (T, o) => X.battery(T, o.pct, o.more)]];
    for (const labels of sets) {
      vr.push(kinds.map(([name, make]) => {
        let worst = null;
        for (const T of labels) for (const more of [0, 99]) for (const pct of [5, 100]) {
          const n = make(T, { more, pct });
          const hl = wrap(n.headline, HEAD, PW), al = n.action ? wrap(n.action, ACT, PW) : [];
          const over = [...hl.map((l) => measure(HEAD, l)), ...al.map((l) => measure(ACT, l))].some((w) => w > PW);
          const c = { rule: name, h: hl.length, a: al.length, px: height(hl.length, al.length), over, ex: [...hl, "/", ...al].join(" ") };
          if (!worst || c.px > worst.px || c.over) worst = c;
        }
        return worst;
      }));
    }

    return { vr };
  });
  for (const [i, set] of out.vr.entries()) {
    console.log(i === 0 ? "VR: 末尾が 4〜13 文字" : "\nVR: 末尾が 32 文字");
    console.log("| 案内 | 見出しの行数 | することの行数 | オーバーレイの高さ | 最も高くなる例（「/」の前が見出し） |");
    console.log("|---|---|---|---|---|");
    for (const r of set) console.log(`| ${r.rule} | ${r.h} | ${r.a || "—"} | ${r.px} | ${r.ex} |`);
  }
  const tallest = Math.max(...out.vr.flat().map((r) => r.px));
  const hm = (0.56 * tallest) / 1120, t = (10.6 * Math.PI) / 180;
  const deg = (Math.atan((0.28 - (hm / 2) * Math.cos(t)) / (1.5 + (hm / 2) * Math.sin(t))) * 180) / Math.PI;
  console.log(`\n最も高いオーバーレイ: 1120 × ${tallest}（0.56 m × ${hm.toFixed(2)} m）。上の端は視線の ${deg.toFixed(1)}° 下。RGBA ${(1120 * tallest * 4 / 1e6).toFixed(1)} MB`);
  const bad = out.vr.flat().filter((r) => r.over).map((r) => "VR " + r.rule);
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  await browser.close();
})();
