// Usage: node docs/design/ui/mock/estimate-cue-anim.js <out.mp4>   Needs Playwright and ffmpeg.
// Draws estimate-cue.html?s=anim (the hand over the camera: lost, the lost sound after 2 s, the hand off, back; sound.md
// 4.2, loss-estimation.md 17.1) frame by frame with a playhead, and lays the WAV files of ../sound/ on it at the times
// the figure gives, mixed by ffmpeg without changing their level (as anim.js does for the setup). The times are an
// example: how long a tracker takes to lose and to regain tracking is not known yet (loss-estimation.md 12).
const { chromium } = require("playwright");
const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

(async () => {
  const mp4 = path.resolve(process.argv[2] || "estimate-cue.mp4");
  const fps = 20;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "openut-cue-"));
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1, viewport: { width: 1400, height: 600 } });
  await page.goto("file://" + path.resolve(__dirname, "estimate-cue.html") + "?s=anim&t=0");
  await page.evaluate(() => document.fonts.ready);
  const anim = await page.evaluate(() => window.__anim);
  const n = Math.round(anim.end * fps) + 1;
  for (let i = 0; i < n; i++) {
    await page.evaluate((t) => window.__renderAt(t), i / fps);
    await page.locator("#anim").screenshot({ path: path.join(dir, `f${String(i).padStart(4, "0")}.png`) });
  }
  await browser.close();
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
    "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p", "-c:v", "libx264", "-preset", "slow", "-crf", "26", "-tune", "animation",
    "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", mp4]);
  console.log("wrote", mp4, anim.sounds.map((x) => `${x.name}@${x.t}`).join(" "));
  fs.rmSync(dir, { recursive: true, force: true });
})();
