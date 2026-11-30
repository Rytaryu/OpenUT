// The sounds of OpenUT (docs/design/ui/sound.md). One source for sound.js (renders the WAV files with Node) and
// sound.html (draws the score). Every sound is a few notes of one instrument, the "glass": a short tone of a glass rod
// struck with felt (sound.md 2). Times in seconds, pitches by name (sound.md 3: D major pentatonic only).
(function (root) {
  "use strict";
  // Equal temperament, A4 = 440 Hz. Only D, E, F#, A, B (sound.md 3).
  const NOTE = {
    D4: 293.66, E4: 329.63, A4: 440.0,
    D5: 587.33, E5: 659.26, Fs5: 739.99, A5: 880.0, B5: 987.77,
    D6: 1174.66, E6: 1318.51, Fs6: 1479.98, A6: 1760.0,
  };
  // The voice (sound.md 2.1). Partials of a free bar (1, 2.756, 5.404) and the octave (felt: warmth), each with its own
  // decay (a share of tau). bright scales the glass partials; oct sets the octave (lower notes need more of it, so that
  // small laptop speakers still carry them).
  const VOICE = {
    partials: [
      { ratio: 1.0, amp: 1.0, decay: 1.0 },
      { ratio: 2.0, amp: "oct", decay: 0.55 },
      { ratio: 2.756, amp: 0.16, decay: 0.32, glass: true },
      { ratio: 5.404, amp: 0.05, decay: 0.16, glass: true },
    ],
    glideCents: 25, glideTau: 0.012, // the strike: starts 25 cents sharp and settles in about 12 ms
    damperTau: 0.06, // the damper: from the note's damp time on, the tone dies within about 0.2 s (sound.md 2.1)
    felt: { level: -22, tau: 0.0025, bpRatio: 3.2, bpMax: 5500, q: 0.9 }, // the touch: a 2 to 3 ms band of noise
  };
  // The room (sound.md 2.2): small and bright, the same for every sound; only the send changes.
  const ROOM = { preDelay: 0.008, rt60: 0.45, delays: [0.0231, 0.0293, 0.0379, 0.0433], damp: 6500, hp: 250,
                 diffuse: [[0.0053, 0.6], [0.0017, 0.6]],
                 early: { L: [[0.007, 0.5], [0.013, 0.35], [0.019, 0.25]], R: [[0.009, 0.5], [0.015, 0.35], [0.021, 0.25]] } };
  // Defaults of a note: attack 4 ms, tau 0.1 s, velocity 1, bright 1, octave 0.22, damper at 2 x tau.
  const n = (t, p, o) => { const x = Object.assign({ t, p, att: 0.004, tau: 0.1, vel: 1, bright: 1, oct: 0.22 }, o || {}); if (x.damp == null) x.damp = 2 * x.tau; return x; };
  // Levels (sound.md 4): peak in dBFS after the mix. Three steps.
  const SMALL = -15, MID = -11, LARGE = -8;
  // The ladder of the marks: the n-th mark done in an area plays the n-th step (sound.md 5.1).
  const LADDER = ["D5", "E5", "Fs5", "A5", "B5", "D6", "E6"];

  const SOUNDS = {};
  LADDER.forEach((p, i) => {
    SOUNDS[`setup-mark-${i + 1}`] = { group: "setup", role: `印が済んだ（${i + 1}つ目）`, peak: SMALL, send: -20,
      notes: [n(0, p, { tau: 0.095, bright: 0.9 })] };
  });
  // The 8th mark ends the area: the ladder runs on to F#6 and A6 over a soft D5 (D major).
  SOUNDS["setup-area-done"] = { group: "setup", role: "エリアが済んだ（8つ目の印）", peak: LARGE, send: -14,
    notes: [n(0, "D5", { tau: 0.22, vel: 0.32, bright: 0.3 }), n(0, "Fs6", { tau: 0.16, vel: 0.8 }), n(0.07, "A6", { tau: 0.3, damp: 0.5 })] };
  // The start of an area: an open fifth, low and round. Neither glad nor sad: "now this".
  SOUNDS["setup-area-start"] = { group: "setup", role: "エリアが始まった", peak: MID, send: -16,
    notes: [n(0, "D4", { att: 0.007, tau: 0.26, bright: 0.35, oct: 0.45 }), n(0, "A4", { att: 0.007, tau: 0.26, vel: 0.55, bright: 0.35, oct: 0.3 })] };
  // Proposals and the rest of the family (sound.md 5.2, 5.3): not tied to an event yet.
  SOUNDS["done"] = { group: "family", role: "できた（大きな完了。例: トラッカーマップを保存した）", peak: LARGE, send: -12,
    notes: [n(0, "D5", { tau: 0.3 }), n(0.09, "A5", { tau: 0.32 }), n(0.18, "D6", { tau: 0.42, damp: 0.7 }), n(0.18, "D4", { att: 0.006, tau: 0.36, vel: 0.3, bright: 0.3, oct: 0.45, damp: 0.6 })] };
  SOUNDS["stop"] = { group: "family", role: "止まった（例: セットアップを止めた）", peak: LARGE, send: -16, lowpass: 3000,
    notes: [n(0, "A4", { att: 0.006, tau: 0.2, bright: 0.3, oct: 0.4 }), n(0.13, "E4", { att: 0.006, tau: 0.3, bright: 0.3, oct: 0.45, damp: 0.45 })] };
  SOUNDS["attention"] = { group: "family", role: "見てほしい（例: 電池が少ない）", peak: MID, send: -18,
    notes: [n(0, "E5", { tau: 0.11, bright: 0.6 }), n(0.14, "E5", { tau: 0.11, vel: 0.75, bright: 0.6 })] };
  SOUNDS["connect"] = { group: "family", role: "つながった", peak: SMALL, send: -18,
    notes: [n(0, "D5", { tau: 0.11, bright: 0.8 }), n(0.06, "A5", { tau: 0.22, bright: 0.8 })] };
  SOUNDS["disconnect"] = { group: "family", role: "切れた", peak: SMALL, send: -18,
    notes: [n(0, "A5", { tau: 0.11, bright: 0.45 }), n(0.08, "D5", { tau: 0.22, bright: 0.45, oct: 0.3 })] };

  const api = { NOTE, VOICE, ROOM, SOUNDS, LADDER, LEVELS: { SMALL, MID, LARGE }, SR: 48000 };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.OpenUTSound = api;
})(this);
