// Usage: node docs/design/ui/mock/calib-gif.js <out.gif>   Needs Playwright and ffmpeg.
// Draws the scripted run of calib.js (calib.md 4.2) at 10 frames a second, the rate the dashboard would redraw at
// most (calib.md 3.2), and joins the frames into a GIF that loops.
const { chromium } = require("playwright");
const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

(async () => {
  const out = path.resolve(process.argv[2] || "calib-run.gif");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "calib-gif-"));
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 900, height: 700 } });
  const html = "file://" + path.resolve(__dirname, "dashboard.html");
  const FPS = 10, END = 25.0;
  // Hold the last frame a little longer before the loop starts again.
  const times = [];
  for (let i = 0; i < END * FPS; i++) times.push(i / FPS);
  for (let i = 0; i < 10; i++) times.push(END - 0.05);
  for (const [i, t] of times.entries()) {
    await page.goto(`${html}?s=play&t=${t.toFixed(2)}`);
    if (i === 0) await page.evaluate(() => document.fonts.ready);
    await page.locator("#shot").screenshot({ path: path.join(dir, `f${String(i).padStart(4, "0")}.png`) });
  }
  await browser.close();
  const input = ["-framerate", String(FPS), "-i", path.join(dir, "f%04d.png")];
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", ...input, "-vf", "palettegen=max_colors=96:stats_mode=full", path.join(dir, "pal.png")]);
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", ...input, "-i", path.join(dir, "pal.png"),
    "-lavfi", "paletteuse=dither=none", "-loop", "0", out]);
  fs.rmSync(dir, { recursive: true });
  console.log("wrote", out, `${times.length} frames, ${(fs.statSync(out).size / 1e6).toFixed(2)} MB`);
})();
