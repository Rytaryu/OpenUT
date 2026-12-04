// Usage: node docs/design/ui/mock/brand-export.js   Needs Playwright (and Noto Sans JP for the pictures; m1.md 0).
// Writes the logo files and the README pictures (docs/design/ui/brand/), the comparison of the candidates and the
// README previews (docs/design/ui/shots/brand-*.png), and prints the contrast table of brand.md 3.2.
// The README previews use the snippet in brand.md 5 as it is written there, so what is checked is what is copied.
const { chromium } = require("playwright");
const fs = require("fs");
const path = require("path");
const B = require("./brand.js");

const UI = path.resolve(__dirname, "..");
const OUT = path.join(UI, "brand");
const SHOTS = path.join(UI, "shots");
const C = B.COLORS;
const PICK = "c1"; // the candidate put in brand/ (brand.md 2.2). brand.html ?set=2 marks the same one

// The files of brand.md 1. "on-light" is for light grounds, "on-dark" for dark grounds.
const VARIANTS = { "on-light": [C.markOnLight, C.inkOnLight], "on-dark": [C.markOnDark, C.inkOnDark] };

// WCAG 2 contrast.
function lum(hex) {
  const n = parseInt(hex.slice(1), 16);
  const ch = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2];
}
const ratio = (a, b) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

async function svgPng(page, svg, w, h, file) {
  await page.setViewportSize({ width: Math.max(w, 64) + 16, height: Math.max(h, 64) + 16 });
  await page.setContent(`<html><body style="margin:0;background:transparent">${svg}</body></html>`);
  await page.locator("svg").screenshot({ path: file, omitBackground: true });
}

// The snippet of brand.md 5: the html block after the "readme-snippet" comment.
function snippet() {
  const md = fs.readFileSync(path.join(UI, "brand.md"), "utf8");
  const at = md.indexOf("<!-- readme-snippet -->");
  const m = at < 0 ? null : md.slice(at).match(/```html\n([\s\S]*?)```/);
  if (!m) throw new Error("brand.md: the readme-snippet block was not found");
  return m[1];
}

(async () => {
  fs.mkdirSync(OUT, { recursive: true });
  const browser = await chromium.launch();

  // 1. The logo files (brand.md 1).
  {
    const page = await browser.newPage({ deviceScaleFactor: 1 });
    const box = B.lockupBox();
    for (const [v, [mark, ink]] of Object.entries(VARIANTS)) {
      const sym = B.symbol(PICK, mark), logo = B.lockup(PICK, mark, ink);
      fs.writeFileSync(path.join(OUT, `openut-symbol-${v}.svg`), sym + "\n");
      fs.writeFileSync(path.join(OUT, `openut-logo-${v}.svg`), logo + "\n");
      for (const n of [16, 32, 512]) {
        await svgPng(page, B.symbol(PICK, mark, n), n, n, path.join(OUT, `openut-symbol-${v}-${n}.png`));
      }
      const w = 1200, h = Math.round((box.H / box.W) * w);
      await svgPng(page, B.lockup(PICK, mark, ink).replace("<svg ", `<svg width="${w}" height="${h}" `), w, h,
        path.join(OUT, `openut-logo-${v}.png`));
    }
    await page.close();
  }

  // 2. The README pictures (brand.md 4): the mockups, on a transparent ground, with the window's 1 px edge.
  {
    const page = await browser.newPage({ deviceScaleFactor: 2, viewport: { width: 1400, height: 1000 } });
    const clear = "html, body { background: transparent !important; } body { padding: 8px !important; }";
    const grab = async (url, sel, css, file) => {
      await page.goto("file://" + path.join(__dirname, url));
      await page.addStyleTag({ content: clear + css });
      await page.evaluate(() => document.fonts.ready);
      await page.waitForTimeout(300);
      const r = await page.locator(sel).first().boundingBox();
      await page.screenshot({ path: file, omitBackground: true, clip: { x: r.x - 1, y: r.y - 1, width: r.width + 2, height: r.height + 2 } });
    };
    await grab("window.html?s=readme", "#win", "", path.join(OUT, "readme-window.png"));
    await grab("dashboard.html?s=count", ".dash",
      "#shot { background: transparent !important; padding: 0 !important; } .dash { box-shadow: 0 0 0 1px #2A303B; }",
      path.join(OUT, "readme-calibration.png"));
    await page.close();
  }

  // 3. The candidates side by side (brand.md 2): the first round (A to C) and the second (C and C1 to C3).
  // deviceScaleFactor 1: the 16 px column is real pixels.
  for (const [set, file] of [[1, "brand-candidates.png"], [2, "brand-candidates-c.png"]]) {
    const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1600, height: 900 } });
    await page.goto("file://" + path.join(__dirname, `brand.html?set=${set}`));
    await page.waitForSelector("body[data-ready]");
    await page.evaluate(() => document.fonts.ready);
    await page.addStyleTag({ content: "body { display: inline-block; }" });
    await page.locator("body").screenshot({ path: path.join(SHOTS, file) });
    await page.close();
  }

  // 4. The README previews (brand.md 5): the snippet as GitHub would show it, light and dark, 830 and 400 wide.
  {
    const html = snippet().replace(/(src|srcset)="(?!https?:)([^"]+)"/g, (m, a, p) => `${a}="../../../../${p}"`);
    for (const w of [830, 400]) {
      const pics = [];
      for (const scheme of ["light", "dark"]) {
        const page = await browser.newPage({ deviceScaleFactor: 2, viewport: { width: w + 32, height: 900 }, colorScheme: scheme });
        await page.goto("file://" + path.join(__dirname, `readme-preview.html?w=${w}`));
        await page.evaluate((h) => { document.getElementById("md").innerHTML = h; }, html);
        await page.waitForFunction(() => [...document.images].every((i) => i.complete && i.naturalWidth > 0 && i.currentSrc));
        await page.evaluate(() => document.fonts.ready);
        await page.waitForTimeout(200);
        pics.push((await page.locator("body").screenshot()).toString("base64"));
        await page.close();
      }
      const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 2400, height: 900 } });
      await page.setContent(`<body style="margin:0;background:#E3E6EB"><div id="x" style="display:inline-flex;gap:16px;padding:16px;align-items:flex-start;background:#E3E6EB">` +
        pics.map((b) => `<img src="data:image/png;base64,${b}" style="display:block">`).join("") + `</div></body>`);
      await page.waitForFunction(() => [...document.images].every((i) => i.complete));
      await page.locator("#x").screenshot({ path: path.join(SHOTS, `brand-readme-${w}.png`) });
      await page.close();
    }
  }
  await browser.close();

  // 5. The contrast table (brand.md 3.2).
  const grounds = { "GitHub ライト": "#ffffff", "GitHub ダーク": "#0d1117", "GitHub ダーク（ディム）": "#212830", "GitHub ダーク（高コントラスト）": "#010409" };
  const pairs = [["markOnLight", C.markOnLight], ["markOnDark", C.markOnDark], ["inkOnLight", C.inkOnLight], ["inkOnDark", C.inkOnDark]];
  console.log("| 色 | " + Object.keys(grounds).join(" | ") + " |");
  console.log("|---|" + Object.keys(grounds).map(() => "---").join("|") + "|");
  for (const [name, hex] of pairs) {
    console.log(`| \`${name}\` \`${hex}\` | ` + Object.values(grounds).map((g) => ratio(hex, g).toFixed(2)).join(" | ") + " |");
  }
  for (const f of fs.readdirSync(OUT).sort()) console.log("wrote", path.join("brand", f), fs.statSync(path.join(OUT, f)).size, "bytes");
})();
