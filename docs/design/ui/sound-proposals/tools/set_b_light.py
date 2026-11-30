"""Proposal B v3 — "Light" (光と空気): synthesized, airy and glassy, made for a headset. In F (Lydian colour).

Idea: OpenUT lives between the room and VR. Its sounds are light passing through glass and air.
Version 3 (after the owner's spectrogram comparison: v2 was one sine-like line and a few harmonics):
- glass voices: an FM carrier plus the inharmonic modes of a struck glass bar, three unison voices spread a few
  cents and across the stereo field, so each partial becomes a band instead of a line
- a real FM synthesizer under every tone (Yamaha TX81Z "Clavisynth" and "FM Piano", recorded in VCSL, CC0):
  its many partials and its converter grain fill the middle
- pitched breath: noise through narrow band-passes on the harmonics of the note, between the partials
- weight: a soft low pulse that drops into F (felt more than heard), like the low end of the Meta FirstHand taps
- the strike: a short click of noise and a puff of air up to 16 kHz
- the bus: parallel saturation and parallel compression, then a dense plate (and a hall for the big moments)
Rhythm: one success = one hit. Two-note sounds are "ta-taan": an eighth note then a quarter note at
quarter = 240 BPM (eighth = 125 ms).
"""
import sys, json
import numpy as np
import pedalboard as pb
import sfxkit as k

OUT = sys.argv[1] if len(sys.argv) > 1 else '../B'
SR = k.SR
EIGHTH = 0.125
SIXTEENTH = EIGHTH / 2


def ph(freq):
    return 2 * np.pi * np.cumsum(freq) / SR


def glass_tone(note, sec=0.5, voices=3, spread=9.0, ratio=3.5, index=1.6, index_tau=0.025, amp_tau=0.14,
               scoop_st=1.0, scoop_ms=18, modes=(1.0, 2.76, 5.40), mode_gain=(0.0, -14.0, -22.0), seed=0):
    """FM carrier plus the inharmonic modes of a struck glass bar; unison voices spread in pitch and space."""
    r = np.random.default_rng(seed)
    f0 = k.hz(k.note(note))
    t = k.t_axis(sec)
    scoop = 2 ** (-scoop_st / 12 * np.exp(-t / (scoop_ms / 1000)))
    out = np.zeros((len(t), 2))
    for v in range(voices):
        dc = spread * (v - (voices - 1) / 2) / max(voices - 1, 1) * 2 + r.normal(0, 1.5)
        p = (v / max(voices - 1, 1)) * 2 - 1 if voices > 1 else 0.0
        f = f0 * 2 ** (dc / 1200) * scoop
        idx = index * np.exp(-t / index_tau) + 0.12
        y = np.sin(ph(f) + idx * np.sin(ph(f * ratio)) + r.uniform(0, 6.28))
        for mm, g in zip(modes[1:], mode_gain[1:]):
            y += 10 ** (g / 20) * np.sin(ph(f * mm) + r.uniform(0, 6.28)) * np.exp(-t / (amp_tau * 0.5 / mm ** 0.5))
        env = k.adsr(sec, a=0.001, d=amp_tau)
        out[:, 0] += y * env * np.cos((p + 1) * np.pi / 4)
        out[:, 1] += y * env * np.sin((p + 1) * np.pi / 4)
    out /= voices ** 0.5
    return k.fade(out.astype(np.float32), 0, sec * 250)


def sub_pulse(note='F3', sec=0.16, drop_st=7, drop_ms=18, tau=0.05):
    """A soft low pulse dropping into pitch: the weight under a tap."""
    f0 = k.hz(k.note(note))
    t = k.t_axis(sec)
    f = f0 * 2 ** (drop_st / 12 * np.exp(-t / (drop_ms / 1000)))
    y = np.sin(ph(f)) * k.adsr(sec, a=0.002, d=tau)
    return k.fade(np.stack([y, y], 1).astype(np.float32), 0, 30)


def air(sec, lo=2500, hi=16000, att=0.001, tau=0.04, seed=0, w=1.5):
    n = k.bandnoise(sec, lo, hi, seed)
    t = k.t_axis(sec)
    env = np.minimum(t / max(att, 1e-4), 1.0) * np.exp(-np.maximum(t - att, 0) / tau)
    return k.fade(k.width(n * env[:len(n), None], w), 0, 20)


def click(seed=0, sec=0.012):
    n = k.noise(sec, seed) * np.exp(-k.t_axis(sec) / 0.0025)[:, None]
    return k.fx(n.astype(np.float32), pb.HighpassFilter(cutoff_frequency_hz=1500))


def tonal_noise(note, sec=0.35, tau=0.08, seed=0, q=30.0, harmonics=8, att=0.003):
    """Noise through narrow band-passes on the harmonics of the note: pitched breath between the partials."""
    f0 = k.hz(k.note(note))
    n = k.noise(sec, seed)
    out = np.zeros_like(n)
    for h in range(1, harmonics + 1):
        fc = f0 * h
        if fc > 15000:
            break
        out += k.fx(n, pb.HighpassFilter(cutoff_frequency_hz=fc / (1 + 1 / q)),
                    pb.LowpassFilter(cutoff_frequency_hz=fc * (1 + 1 / q))) / h
    t = k.t_axis(sec)
    env = np.minimum(t / att, 1.0) * np.exp(-np.maximum(t - att, 0) / tau)
    return k.fade((out * env[:len(out), None]).astype(np.float32), 0, 30)


def tx81z(note, length=0.5, patch='Clavisynth', vl=2, hp=150):
    target = k.note(note)
    f, m = k.nearest('Electrophones/TX81Z/%s/*_vl%d.wav' % (patch, vl), target)
    x = k.norm(k.varispeed(k.load(f), target - m))
    return k.cut(k.hp(x, hp), length, 80)


def pad(notes, sec, att=0.06, rel_tau=0.5, glide_from=None, glide_ms=160, bright=10, detune=12.0, voices=3):
    """A soft additive pad, each note three detuned voices; optional glide in from another pitch."""
    t = k.t_axis(sec)
    out = np.zeros((len(t), 2))
    for note in notes:
        f0 = k.hz(k.note(note))
        f_path = f0 + (k.hz(k.note(glide_from)) - f0) * np.exp(-t / (glide_ms / 1000 / 3)) if glide_from else np.full_like(t, f0)
        for v in range(voices):
            dc = detune * (v - (voices - 1) / 2)
            p = (v / max(voices - 1, 1)) * 2 - 1
            f = f_path * 2 ** (dc / 1200)
            phs = ph(f) + v * 1.7
            w = sum(np.sin(h * phs) / h ** 1.5 for h in range(1, bright + 1) if f0 * h < 14000)
            out[:, 0] += w * np.cos((p + 1) * np.pi / 4)
            out[:, 1] += w * np.sin((p + 1) * np.pi / 4)
    env = np.minimum(t / att, 1.0) * np.exp(-np.maximum(t - att, 0) / rel_tau)
    out = out * env[:, None] / max(len(notes) * voices ** 0.5, 1)
    return k.fade(k.lp(out.astype(np.float32), 6500), 0, sec * 300)


def breath(sec, f_from, f_to, att=0.05, tau=0.2, seed=0):
    n = k.noise(sec + 0.05, seed, 'pink')[:int(sec * SR)]
    y = k.sweep_filter(n, f_from, f_to, q=1.2, steps=32)
    t = k.t_axis(sec)
    env = np.minimum(t / att, 1.0) * np.exp(-np.maximum(t - att, 0) / tau)
    return k.fade(k.width(y * env[:, None], 1.6), 0, sec * 250)


def grains(n, sec, notes, seed=0, level=-6.0):
    r = np.random.default_rng(seed)
    items = []
    for _ in range(n):
        t0 = (r.random() ** 1.8) * sec
        g = glass_tone(notes[r.integers(len(notes))], 0.25, voices=1, ratio=float(r.choice([2.0, 3.5, 4.2])),
                       index=0.6, amp_tau=0.05, scoop_st=0.0, seed=int(r.integers(1 << 30)))
        items.append((g, t0, level - 8 * t0 / sec + r.normal(0, 1.5), float(r.uniform(-0.9, 0.9))))
    return k.mix(*items)


def drop(n, sec=0.45, level=0.0, floor='F3', strike=True, tx=True, seed=0, amp_tau=0.14, patch='Clavisynth'):
    """One event: a glass drop with everything that fills it (TX81Z, pitched breath, weight, click and air)."""
    m = k.midi(n) if isinstance(n, str) else n
    items = [
        (glass_tone(n, sec, amp_tau=amp_tau, seed=seed), 0.0, 0.0, None),
        (glass_tone(m + 12, min(sec, 0.25), voices=2, ratio=1.41, index=0.9, amp_tau=0.05, scoop_st=0, seed=seed + 1),
         0.0, -12.0, None),
        (tonal_noise(n, min(sec, 0.3), amp_tau * 0.5, seed=seed + 2), 0.0, -10.0, None),
    ]
    if tx:
        items += [(tx81z(n, min(sec, 0.4), patch), 0.0, -3.0, None),
                  (tx81z(m - 12, min(sec, 0.35), patch, hp=120), 0.0, -7.0, None)]  # body an octave down (250-700 Hz)
    if floor:
        items += [(sub_pulse(floor, 0.16), 0.0, -6.0, None),
                  (sub_pulse(k.midi(floor) - 12, 0.2, drop_st=5, tau=0.06), 0.0, -9.0, None)]
    if strike:
        items += [(click(seed + 3), 0.0, -13.0, None), (air(0.15, seed=seed + 4, tau=0.035), 0.0, -22.0, None)]
    return k.gain(k.mix(*items), level)


def glue(x, comp_db=-8.0, drive=-14.0):
    sat = k.fx(x, pb.Gain(gain_db=6), pb.Distortion(drive_db=8.0), pb.LowpassFilter(cutoff_frequency_hz=12000))
    y = k.mix((x, 0, 0.0), (sat, 0, drive))
    c = k.fx(y, pb.Compressor(threshold_db=-36, ratio=6, attack_ms=3, release_ms=70), pb.Gain(gain_db=12))
    return k.eq(k.mix((y, 0, 0.0), (c, 0, comp_db)), ('hs', 6000, -4.0, 0.7))  # keep the air from turning into hiss


def plate(x, wet=-12, decay=1.0, tail=1.4, pre=10.0):
    return k.reverb(x, 'Plate', wet_db=wet, tail=tail, algorithm='Nested', width=140.0, predelay_ms=pre,
                    decay_s=decay, low_cut_hz=180.0, high_cut_hz=16000.0, dampen_hz=12000.0)


def hall(x, wet=-12, decay=1.8, tail=2.2):
    return k.reverb(x, 'Hall', wet_db=wet, tail=tail, size_m=30.0, decay_s=decay, predelay_ms=18.0,
                    width=145.0, low_cut_hz=150.0, high_cut_hz=14000.0, diffuse=90.0, modulation=30.0,
                    early_level=30.0, late_level=70.0)


SOUNDS = {}
# 1. marks: one glass drop per success, climbing F Lydian (B natural = the 'light' colour); the drops walk
#    across the stereo field.
LADDER = ['F5', 'G5', 'A5', 'B5', 'C6', 'D6', 'E6']
for i, n in enumerate(LADDER):
    p = -0.35 + 0.7 * i / 6
    y = k.mix((drop(n, 0.45, seed=100 + 10 * i), 0.0, 0.0, p))
    SOUNDS['setup-mark-%d' % (i + 1)] = dict(tier='small', mix=plate(glue(y), wet=-14, decay=0.6, tail=0.8))

# 2. area done (the 8th success): three drops bloom into F (C F A, 15 ms apart: one gesture), a real FM piano
#    holds the chord under them, a breath rises, a shimmer trails off.
y = k.mix(
    (drop('C6', 1.0, amp_tau=0.35, seed=7, floor='F3'), 0.0, -2.0, -0.3),
    (drop('F6', 1.0, amp_tau=0.4, seed=8, floor=None, strike=False), 0.015, 0.0, 0.0),
    (drop('A6', 1.1, amp_tau=0.45, seed=9, floor=None, strike=False), 0.03, -2.0, 0.3),
    (tx81z('F4', 1.4, 'FM Piano', hp=100), 0.0, -8.0, -0.2), (tx81z('C5', 1.4, 'FM Piano'), 0.0, -9.0, 0.2),
    (tx81z('E5', 1.2, 'FM Piano'), 0.01, -11.0, 0.0),
    (pad(['F3', 'C4', 'A4'], 1.2, att=0.02, rel_tau=0.45), 0.0, -10.0, None),
    (breath(0.7, 2500, 7000, att=0.03, tau=0.25, seed=3), 0.0, -18.0, None),
    (grains(20, 0.6, ['F7', 'A7', 'C8', 'B6', 'G7'], seed=11, level=-20.0), 0.05, 0.0, None),
)
SOUNDS['setup-area-done'] = dict(tier='large', mix=plate(glue(y), wet=-9, decay=1.4, tail=1.8))

# 3. area start ("turn to the next wall"): a breath sweeps down past you, landing on a low, soft FM tone with weight.
y = k.mix(
    (breath(0.3, 8000, 900, att=0.05, tau=0.12, seed=5), 0.0, -2.0, None),
    (drop('F4', 0.8, amp_tau=0.3, seed=21, floor='F2', patch='FM Piano'), 0.22, -2.0, 0.0),
    (glass_tone('C5', 0.7, voices=3, ratio=1.0, index=0.6, amp_tau=0.25, scoop_st=0.0, seed=22), 0.22, -9.0, 0.2),
)
SOUNDS['setup-area-start'] = dict(tier='mid', mix=plate(glue(y), wet=-11, decay=1.0, tail=1.2))

# 4. done (tracker map saved): drops run up on sixteenths (C6 F6 G6 A6) and land on the downbeat of F maj 9:
#    a pad glides up into it, the FM piano strikes it, a shimmer and a hall around it.
run = ['C6', 'F6', 'G6', 'A6']
items = [(drop(n, 0.35, seed=31 + 7 * j, floor=None, strike=(j == 0)), SIXTEENTH * j, -3.0, -0.4 + 0.2 * j)
         for j, n in enumerate(run)]
t_land = SIXTEENTH * len(run)
items += [
    (pad(['F3', 'C4', 'E4', 'G4', 'A4'], 1.8, att=0.12, rel_tau=0.6, glide_from='C3', glide_ms=200), 0.0, -6.0, None),
    (tx81z('F3', 1.6, 'FM Piano', hp=80), t_land, -6.0, -0.2), (tx81z('C5', 1.6, 'FM Piano'), t_land, -8.0, 0.2),
    (tx81z('E5', 1.4, 'FM Piano'), t_land + 0.01, -9.0, 0.0), (tx81z('A5', 1.4, 'FM Piano'), t_land + 0.02, -10.0, 0.1),
    (drop('C6', 1.2, amp_tau=0.5, seed=41, floor='F2'), t_land, -4.0, 0.0),
    (breath(0.8, 1500, 7000, att=0.15, tau=0.3, seed=9), 0.0, -18.0, None),
    (grains(30, 0.9, ['C7', 'F7', 'A7', 'E7', 'G7', 'B7'], seed=12, level=-20.0), t_land, 0.0, None),
]
SOUNDS['done'] = dict(tier='large', mix=hall(plate(glue(k.mix(*items)), wet=-14, decay=1.2, tail=0.5), wet=-12,
                                             decay=1.8, tail=2.0))

# 5. stop: ta-taan falling a fourth (B flat 5, then F5) with the filter closing; the light dims.
y = k.mix((drop('Bb5', 0.12, amp_tau=0.04, seed=51, floor=None), 0.0, -2.0, -0.1),
          (drop('F5', 0.5, amp_tau=0.16, seed=52, floor='D3'), EIGHTH, 0.0, 0.1),
          (breath(0.4, 3000, 400, att=0.02, tau=0.14, seed=13), EIGHTH, -13.0, None))
SOUNDS['stop'] = dict(tier='large', mix=plate(k.lp(glue(y), 4000), wet=-14, decay=0.7, tail=0.8))

# 6. attention: ta-taan on the same pitch (D6); the second drop trembles.
p2 = drop('D6', 0.6, amp_tau=0.25, seed=62, floor='A2')
p2 = (p2 * (1 + 0.25 * np.sin(2 * np.pi * 9 * np.arange(len(p2)) / SR))[:, None]).astype(np.float32)
y = k.mix((drop('D6', 0.12, amp_tau=0.05, seed=61, floor=None), 0.0, -1.0, -0.15), (p2, EIGHTH, 0.0, 0.15))
SOUNDS['attention'] = dict(tier='mid', mix=plate(glue(y), wet=-12, decay=0.9, tail=1.0))

# 7. connect: ta-taan rising a fourth (C6, then F6): it locks on, the weight comes with the second drop.
y = k.mix((drop('C6', 0.12, amp_tau=0.05, seed=71, floor=None), 0.0, -2.0, -0.2),
          (drop('F6', 0.55, amp_tau=0.2, seed=72, floor='F3'), EIGHTH, 0.0, 0.15),
          (breath(0.2, 2000, 6000, att=0.02, tau=0.06, seed=73), 0.0, -21.0, None))
SOUNDS['connect'] = dict(tier='small', mix=plate(glue(y), wet=-13, decay=0.8, tail=0.9))

# 8. disconnect: the same fourth falling (F6, then C6); the second drop is low-passed (the light dims).
y = k.mix((drop('F6', 0.12, amp_tau=0.05, seed=81, floor=None), 0.0, -2.0, 0.15),
          (k.lp(drop('C6', 0.4, amp_tau=0.12, seed=82, floor='F3'), 3500), EIGHTH, 0.0, -0.2),
          (breath(0.25, 6000, 1500, att=0.01, tau=0.08, seed=83), EIGHTH, -16.0, None))
SOUNDS['disconnect'] = dict(tier='small', mix=plate(k.lp(glue(y), 6000), wet=-14, decay=0.7, tail=0.8))

TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
if __name__ == '__main__':
    meta = {}
    for name, d in SOUNDS.items():
        y = k.finish(d['mix'], lufs=TIERS[d['tier']], hp_hz=40.0)
        k.write('%s/%s.wav' % (OUT, name), y)
        meta[name] = dict(tier=d['tier'], seconds=round(len(y) / SR, 3))
    json.dump(dict(set='B', version=3, sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'),
              ensure_ascii=False, indent=1)
    print('B v3 done', len(meta))
