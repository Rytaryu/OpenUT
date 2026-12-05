// Usage: node docs/design/ui/mock/anim.js <out.gif> [<out.mp4>] [<scene>]   Needs Playwright and ffmpeg.
// Draws setup.html?s=anim (one area of the low scan, simulated with the rules of the design; setup.md 0) frame by frame
// (<scene> "lost": setup.html?s=lost, the position lost and back during the scan; setup.md 2.5)
// and joins the frames into a GIF (10 frames a second). With <out.mp4>, also writes the same clip at 20 frames a second
// with the WAV files of ../sound/ laid on it at the times the screen gives (sound.md 4), mixed by ffmpeg without changing
// their level. The band under the window is not part of the app: it says what the hand does and which sound plays.
const { chromium } = require("playwright");
const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

(async () => {
  const gif = path.resolve(process.argv[2] || "setup-scan.gif");
  const mp4 = process.argv[3] ? path.resolve(process.argv[3]) : null;
  const scene = process.argv[4] || "anim";
  const fps = 20;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "openut-anim-"));
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1300, height: 900 } });
  await page.goto("file://" + path.resolve(__dirname, "setup.html") + `?s=${scene}&t=0`);
  await page.evaluate(() => document.fonts.ready);
  const anim = await page.evaluate(() => window.__anim);
  const n = Math.ceil(anim.end * fps) + 1;
  for (let i = 0; i < n; i++) {
    await page.evaluate((t) => window.__renderAt(t), i / fps);
    await page.locator("#shot").screenshot({ path: path.join(dir, `f${String(i).padStart(4, "0")}.png`) });
  }
  await browser.close();
  // GIF: every other frame; one palette for the whole clip (128 colours, for the shaded faces of the tracker model);
  // no dithering, so the flat colours of the screen stay flat.
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", path.join(dir, "f%04d.png"),
    "-vf", "fps=10,scale=896:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128:stats_mode=full[p];[b][p]paletteuse=dither=none",
    "-loop", "0", gif]);
  console.log("wrote", gif);
  if (mp4) {
    // One input per sound, delayed to its time; amix with normalize=0 adds them as they are (no level change).
    const ins = [], parts = [];
    anim.sounds.forEach((x, i) => {
      ins.push("-i", path.resolve(__dirname, "..", "sound", x.name + ".wav"));
      const ms = Math.round(x.t * 1000);
      parts.push(`[${i}:a]adelay=${ms}|${ms}[a${i}]`);
    });
    const wav = path.join(dir, "a.wav");
    execFileSync("ffmpeg", ["-y", "-loglevel", "error", ...ins, "-filter_complex",
      parts.join(";") + ";" + anim.sounds.map((x, i) => `[a${i}]`).join("") +
      `amix=inputs=${anim.sounds.length}:normalize=0:duration=longest,apad=whole_dur=${(n / fps + 0.5).toFixed(2)}`,
      "-ar", "48000", "-c:a", "pcm_s24le", wav]);
    execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", path.join(dir, "f%04d.png"), "-i", wav,
      "-vf", "scale=1120:-2:flags=lanczos,format=yuv420p", "-c:v", "libx264", "-preset", "slow", "-crf", "26", "-tune", "animation",
      "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", mp4]);
    console.log("wrote", mp4, anim.sounds.map((x) => `${x.name}@${x.t}`).join(" "));
  }
  fs.rmSync(dir, { recursive: true, force: true });
})();
