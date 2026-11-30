// Usage: node docs/design/ui/mock/anim.js <out.gif> [fps]   Needs Playwright and ffmpeg.
// Draws setup.html?s=anim (one area of the low scan, simulated with the rules of the design; setup.md 0) frame by frame
// and joins the frames into a GIF. The band under the window is not part of the app: it says what the hand does and
// which sound plays.
const { chromium } = require("playwright");
const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

(async () => {
  const out = path.resolve(process.argv[2] || "setup-scan.gif");
  const fps = Number(process.argv[3] || 10);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "openut-anim-"));
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1300, height: 900 } });
  await page.goto("file://" + path.resolve(__dirname, "setup.html") + "?s=anim&t=0");
  await page.evaluate(() => document.fonts.ready);
  const end = await page.evaluate(() => window.__anim.end);
  const n = Math.ceil(end * fps) + 1;
  for (let i = 0; i < n; i++) {
    await page.evaluate((t) => window.__renderAt(t), i / fps);
    await page.locator("#shot").screenshot({ path: path.join(dir, `f${String(i).padStart(4, "0")}.png`) });
  }
  await browser.close();
  // One palette for the whole clip; no dithering, so the flat colours of the screen stay flat.
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", path.join(dir, "f%04d.png"),
    "-vf", "scale=896:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=64:stats_mode=full[p];[b][p]paletteuse=dither=none",
    "-loop", "0", out]);
  fs.rmSync(dir, { recursive: true, force: true });
  console.log("wrote", out, n, "frames");
})();
