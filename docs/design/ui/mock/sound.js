// Usage: node docs/design/ui/mock/sound.js [<outdir>]   (default: docs/design/ui/sound). No packages needed.
// Renders every sound of sound-recipes.js to a WAV file (48 kHz, 16 bit, stereo; sound.md 6) and prints the table of
// sound.md 5 (length, peak, loudest 50 ms). The output is the same on every run: the noise comes from a fixed seed.
// Also used by anim.js (require), to lay the sounds on the timeline of the scan animation.
"use strict";
const fs = require("fs");
const path = require("path");
const R = require("./sound-recipes.js");
const SR = R.SR;

// ---------- filters ----------
function biquad(kind, fc, q) {
  // RBJ cookbook. kind: "hp", "lp", "bp" (constant 0 dB peak).
  const w = (2 * Math.PI * fc) / SR, c = Math.cos(w), a = Math.sin(w) / (2 * q);
  let b0, b1, b2;
  if (kind === "hp") { b0 = (1 + c) / 2; b1 = -(1 + c); b2 = (1 + c) / 2; }
  else if (kind === "lp") { b0 = (1 - c) / 2; b1 = 1 - c; b2 = (1 - c) / 2; }
  else { b0 = a; b1 = 0; b2 = -a; }
  const a0 = 1 + a, a1 = -2 * c, a2 = 1 - a;
  return { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 };
}
function filter(x, k) {
  const y = new Float64Array(x.length);
  let x1 = 0, x2 = 0, y1 = 0, y2 = 0;
  for (let i = 0; i < x.length; i++) {
    const v = k.b0 * x[i] + k.b1 * x1 + k.b2 * x2 - k.a1 * y1 - k.a2 * y2;
    x2 = x1; x1 = x[i]; y2 = y1; y1 = v; y[i] = v;
  }
  return y;
}
// A fixed pseudo-random source (xorshift32), so that the files do not change between runs.
function rng(seed) {
  let s = seed >>> 0 || 1;
  return () => { s ^= s << 13; s >>>= 0; s ^= s >>> 17; s ^= s << 5; s >>>= 0; return s / 4294967296 * 2 - 1; };
}

// ---------- the voice (sound.md 2.1) ----------
function addNote(out, note, seed) {
  const V = R.VOICE, f0 = R.NOTE[note.p];
  if (!f0) throw new Error("not in the pitch set: " + note.p);
  const n0 = Math.round(note.t * SR), len = Math.ceil((note.damp + V.damperTau * 12) * SR);
  const g = Math.pow(2, V.glideCents / 1200) - 1;
  for (const P of V.partials) {
    const amp = (P.amp === "oct" ? note.oct : P.amp) * (P.glass ? note.bright : 1);
    if (!amp || f0 * P.ratio > 16000) continue;
    const tau = note.tau * P.decay;
    let ph = 0;
    for (let i = 0; i < len && n0 + i < out.length; i++) {
      const t = i / SR;
      ph += (2 * Math.PI * f0 * P.ratio * (1 + g * Math.exp(-t / V.glideTau))) / SR;
      const att = t < note.att ? 0.5 - 0.5 * Math.cos((Math.PI * t) / note.att) : 1;
      const dmp = t > note.damp ? Math.exp(-(t - note.damp) / V.damperTau) : 1;
      out[n0 + i] += note.vel * amp * att * Math.exp(-t / tau) * dmp * Math.sin(ph);
    }
  }
  // The felt: a short band of noise at the strike, about 3 times the pitch.
  const F = V.felt, r = rng(seed), m = Math.ceil(F.tau * 10 * SR), ns = new Float64Array(m);
  for (let i = 0; i < m; i++) { const t = i / SR; ns[i] = r() * Math.min(1, t / 0.0005) * Math.exp(-t / F.tau); }
  const bp = filter(ns, biquad("bp", Math.min(F.bpMax, f0 * F.bpRatio), F.q));
  const lv = Math.pow(10, F.level / 20) * note.vel * 4; // the band-pass takes about 12 dB off white noise
  for (let i = 0; i < m && n0 + i < out.length; i++) out[n0 + i] += lv * bp[i];
}

// ---------- the room (sound.md 2.2): early reflections and a 4-line feedback delay network ----------
function room(dry, sendDb) {
  const M = R.ROOM, N = dry.length, L = new Float64Array(N), Rr = new Float64Array(N);
  const send = Math.pow(10, sendDb / 20);
  // Two allpass diffusers smear the input, so that the short delay lines do not ring like a metal tube.
  let x = filter(dry, biquad("hp", M.hp, 0.707));
  for (const [d, g] of M.diffuse) {
    const k = Math.round(d * SR), y = new Float64Array(N);
    for (let i = 0; i < N; i++) { const xd = i >= k ? x[i - k] : 0, yd = i >= k ? y[i - k] : 0; y[i] = -g * x[i] + xd + g * yd; }
    x = y;
  }
  const pre = Math.round(M.preDelay * SR);
  for (const [ch, taps] of [[L, M.early.L], [Rr, M.early.R]])
    for (const [d, gn] of taps) { const k = Math.round(d * SR); for (let i = k; i < N; i++) ch[i] += send * gn * x[i - k]; }
  const D = M.delays.map((d) => Math.round(d * SR)), bufs = D.map((d) => new Float64Array(d)), idx = [0, 0, 0, 0];
  const gains = D.map((d) => Math.pow(10, (-3 * d) / (M.rt60 * SR))), lp = [0, 0, 0, 0];
  const a = 1 - Math.exp((-2 * Math.PI * M.damp) / SR);
  for (let i = 0; i < N; i++) {
    const inp = i >= pre ? x[i - pre] * send * 0.5 : 0;
    const o = bufs.map((b, j) => b[idx[j]]);
    for (let j = 0; j < 4; j++) lp[j] += a * (o[j] - lp[j]);
    const s = (lp[0] + lp[1] + lp[2] + lp[3]) / 2; // Householder: I - (2/N) 11^T, N = 4
    for (let j = 0; j < 4; j++) { bufs[j][idx[j]] = inp + gains[j] * (lp[j] - s); idx[j] = (idx[j] + 1) % D[j]; }
    L[i] += o[0] + o[2]; Rr[i] += o[1] + o[3];
  }
  return [L, Rr];
}

// ---------- one sound ----------
function render(name) {
  const S = R.SOUNDS[name];
  if (!S) throw new Error("no such sound: " + name);
  const end = Math.max(...S.notes.map((x) => x.t + x.damp + R.VOICE.damperTau * 12)) + 0.8;
  let dry = new Float64Array(Math.ceil(end * SR));
  S.notes.forEach((x, i) => addNote(dry, x, 0x9e3779b9 ^ (i * 7919 + name.length * 104729)));
  if (S.lowpass) dry = filter(dry, biquad("lp", S.lowpass, 0.707));
  const [rl, rr] = room(dry, S.send);
  const hp = biquad("hp", 120, 0.707);
  let L = filter(dry.map((v, i) => v + rl[i]), hp), Rr = filter(dry.map((v, i) => v + rr[i]), hp);
  // Peak to the level of the sound (sound.md 4).
  let pk = 0;
  for (let i = 0; i < L.length; i++) pk = Math.max(pk, Math.abs(L[i]), Math.abs(Rr[i]));
  const k = Math.pow(10, S.peak / 20) / pk;
  // Cut where the tail stays under -60 dBFS, with a 15 ms fade (no click at the end).
  const floor = Math.pow(10, -60 / 20);
  let last = 0;
  for (let i = 0; i < L.length; i++) if (Math.abs(L[i] * k) > floor || Math.abs(Rr[i] * k) > floor) last = i;
  const n = Math.min(L.length, last + Math.round(0.015 * SR)), fade = Math.round(0.015 * SR);
  const outL = new Float64Array(n), outR = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const f = i > n - fade ? 0.5 + 0.5 * Math.cos((Math.PI * (i - (n - fade))) / fade) : 1;
    outL[i] = L[i] * k * f; outR[i] = Rr[i] * k * f;
  }
  return [outL, outR];
}

// ---------- files ----------
function wav(L, Rr) {
  // 16-bit PCM, stereo, with triangular dither from the fixed source.
  const n = L.length, buf = Buffer.alloc(44 + n * 4), r = rng(12345);
  buf.write("RIFF", 0); buf.writeUInt32LE(36 + n * 4, 4); buf.write("WAVE", 8); buf.write("fmt ", 12);
  buf.writeUInt32LE(16, 16); buf.writeUInt16LE(1, 20); buf.writeUInt16LE(2, 22); buf.writeUInt32LE(SR, 24);
  buf.writeUInt32LE(SR * 4, 28); buf.writeUInt16LE(4, 32); buf.writeUInt16LE(16, 34); buf.write("data", 36); buf.writeUInt32LE(n * 4, 40);
  const q = (v) => Math.max(-32768, Math.min(32767, Math.round(v * 32767 + (r() + r()) * 0.5)));
  for (let i = 0; i < n; i++) { buf.writeInt16LE(q(L[i]), 44 + i * 4); buf.writeInt16LE(q(Rr[i]), 46 + i * 4); }
  return buf;
}
function stats(L, Rr) {
  let pk = 0, win = 0, best = 0, acc = 0;
  const w = Math.round(0.05 * SR);
  for (let i = 0; i < L.length; i++) {
    pk = Math.max(pk, Math.abs(L[i]), Math.abs(Rr[i]));
    acc += (L[i] * L[i] + Rr[i] * Rr[i]) / 2;
    if (i >= w) acc -= (L[i - w] * L[i - w] + Rr[i - w] * Rr[i - w]) / 2;
    win = Math.sqrt(Math.max(0, acc) / w); best = Math.max(best, win);
  }
  const db = (v) => (20 * Math.log10(v)).toFixed(1);
  return { ms: Math.round((L.length / SR) * 1000), peak: db(pk), rms: db(best) };
}
// A mix of sounds at given times (anim.js): items [{name, t}], total length in seconds.
function timeline(items, seconds) {
  const n = Math.ceil(seconds * SR), L = new Float64Array(n), Rr = new Float64Array(n);
  for (const it of items) {
    const [a, b] = render(it.name), o = Math.round(it.t * SR);
    for (let i = 0; i < a.length && o + i < n; i++) { L[o + i] += a[i]; Rr[o + i] += b[i]; }
  }
  return [L, Rr];
}
module.exports = { render, wav, stats, timeline };

if (require.main === module) {
  const out = path.resolve(process.argv[2] || path.join(__dirname, "..", "sound"));
  fs.mkdirSync(out, { recursive: true });
  console.log("| ファイル | 役 | 長さ | 最大 | 最も大きい 50 ミリ秒 |\n|---|---|---|---|---|");
  for (const name of Object.keys(R.SOUNDS)) {
    const [L, Rr] = render(name), s = stats(L, Rr);
    fs.writeFileSync(path.join(out, name + ".wav"), wav(L, Rr));
    console.log(`| \`${name}.wav\` | ${R.SOUNDS[name].role} | ${s.ms} ミリ秒 | ${s.peak} dBFS | ${s.rms} dBFS |`);
  }
}
