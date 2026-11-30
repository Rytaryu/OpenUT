// Usage: node docs/design/ui/mock/anim.js <out.gif> [<out.mp4>]   Needs Playwright and ffmpeg.
// Draws setup.html?s=anim (one area of the low scan, simulated with the rules of the design; setup.md 0) frame by frame
// and joins the frames into a GIF (10 frames a second). With <out.mp4>, also writes the same clip at 20 frames a second
// with the sounds of sound.js laid on it at the times the screen gives (sound.md 5.1). The band under the window is not
// part of the app: it says what the hand does and which sound plays.
const { chromium } = require("playwright");
const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const sound = require("./sound.js");

(async () => {
  const gif = path.resolve(process.argv[2] || "setup-scan.gif");
  const mp4 = process.argv[3] ? path.resolve(process.argv[3]) : null;
  const fps = 20;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "openut-anim-"));
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1300, height: 900 } });
  await page.goto("file://" + path.resolve(__dirname, "setup.html") + "?s=anim&t=0");
  await page.evaluate(() => document.fonts.ready);
  const anim = await page.evaluate(() => window.__anim);
  const n = Math.ceil(anim.end * fps) + 1;
  for (let i = 0; i < n; i++) {
    await page.evaluate((t) => window.__renderAt(t), i / fps);
    await page.locator("#shot").screenshot({ path: path.join(dir, `f${String(i).padStart(4, "0")}.png`) });
  }
  await browser.close();
  // GIF: every other frame; one palette for the whole clip; no dithering, so the flat colours of the screen stay flat.
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", path.join(dir, "f%04d.png"),
    "-vf", "fps=10,scale=896:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=64:stats_mode=full[p];[b][p]paletteuse=dither=none",
    "-loop", "0", gif]);
  console.log("wrote", gif);
  if (mp4) {
    const [L, R] = sound.timeline(anim.sounds, n / fps + 0.5);
    const wav = path.join(dir, "a.wav");
    fs.writeFileSync(wav, sound.wav(L, R));
    execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", path.join(dir, "f%04d.png"), "-i", wav,
      "-vf", "scale=1120:-2:flags=lanczos,format=yuv420p", "-c:v", "libx264", "-preset", "slow", "-crf", "26", "-tune", "animation",
      "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", mp4]);
    console.log("wrote", mp4, anim.sounds.map((x) => `${x.name}@${x.t}`).join(" "));
  }
  fs.rmSync(dir, { recursive: true, force: true });
})();
