// Usage: node docs/design/ui/mock/setup-flow.js <out.png>   Needs Playwright.
// Draws steps 1 to 6 of setup.html side by side at half size, with a caption under each (shots/setup-flow.png, for the
// owner; setup.md 0). The captions are not part of the app.
const { chromium } = require("playwright");
const path = require("path");

const SCENES = [
  ["s1", "1. 選ぶ（ボタン 1 度目）"],
  ["s2", "2. 静止させる"],
  ["s3", "3. 部屋の中心で、中心を決める（ボタン 2 度目）"],
  ["s4i", "4. しゃがむ"],
  ["s4", "4. 低い位置: 上下左右に 2 回ずつ振る"],
  ["s4t", "4. 8 回済んだら、すぐに右へ 90 度（回るまで待つ）"],
  ["s5", "5. 高い位置: 同じことを 4 エリア"],
  ["s6d", "6. 結果のあと自動で保存"],
];

(async () => {
  const out = path.resolve(process.argv[2] || "setup-flow.png");
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1400, height: 900 } });
  const shots = [];
  for (const [s, caption] of SCENES) {
    await page.goto("file://" + path.resolve(__dirname, "setup.html") + "?s=" + s);
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(200);
    const png = await page.locator("#win").screenshot();
    shots.push({ src: "data:image/png;base64," + png.toString("base64"), caption });
  }
  const cells = shots.map((x) => `<figure><img src="${x.src}"><figcaption>${x.caption}</figcaption></figure>`).join("");
  await page.setContent(`<!doctype html><html lang="ja"><head><meta charset="utf-8"><style>
    body { margin: 0; background: #0E1117; font-family: "Noto Sans JP", sans-serif; }
    main { display: grid; grid-template-columns: 560px 560px; column-gap: 24px; padding: 12px; width: max-content; }
    figure { margin: 0; }
    img { display: block; width: 560px; }
    figcaption { height: 56px; display: grid; place-items: center; color: #C3CBD8; font-size: 22px; font-weight: 300; }
  </style></head><body><main>${cells}</main></body></html>`);
  await page.evaluate(() => document.fonts.ready);
  await page.locator("main").screenshot({ path: out });
  await browser.close();
  console.log("wrote", out);
})();
