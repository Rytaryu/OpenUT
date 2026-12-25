// Usage: node docs/design/ui/mock/lang-names.js   (writes docs/design/ui/icons/lang-*.png). Needs Playwright.
// The names of the languages for the choices of the settings (languages.md 2; localization.md 4.4; #1179): each name in
// its own script, 14 px Regular in a line of 20, white on transparent, so the app can tint it. One file per scale of
// Windows, named by its height in pixels. The width in logical pixels is a multiple of 4, so it is a whole number of
// pixels at every scale. Drawn with Noto Sans CJK (SIL OFL 1.1; fonts-noto-cjk), the face of each language's region.
// To add a language, add a line to NAMES.
const { chromium } = require("playwright");
const fs = require("fs");
const path = require("path");

const NAMES = [
  ["ja", "日本語", "Noto Sans CJK JP"],
  ["en", "English", "Noto Sans CJK JP"],
  ["zh-Hans", "简体中文", "Noto Sans CJK SC"],
  ["zh-Hant", "繁體中文", "Noto Sans CJK TC"],
  ["ko", "한국어", "Noto Sans CJK KR"],
];
const HEIGHTS = [20, 25, 30, 35, 40, 50, 60, 80]; // 100, 125, 150, 175, 200, 250, 300, 400 %

(async () => {
  const out = path.join(__dirname, "..", "icons");
  const browser = await chromium.launch();
  for (const h of HEIGHTS) {
    const page = await browser.newPage({ deviceScaleFactor: h / 20, viewport: { width: 400, height: 200 } });
    for (const [lang, name, font] of NAMES) {
      await page.setContent(`<body style="margin:0;background:transparent"><span id="n" lang="${lang}" style="position:absolute;left:0;top:0;` +
        `font:400 14px/20px '${font}';color:#fff;white-space:nowrap;-webkit-font-smoothing:antialiased">${name}</span></body>`);
      await page.evaluate(() => document.fonts.ready);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("DOM.enable");
      await cdp.send("CSS.enable");
      const { root } = await cdp.send("DOM.getDocument", { depth: -1 });
      const { nodeId } = await cdp.send("DOM.querySelector", { nodeId: root.nodeId, selector: "#n" });
      const { fonts } = await cdp.send("CSS.getPlatformFontsForNode", { nodeId });
      if (fonts.some((f) => f.familyName !== font)) throw new Error(`${name}: drawn with ${fonts.map((f) => f.familyName)}, not ${font}`);
      const w = await page.evaluate(() => document.getElementById("n").getBoundingClientRect().width);
      const width = Math.ceil(w / 4) * 4;
      const file = `lang-${lang}-${h}.png`;
      await page.screenshot({ path: path.join(out, file), clip: { x: 0, y: 0, width, height: 20 }, omitBackground: true });
      if (h === 20) console.log(lang, name, "text", w.toFixed(2), "image", width, "x 20");
    }
    await page.close();
  }
  await browser.close();
  let sum = 0;
  for (const f of fs.readdirSync(out).filter((f) => f.startsWith("lang-"))) {
    const b = fs.readFileSync(path.join(out, f));
    sum += b.length;
    const h = Number(f.match(/-(\d+)\.png$/)[1]);
    if (b.readUInt32BE(20) !== h || b[25] !== 6) throw new Error(`${f}: ${b.readUInt32BE(16)} x ${b.readUInt32BE(20)}, colour type ${b[25]}`);
  }
  console.log("total bytes", sum);
})();
