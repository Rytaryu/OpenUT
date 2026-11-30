"""Proposal B — "Light" (光と空気): synthesized, airy and glassy, made for a headset. Version 2: in F (Lydian colour), tighter note spacing.

Idea: OpenUT lives between the room and VR. Its sounds are light passing through glass and air: FM pings that
glide into pitch like a drop of water, breaths of filtered noise, slow blooms that spread wide around the head.
Tones are synthesized here (two-operator FM, additive pads, filtered noise); the bodies of the big sounds add a
real FM synthesizer (Yamaha TX81Z, recorded in VCSL, CC0). Spaces are Dragonfly Plate and Hall reverbs.
"""
import sys, json
import numpy as np
import pedalboard as pb
import sfxkit as k

OUT = sys.argv[1] if len(sys.argv) > 1 else 'out/B'
SR = k.SR
rng = np.random.default_rng(4242)


def phase_from(freq):
    return 2 * np.pi * np.cumsum(freq) / SR


def ping(note, sec=0.6, ratio=3.5, index=1.6, index_tau=0.03, amp_tau=0.16, scoop_st=1.0, scoop_ms=22,
         detune=5.0, air=-26.0, seed=0):
    """A glass drop: FM with an inharmonic ratio, a short upward scoop into the pitch, a sheen of air at the strike."""
    f0 = k.hz(k.note(note))
    t = k.t_axis(sec)
    scoop = 2 ** (-scoop_st / 12 * np.exp(-t / (scoop_ms / 1000)))
    out = np.zeros((len(t), 2))
    for ch, dc in enumerate((-detune / 2, detune / 2)):
        f = f0 * 2 ** (dc / 1200) * scoop
        idx = index * np.exp(-t / index_tau) + 0.15
        car = np.sin(phase_from(f) + idx * np.sin(phase_from(f * ratio)))
        body = 0.35 * np.sin(phase_from(f * 0.5))  # a soft sub-octave keeps it from being thin
        env = k.adsr(sec, a=0.0015, d=amp_tau)
        env_b = k.adsr(sec, a=0.004, d=amp_tau * 0.7)
        out[:, ch] = car * env + body * env_b
    out = out.astype(np.float32)
    a = k.bandnoise(sec, 5000, 14000, seed) * k.adsr(sec, a=0.0005, d=0.012)[:, None]
    return k.fade(k.mix((out, 0, 0), (a, 0, air)), 0, sec * 250)  # fade over the last quarter: no click at the end


def pad(notes, sec, att=0.06, rel_tau=0.5, glide_from=None, glide_ms=160, bright=8, detune=9.0):
    """An additive soft-saw pad (band-limited), each note a detuned pair; optional glide in from another pitch."""
    t = k.t_axis(sec)
    out = np.zeros((len(t), 2))
    for note in notes:
        f0 = k.hz(k.note(note))
        if glide_from:
            g0 = k.hz(k.note(glide_from))
            f_path = f0 + (g0 - f0) * np.exp(-t / (glide_ms / 1000 / 3))
        else:
            f_path = np.full_like(t, f0)
        for ch, dc in enumerate((-detune / 2, detune / 2)):
            f = f_path * 2 ** (dc / 1200)
            ph = phase_from(f)
            w = np.zeros_like(t)
            for h in range(1, bright + 1):
                if f0 * h > 14000:
                    break
                w += np.sin(h * ph) / h ** 1.6
            out[:, ch] += w
    env = np.minimum(t / att, 1.0) * np.exp(-np.maximum(t - att, 0) / rel_tau)
    out = out * env[:, None] / max(len(notes), 1)
    return k.fade(k.lp(out.astype(np.float32), 5200), 0, sec * 300)


def breath(sec, f_from, f_to, att=0.05, tau=0.2, seed=0, lo=None):
    n = k.noise(sec + 0.05, seed, 'pink')[:int(sec * SR)]
    y = k.sweep_filter(n, f_from, f_to, q=1.2, steps=32)
    t = k.t_axis(sec)
    env = np.minimum(t / att, 1.0) * np.exp(-np.maximum(t - att, 0) / tau)
    y = y * env[:, None]
    return k.fade(k.width(y, 1.6), 0, sec * 250)


def glide_blip(n_from, n_to, sec=0.12, glide_ms=60, ratio=2.0, index=0.8):
    f1, f2 = k.hz(k.note(n_from)), k.hz(k.note(n_to))
    t = k.t_axis(sec)
    f = f2 + (f1 - f2) * np.exp(-t / (glide_ms / 1000 / 3))
    car = np.sin(phase_from(f) + index * np.exp(-t / 0.04) * np.sin(phase_from(f * ratio)))
    env = k.adsr(sec, a=0.002, d=sec / 3)
    y = np.stack([car * env, car * env], 1).astype(np.float32)
    return k.fade(y, 0, sec * 300)


def tx81z(note, length=1.2, patch='FM Piano'):
    target = k.note(note)
    f, m = k.nearest('Electrophones/TX81Z/%s/*.wav' % patch, target)
    x = k.varispeed(k.load(f), target - m)
    return k.cut(k.hp(x, 200), length, 200)


def grains(n, sec, notes, seed=0, level=-6.0):
    """A shimmer of tiny pings spread in time and space, thinning out."""
    r = np.random.default_rng(seed)
    items = []
    for i in range(n):
        t0 = (r.random() ** 1.8) * sec
        note = notes[r.integers(len(notes))]
        g = ping(note, 0.25, ratio=r.choice([2.0, 3.5, 4.2]), index=0.6, amp_tau=0.05, scoop_st=0.0,
                 air=-40, seed=int(r.integers(1 << 30)))
        items.append((g, t0, level - 8 * t0 / sec + r.normal(0, 1.5), float(r.uniform(-0.9, 0.9))))
    return k.mix(*items)


def plate(x, wet=-12, decay=1.0, tail=1.4, pre=12.0):
    return k.reverb(x, 'Plate', wet_db=wet, tail=tail, algorithm='Nested', width=140.0, predelay_ms=pre,
                    decay_s=decay, low_cut_hz=180.0, high_cut_hz=15000.0, dampen_hz=9000.0)


def hall(x, wet=-12, decay=1.8, tail=2.2):
    return k.reverb(x, 'Hall', wet_db=wet, tail=tail, size_m=30.0, decay_s=decay, predelay_ms=18.0,
                    width=145.0, low_cut_hz=150.0, high_cut_hz=12000.0, diffuse=90.0, modulation=30.0,
                    early_level=30.0, late_level=70.0)


SOUNDS = {}
LADDER = ['F5', 'G5', 'A5', 'B5', 'C6', 'D6', 'E6']  # F Lydian (B natural = the 'light' colour): the 7th mark (E, the leading tone) leans into the F of the area-done bloom

# 1. marks: a glass drop that scoops into its pitch, a sheen of air; the marks walk across the stereo field
for i, note in enumerate(LADDER):
    p = -0.35 + 0.7 * i / 6
    d = ping(note, 0.5, ratio=3.5, index=1.4 + 0.1 * i, amp_tau=0.11, scoop_st=1.2,
             detune=4 + rng.normal(0, 1), air=-17.0, seed=100 + i)
    g = ping(k.midi(note) + 12, 0.3, ratio=1.41, index=0.9, amp_tau=0.05, scoop_st=0.0, air=-40, seed=200 + i)
    # a ghost of the drop answers from the other side 95 ms later (the light bounces once)
    ghost = k.lp(ping(note, 0.4, ratio=3.5, index=0.8, amp_tau=0.09, scoop_st=0.6, air=-30, seed=300 + i), 6000)
    y = k.mix((d, 0, 0, p), (g, 0.0, -13.0, p), (ghost, 0.075, -15.0, -p * 1.6))
    SOUNDS['setup-mark-%d' % (i + 1)] = dict(tier='small', mix=plate(y, wet=-15, decay=0.6, tail=0.9))

# 2. area done: three drops bloom into a chord (35 ms apart), a breath rises under them, a shimmer trails off
y = k.mix(
    (ping('C6', 1.0, amp_tau=0.35, seed=7), 0.0, -2.0, -0.3),
    (ping('F6', 1.0, amp_tau=0.4, seed=8), 0.03, 0.0, 0.0),
    (ping('A6', 1.1, amp_tau=0.45, seed=9), 0.06, -2.0, 0.3),
    (breath(0.7, 2500, 9000, att=0.03, tau=0.25, seed=3), 0.0, -12.0),
    (grains(18, 0.55, ['F7', 'A7', 'C8', 'D7', 'G7'], seed=11, level=-14.0), 0.07, 0.0),
)
SOUNDS['setup-area-done'] = dict(tier='large', mix=plate(y, wet=-9, decay=1.4, tail=1.8))

# 3. area start: a breath sweeps down past you (the turn), landing on a soft, low FM tone
y = k.mix(
    (breath(0.36, 7000, 700, att=0.06, tau=0.15, seed=5), 0.0, -2.0),
    (ping('F4', 0.8, ratio=1.0, index=0.9, index_tau=0.08, amp_tau=0.3, scoop_st=0.0, air=-40, seed=21), 0.07, -3.0, 0.0),
    (ping('C5', 0.7, ratio=1.0, index=0.6, index_tau=0.08, amp_tau=0.25, scoop_st=0.0, air=-40, seed=22), 0.07, -10.0, 0.2),
)
SOUNDS['setup-area-start'] = dict(tier='mid', mix=plate(y, wet=-11, decay=1.0, tail=1.2))

# 4. done: a pad glides up into E major 9, a real FM piano (TX81Z) strikes the chord, drops and shimmer on top
chord = ['F4', 'C5', 'E5', 'G5', 'A5']  # F major 9
y = k.mix(
    (pad(chord, 1.6, att=0.09, rel_tau=0.55, glide_from='C4', glide_ms=140), 0.0, -4.0),
    (tx81z('F4', 1.4), 0.12, -6.0, -0.2), (tx81z('C5', 1.4), 0.12, -8.0, 0.2),
    (ping('C6', 1.0, amp_tau=0.4, seed=31), 0.12, -6.0, -0.4),
    (ping('F6', 1.0, amp_tau=0.45, seed=32), 0.165, -5.0, 0.0),
    (ping('A6', 1.2, amp_tau=0.5, seed=33), 0.21, -6.0, 0.4),
    (breath(0.7, 1500, 10000, att=0.12, tau=0.3, seed=9), 0.0, -13.0),
    (grains(26, 0.8, ['C7', 'F7', 'A7', 'E7', 'G7'], seed=12, level=-15.0), 0.21, 0.0),
)
SOUNDS['done'] = dict(tier='large', mix=hall(plate(y, wet=-14, decay=1.2, tail=0.5), wet=-12, decay=1.8, tail=2.0))

# 5. stop: a tone falls a fourth while its filter closes; an exhale of air goes down with it
t = k.t_axis(0.7)
f = k.hz(k.note('F4')) + (k.hz(k.note('Bb4')) - k.hz(k.note('F4'))) * np.exp(-t / 0.05)
car = np.sin(phase_from(f) + 1.2 * np.exp(-t / 0.05) * np.sin(phase_from(f * 2.0)))
tone = k.fade(np.stack([car, car], 1).astype(np.float32) * k.adsr(0.7, a=0.004, d=0.22)[:, None], 0, 150)
tone = k.sweep_filter(np.vstack([tone, np.zeros((10, 2), np.float32)])[:len(tone)], 5000, 600, q=0.6, steps=24) * 2.5
y = k.mix((tone, 0.0, 0.0, 0.0), (breath(0.45, 3000, 400, att=0.02, tau=0.15, seed=13), 0.0, -12.0))
SOUNDS['stop'] = dict(tier='large', mix=plate(k.lp(y, 4500), wet=-14, decay=0.7, tail=0.8))

# 6. attention: two drops on the same pitch (120 ms apart) — the repeat asks you to look; the second one trembles
p1 = ping('D6', 0.5, amp_tau=0.14, seed=41)
p2 = ping('D6', 0.7, amp_tau=0.25, seed=42)
trem = 1 + 0.25 * np.sin(2 * np.pi * 9 * k.t_axis(len(p2) / SR))
p2 = k.fade((p2 * trem[:len(p2), None]).astype(np.float32), 0, 150)
y = k.mix((p1, 0.0, 0.0, -0.15), (p2, 0.085, 0.0, 0.15), (ping('F5', 0.6, ratio=1.0, index=0.5, amp_tau=0.2, scoop_st=0, air=-40), 0.085, -10.0))
SOUNDS['attention'] = dict(tier='mid', mix=plate(y, wet=-12, decay=0.9, tail=1.0))

# 7. connect: a blip glides up into place and a drop answers (it locks on)
y = k.mix((glide_blip('C5', 'F5', 0.12, 35), 0.0, -2.0, -0.2), (ping('F6', 0.6, amp_tau=0.2, seed=51), 0.045, 0.0, 0.15),
          (breath(0.2, 2000, 8000, att=0.02, tau=0.06, seed=52), 0.0, -14.0))
SOUNDS['connect'] = dict(tier='small', mix=plate(y, wet=-13, decay=0.8, tail=0.9))

# 8. disconnect: a drop, then the blip glides down and the light dims (low-pass)
y = k.mix((ping('F6', 0.4, amp_tau=0.1, seed=61), 0.0, -3.0, 0.15), (glide_blip('F5', 'C5', 0.18, 50), 0.04, -1.0, -0.2),
          (breath(0.25, 6000, 1500, att=0.01, tau=0.08, seed=62), 0.04, -15.0))
SOUNDS['disconnect'] = dict(tier='small', mix=plate(k.lp(y, 5000), wet=-14, decay=0.7, tail=0.8))

TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
meta = {}
for name, d in SOUNDS.items():
    y = k.finish(d['mix'], lufs=TIERS[d['tier']])
    k.write('%s/%s.wav' % (OUT, name), y)
    meta[name] = dict(tier=d['tier'], seconds=round(len(y) / SR, 3))
json.dump(dict(set='B', sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'), ensure_ascii=False, indent=1)
print('B done', len(meta))
