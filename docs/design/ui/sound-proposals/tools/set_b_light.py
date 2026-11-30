"""Proposal B v5 — "Light" (光と空気): synthesized, airy and glassy, made for a headset. In F.

The timbre is version 3's (glass voices with three detuned FM voices and glass-bar modes, the TX81Z recording
under them, pitched breath, a low pulse, click and air, parallel saturation and compression, a dense plate).
The notes come from the shared score (score.py): version 4's scenes outside the setup, and a simple setup
(one chord; the marks either all the same, or climbing the scale). The glass voice plays the score an octave up.
B no longer uses the Lydian B natural: it would clash with the B flat -> A of "done".
"""
import sys, json
import numpy as np
import pedalboard as pb
import sfxkit as k
import score as S

OUT = sys.argv[1] if len(sys.argv) > 1 else '../B'
SR = k.SR


def ph(freq):
    return 2 * np.pi * np.cumsum(freq) / SR


def glass_tone(note, sec=0.5, voices=3, spread=9.0, ratio=3.5, index=1.6, index_tau=0.025, amp_tau=0.14,
               scoop_st=1.0, scoop_ms=18, modes=(1.0, 2.76, 5.40), mode_gain=(0.0, -14.0, -22.0), seed=0,
               cents=None):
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
        if cents is not None:
            f = f * 2 ** (cents(t) / 1200)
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




def up(n, semis=12):
    return k.midi(n) + semis


def floor(length=0.5, bed=True, level=0.0):
    """The low F as a low pulse (felt), and the soft open fifth on the FM piano."""
    items = [(sub_pulse(up(S.FLOOR), 0.18), 0.0, -6.0, None),
             (sub_pulse(S.FLOOR, 0.22, drop_st=5, tau=0.06), 0.0, -9.0, None)]
    if bed:
        items += [(tx81z(b, length, 'FM Piano', hp=90), 0.004 * (j + 1), -12.0 - j, (-0.3, 0.3)[j % 2])
                  for j, b in enumerate(S.BED)]
    return k.gain(k.mix(*items), level)


def mark(tone, seed):
    """One success: one glass drop an octave above the score, over the low F. The same recipe for every note."""
    return k.mix((drop(up(tone), 0.45, seed=seed, floor=None), 0.0, 0.0, None), (floor(0.5), 0.0, 0.0, None))


def area_done():
    """The 8th success: the F chord as glass drops 12 ms apart with the FM piano under them and the top F; an
    inner voice settles from B flat to A one eighth later; a breath rises and a shimmer trails off."""
    sus, res = S.AREA_SUS
    items = [(drop(up(t), 1.0, amp_tau=0.35, seed=70 + j, floor=None, strike=(j == 0)), 0.012 * j, -3.0, (-0.3, 0.0, 0.3)[j])
             for j, t in enumerate(S.AREA_TONES)]
    items += [(tx81z(t, 1.3, 'FM Piano'), 0.0, -9.0 - j, (-0.2, 0.2, 0.0)[j]) for j, t in enumerate(S.AREA_TONES)]
    items += [(drop(up(sus), S.EIGHTH + 0.02, amp_tau=0.05, seed=80, floor=None, strike=False), 0.0, -2.0, 0.1),
              (drop(up(res), 1.1, amp_tau=0.45, seed=81, floor=None, strike=False), S.EIGHTH, -1.0, 0.1),
              (tx81z(res, 1.2, 'FM Piano'), S.EIGHTH, -9.0, 0.1),
              (floor(1.2), 0.0, 0.0, None),
              (pad(['F3', 'C4', 'A4', 'F4'], 1.2, att=0.02, rel_tau=0.45), 0.0, -12.0, None),
              (breath(0.6, 2500, 7000, att=0.03, tau=0.22, seed=3), 0.0, -19.0, None),
              (grains(16, 0.5, ['F7', 'A7', 'C8', 'C7'], seed=11, level=-21.0), S.EIGHTH, 0.0, None)]
    return k.mix(*items)


def area_start():
    """The turn to the next wall: a breath sweeps from left to right and down (the user turns right), landing on
    the low F (a pulse and the FM piano) and its fifth (a low glass tone)."""
    sweep = k.pan_sweep(breath(0.3, 8000, 900, att=0.05, tau=0.12, seed=5), -0.7, 0.6)
    t = 0.22
    items = [(sweep, 0.0, -2.0, None),
             (floor(0.9, bed=False), t, 0.0, None),
             (tx81z(up(S.FLOOR), 0.9, 'FM Piano', hp=80), t, -4.0, 0.0),
             (glass_tone(S.START_TONES[1], 0.8, voices=3, ratio=1.0, index=0.6, amp_tau=0.28, scoop_st=0.0, seed=22), t, -7.0, 0.25),
             (tonal_noise(S.START_TONES[1], 0.3, 0.08, seed=23), t, -14.0, None)]
    return k.mix(*items)


def done():
    """The map is saved: glass drops rise on the dominant seventh (C E G on sixteenths, B flat on an eighth) and
    B flat falls to A over a full F: pad, FM piano, a low pulse, a shimmer and a hall."""
    items = [(drop(up(n), 0.35, seed=31 + 7 * j, floor=('C3' if j == 0 else None), strike=(j == 0)), t, -3.0 + (1.5 if j == 0 else 0),
              -0.4 + 0.2 * j) for j, (n, t) in enumerate(S.DONE_RUN)]
    t = S.DONE_LAND
    items += [
        (pad(['F3', 'C4', 'E4', 'G4', 'A4'], 1.8, att=0.05, rel_tau=0.6), t, -6.0, None),
        (tx81z('F3', 1.6, 'FM Piano', hp=80), t, -5.0, -0.2), (tx81z('C4', 1.6, 'FM Piano'), t, -8.0, 0.2),
        (tx81z('E4', 1.4, 'FM Piano'), t + 0.01, -9.0, 0.0), (tx81z('A4', 1.4, 'FM Piano'), t + 0.02, -8.0, 0.1),
        (drop(up(S.DONE_TOP), 1.3, amp_tau=0.5, seed=41, floor='F2'), t, -1.0, 0.0),
        (breath(0.8, 1500, 7000, att=0.15, tau=0.3, seed=9), t - 0.25, -18.0, None),
        (grains(30, 0.9, ['C7', 'F7', 'A7', 'E7', 'G7'], seed=12, level=-20.0), t, 0.0, None),
    ]
    return k.mix(*items)


def attention():
    """A call of four notes (eighth eighth sixteenth sixteenth) on a brighter bell voice (FM with an inharmonic
    ratio and a stronger index): down a fifth, up a third, the top note again."""
    items = []
    for j, (n, t) in enumerate(S.ATTENTION):
        last = j == len(S.ATTENTION) - 1
        acc = 2.0 if j == 0 else (1.0 if last else 0.0)
        bell = glass_tone(n, 0.8 if last else 0.14, voices=3, ratio=1.41, index=2.4, index_tau=0.04,
                          amp_tau=0.3 if last else 0.06, scoop_st=0.0, seed=90 + j)
        items += [(bell, t, acc, (-0.15, 0.1, -0.05, 0.15)[j]),
                  (tonal_noise(n, 0.2, 0.05, seed=95 + j), t, -14.0 + acc, None),
                  (click(97 + j), t, -14.0, None)]
    items += [(floor(0.6), 0.0, -3.0, None), (air(0.12, seed=99, tau=0.03), 0.0, -22.0, None)]
    return k.mix(*items)


def tuning_drop(n, cents_from, cents_to, sec, tau, start=0.0, seed=0, spread=0.35):
    """A glass drop doubled by two voices detuned in opposite directions (beating), the detuning moving from
    cents_from to cents_to."""
    def f(sign):
        return lambda t: sign * np.where(t < start, cents_from, cents_to + (cents_from - cents_to) * np.exp(-(t - start) / tau))
    lo = glass_tone(n, sec, voices=2, amp_tau=0.3, scoop_st=0.0, seed=seed, cents=f(-1))
    hi = glass_tone(n, sec, voices=2, amp_tau=0.3, scoop_st=0.0, seed=seed + 1, cents=f(+1))
    return k.mix((lo, 0.0, -3.0, -spread), (hi, 0.0, -3.0, spread))


def connect():
    """Tuning in: a grace note a fourth below, then the dyad F + A beating out of tune, locking in tune within
    about 0.1 s; the low pulse and the FM piano arrive as it locks."""
    a, b = up(S.PAIR[0]), up(S.PAIR[1])
    t = S.GRACE
    items = [(drop(up(S.PAIR_GRACE), 0.1, amp_tau=0.03, seed=60, floor=None), 0.0, -3.0, -0.1),
             (tuning_drop(a, S.TUNE_CENTS, 0, 0.6, 0.035, seed=61), t, 0.0, None),
             (tuning_drop(b, S.TUNE_CENTS, 0, 0.6, 0.035, seed=63), t, -1.0, None),
             (tonal_noise(a, 0.3, 0.08, seed=65), t, -12.0, None),
             (floor(0.6, bed=False), t + 0.09, 0.0, None),
             (tx81z(S.PAIR[0], 0.6, 'Clavisynth'), t + 0.09, -5.0, 0.0),
             (click(66), t + 0.09, -12.0, None)]
    return k.mix(*items)


def disconnect():
    """Drifting out: the dyad F + A in tune, each note splitting into two voices drifting apart (beating) while
    the light dims; one eighth later a low C is cut short."""
    a, b = up(S.PAIR[0]), up(S.PAIR[1])
    items = [(tuning_drop(a, 0, S.TUNE_CENTS * 1.3, 0.4, 0.08, start=0.03, seed=71, spread=0.5), 0.0, 0.0, None),
             (tuning_drop(b, 0, S.TUNE_CENTS * 1.3, 0.4, 0.08, start=0.03, seed=73, spread=0.5), 0.0, -1.0, None),
             (click(75), 0.0, -13.0, None),
             (k.cut(drop(up(S.PAIR_DROP), 0.12, amp_tau=0.03, seed=76, floor='C3', strike=False), 0.09, 30), S.EIGHTH, -3.0, 0.0)]
    y = k.mix(*items)
    t = np.arange(len(y)) / SR
    lp = k.lp(y, 1500)
    w = np.clip((t - 0.05) / 0.25, 0, 1)[:, None]
    return (y * (1 - w) + lp * w).astype(np.float32)


def stop():
    """Stopped: a dissonant cluster (F, B, C) on low FM voices with a burst of noise, hit three times, slowing
    down and sagging, filtered dark. No melody."""
    items = []
    for j, (t, semis, db) in enumerate(S.STOP_HITS):
        last = j == len(S.STOP_HITS) - 1
        sec = 0.45 if last else 0.1
        for i, n in enumerate(S.STOP_CLUSTER):
            m = k.midi(n) + semis
            items.append((glass_tone(m, sec, voices=2, ratio=1.0, index=2.2, index_tau=0.02, amp_tau=0.18 if last else 0.04,
                                     scoop_st=0.0, seed=110 + 3 * j + i), t, db - i, (-0.2, 0.0, 0.2)[i]))
        items += [(sub_pulse(k.midi('F2') + semis, 0.3 if last else 0.12, drop_st=5, tau=0.08 if last else 0.04), t, db - 2, None),
                  (k.lp(click(120 + j, 0.02), 3000), t, db - 6, None)]
    return k.lp(k.mix(*items), 3000)


def build():
    sounds = {'setup-mark': ('small', lambda: plate(glue(mark(S.MARK_FLAT, 100)), wet=-14, decay=0.6, tail=0.8))}
    for i, n in enumerate(S.LADDER):
        sounds['setup-mark-%d' % (i + 1)] = ('small', lambda n=n, i=i: plate(glue(mark(n, 110 + 10 * i)), wet=-14, decay=0.6, tail=0.8))
    sounds['setup-area-done'] = ('large', lambda: plate(glue(area_done()), wet=-9, decay=1.4, tail=1.8))
    sounds['setup-area-start'] = ('mid', lambda: plate(glue(area_start()), wet=-11, decay=1.0, tail=1.2))
    sounds['done'] = ('large', lambda: hall(plate(glue(done()), wet=-14, decay=1.2, tail=0.5), wet=-12, decay=1.8, tail=2.0))
    sounds['stop'] = ('large', lambda: plate(glue(stop()), wet=-15, decay=0.7, tail=0.8))
    sounds['attention'] = ('mid', lambda: plate(glue(attention()), wet=-12, decay=0.9, tail=1.0))
    sounds['connect'] = ('small', lambda: plate(glue(connect()), wet=-13, decay=0.8, tail=0.9))
    sounds['disconnect'] = ('small', lambda: plate(k.lp(glue(disconnect()), 6000), wet=-14, decay=0.7, tail=0.8))
    return sounds


TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
if __name__ == '__main__':
    only = sys.argv[2:]
    meta = {}
    for name, (tier, recipe) in build().items():
        if only and name not in only:
            continue
        y = k.finish(recipe(), lufs=TIERS[tier], hp_hz=40.0)
        k.write('%s/%s.wav' % (OUT, name), y)
        meta[name] = dict(tier=tier, seconds=round(len(y) / SR, 3))
    if not only:
        json.dump(dict(set='B', version=5, sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'),
                  ensure_ascii=False, indent=1)
    print('B v5 done', len(meta))
