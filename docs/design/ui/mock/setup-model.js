// Usage: node docs/design/ui/mock/setup-model.js <out.png>   Needs Playwright.
// Draws the tracker model of the scan (setup.md 4.3) in nine poses, each in the aim field (setup.html?s=pose), with a
// caption under each (shots/setup-model.png, for the owner and the implementer; setup.md 0). The captions are not part
// of the app. x, y: aim (deg, x left +, y up +); r: the tilt (deg, + turns the top to the right, seen from behind).
const { chromium } = require("playwright");
const path = require("path");

const POSES = [
  ["x=0&y=0", "正面（中心を決めたときの向き）"],
  ["x=0&y=90", "上に90度"],
  ["x=0&y=-90", "下に90度"],
  ["x=90&y=0", "左に90度"],
  ["x=-90&y=0", "右に90度"],
  ["x=-34&y=34", "右上に約50度"],
  ["x=0&y=0&r=30", "正面のまま、右に30度傾けた"],
  ["x=0&y=88&r=40", "上に90度、手首を40度ひねった"],
  ["x=18&y=-44&p=1", "ゆっくり動かしてください（灰色）"],
];

(async () => {
  const out = path.resolve(process.argv[2] || "setup-model.png");
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 2, viewport: { width: 1400, height: 900 } });
  const shots = [];
  for (const [p, caption] of POSES) {
    await page.goto("file://" + path.resolve(__dirname, "setup.html") + "?s=pose&px=320&" + p);
    await page.evaluate(() => document.fonts.ready);
    const png = await page.locator("#pose").screenshot();
    shots.push({ src: "data:image/png;base64," + png.toString("base64"), caption });
  }
  const cells = shots.map((x) => `<figure><img src="${x.src}"><figcaption>${x.caption}</figcaption></figure>`).join("");
  await page.setContent(`<!doctype html><html lang="ja"><head><meta charset="utf-8"><style>
    body { margin: 0; background: #0E1117; font-family: "Noto Sans JP", sans-serif; }
    main { display: grid; grid-template-columns: repeat(3, 345.6px); column-gap: 20px; padding: 12px; width: max-content; }
    figure { margin: 0; }
    img { display: block; width: 345.6px; }
    figcaption { height: 48px; display: grid; place-items: center; color: #C3CBD8; font-size: 18px; font-weight: 300; }
  </style></head><body><main>${cells}</main></body></html>`);
  await page.evaluate(() => document.fonts.ready);
  await page.locator("main").screenshot({ path: out });
  await browser.close();
  console.log("wrote", out);
})();
