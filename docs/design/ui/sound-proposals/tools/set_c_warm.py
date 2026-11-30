"""Proposal C — "Warm" (温もりの合奏): a small acoustic ensemble, recorded instruments in a warm hall.

Idea: setup takes a few minutes of standing and turning; the sounds keep you company like a small ensemble.
Harp and soft-mallet vibraphone carry the tones, marimba gives wood, hand chimes and glockenspiel give light,
a frame drum gives a soft low floor, a wine glass hums under the big moments. Harmony instead of a scale:
the marks spell out F major 9 one chord tone at a time. Every recording is from VCSL (CC0 1.0).
Version 2: tighter note spacing (45 ms grid), a shorter "done".
"""
import sys, json
import numpy as np
import sfxkit as k

OUT = sys.argv[1] if len(sys.argv) > 1 else 'out/C'
P = 'Idiophones/Struck Idiophones/'
rng = np.random.default_rng(777)


def tuned(rel_glob, note, cents=0.0, length=None, key=None, damp=None, fout=120):
    target = k.note(note)
    f, m = k.nearest(rel_glob, target, key=key)
    x = k.varispeed(k.load(f), target - m + cents / 100)
    if damp:
        x = k.decay_env(x, tau=damp, start=0.03)
    if length:
        x = k.cut(x, length, fout)
    return x


def harp(note, cents=0.0, length=1.2, dyn='mf', damp=None):
    return k.hp(tuned('Chordophones/Composite Chordophones/Concert Harp/KSHarp_*_%s*.wav' % dyn, note, cents, length,
                      damp=damp), 90)


def vibes(note, cents=0.0, length=1.4, dyn='v1', damp=None):
    return k.hp(tuned(P + 'Vibraphone/Soft Mallets/Vibes_soft_*_%s_*.wav' % dyn, note, cents, length, damp=damp), 120)


def marimba(note, cents=0.0, length=0.6, dyn='soft'):
    return k.hp(tuned(P + 'Marimba/Marimba_hit_Outrigger_*_%s_01.wav' % dyn, note, cents, length), 120)


def chime(note, length=1.6, damp=None):
    return k.hp(tuned(P + 'Hand Chimes/sus_*_r01_main.wav', note, 0, length, damp=damp), 150)


def glock(note, length=0.9):
    return k.hp(tuned(P + 'Glockenspiel/glock_soft_*.wav', note, 0, length), 800)


def low_drum(semis=-3.0, variant=0, length=0.6):
    files = k.vcsl('Membranophones/Struck Membranophones/Frame Drum/HDrumL_Hit_v2_rr*_Sum.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.eq(x, ('ls', 120, 3.0, 0.7), ('hs', 3000, -8.0, 0.7)), length, 150)


def muted_drum(semis=-2.0, variant=0):
    files = k.vcsl('Membranophones/Struck Membranophones/Frame Drum/HDrumL_HitMuted_v2_rr*_Sum.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.eq(x, ('hs', 3000, -6.0, 0.7)), 0.4, 100)


def glass(note, length=1.6, att_ms=180):
    """A wine glass sustain (rubbed rim), retuned; faded in so it blooms under the chord."""
    target = k.note(note)
    f, m = k.nearest('Idiophones/Friction Idiophones/Wine Glasses/Sustains/Slow/*.wav', target)
    x = k.varispeed(k.load(f, onset=False)[int(0.3 * k.SR):], target - m)
    return k.fade(k.cut(k.hp(x, 300), length, 500), att_ms, 400)


def hall(x, wet=-11, decay=1.6, tail=2.2, size=26.0):
    return k.reverb(x, 'Hall', wet_db=wet, tail=tail, size_m=size, decay_s=decay, predelay_ms=14.0, width=125.0,
                    low_cut_hz=90.0, low_cross_hz=400.0, low_mult_x=1.2, high_cut_hz=9000.0, high_cross_hz=4500.0,
                    high_mult_x=0.55, diffuse=85.0, modulation=12.0, early_level=40.0, late_level=60.0)


SOUNDS = {}
# The marks spell F major 9 upward, one chord tone each: F A C E G | A C. The 8th (area done) lands on the full chord.
LADDER = ['F4', 'A4', 'C5', 'E5', 'G5', 'A5', 'C6']

# 1. marks: a harp pluck doubled very softly by marimba (wood under the string); the pluck is damped like a hand on it
for i, note in enumerate(LADDER):
    j = rng.normal(0, 7)
    y = k.mix((harp(note, j, 0.8, 'mf', damp=0.22), 0.0, 0.0, (i - 3) * 0.08),
              (marimba(note, j, 0.35), 0.002, -11.0, (i - 3) * 0.08))
    SOUNDS['setup-mark-%d' % (i + 1)] = dict(tier='small', mix=hall(y, wet=-17, decay=1.0, tail=1.0))

# 2. area done: vibraphone and harp sound the chord (F A C E) with a strum (25 ms apart), a glockenspiel on top,
#    a soft low drum gives the floor
y = k.mix(
    (vibes('F4', 0, 1.6), 0.0, -3.0, -0.25), (vibes('C5', 0, 1.6), 0.025, -4.0, 0.0), (vibes('E5', 0, 1.6), 0.05, -4.0, 0.25),
    (harp('A5', 0, 1.2, 'f'), 0.02, -6.0, 0.15), (harp('F2', 0, 1.2, 'f'), 0.0, -9.0, 0.0),
    (glock('C7', 0.9), 0.05, -15.0, 0.3),
    (low_drum(-4.0, 0, 0.6), 0.0, -10.0, 0.0),
)
SOUNDS['setup-area-done'] = dict(tier='large', mix=hall(y, wet=-11, decay=1.6, tail=2.0))

# 3. area start: a soft low marimba and a hand chime a fifth up: "the next wall", round and unhurried
y = k.mix(
    (marimba('F3', 0, 0.8, 'med'), 0.0, 0.0, 0.0),
    (chime('C5', 1.0, damp=0.35), 0.01, -6.0, 0.1),
    (muted_drum(-3.0), 0.0, -9.0, 0.0),
)
SOUNDS['setup-area-start'] = dict(tier='mid', mix=hall(y, wet=-13, decay=1.3, tail=1.4))

# 4. done (tracker map saved): a harp arpeggio rises on the 90 ms grid into a vibraphone F major 9; hand chimes ring,
#    a wine glass blooms underneath, the low drum and a low harp string give weight
arp = ['F3', 'C4', 'F4', 'A4', 'C5', 'G5']
STEP = 0.045  # the arpeggio runs on the 45 ms grid (Switch-like lightness: the whole run lands in about 0.2 s)
items = [(harp(n, rng.normal(0, 5), 1.6, 'mf'), STEP * i, -3.0 - (0 if i < 5 else 1), -0.4 + 0.16 * i)
         for i, n in enumerate(arp)]
t_land = STEP * 5
items += [
    (vibes('F4', 0, 2.0), t_land, -4.0, -0.3), (vibes('A4', 0, 2.0), t_land + 0.02, -5.0, -0.1),
    (vibes('E5', 0, 2.0), t_land + 0.04, -5.0, 0.15), (vibes('G5', 0, 2.0), t_land + 0.06, -6.0, 0.3),
    (chime('C6', 1.8), t_land + 0.05, -10.0, 0.25), (glock('A6', 1.0), t_land + 0.09, -16.0, 0.4),
    (glass('C5', 1.8, 250), 0.05, -14.0, None),
    (low_drum(-5.0, 1, 0.9), t_land, -7.0, 0.0), (harp('F2', 0, 1.8, 'f'), t_land, -6.0, 0.0),
]
SOUNDS['done'] = dict(tier='large', mix=hall(k.mix(*items), wet=-10, decay=1.7, tail=2.0, size=30.0))

# 5. stop: marimba falls a minor third (C5 to A4) over a muted low drum; harp damped. Short, dry-ish, no shine
y = k.mix(
    (marimba('C5', 0, 0.4, 'med'), 0.0, -1.0, -0.05),
    (marimba('A4', 0, 0.5, 'med'), 0.07, 0.0, 0.05),
    (muted_drum(-4.0, 1), 0.07, -4.0, 0.0),
    (harp('D4', 0, 0.5, 'mf', damp=0.08), 0.07, -9.0, 0.0),
)
SOUNDS['stop'] = dict(tier='large', mix=hall(k.lp(y, 5000), wet=-16, decay=0.9, tail=0.9))

# 6. attention: two strokes of a hand chime on the same note (a bell that calls), vibraphone under the second
y = k.mix(
    (chime('E5', 0.6, damp=0.12), 0.0, 0.0, -0.1),
    (chime('E5', 1.2), 0.09, -1.0, 0.1),
    (vibes('C5', 0, 1.0), 0.09, -8.0, 0.0),
)
SOUNDS['attention'] = dict(tier='mid', mix=hall(y, wet=-13, decay=1.3, tail=1.4))

# 7. connect: harp rises a fifth (F4 to C5), a glockenspiel touch on top
y = k.mix((harp('F4', 0, 0.7, 'mf'), 0.0, 0.0, -0.15), (harp('C5', 0, 0.9, 'mf'), 0.05, 0.0, 0.15),
          (glock('C7', 0.6), 0.055, -17.0, 0.3))
SOUNDS['connect'] = dict(tier='small', mix=hall(y, wet=-14, decay=1.2, tail=1.2))

# 8. disconnect: the same fifth falls (C5 to F4), the second note damped, marimba under it
y = k.mix((harp('C5', 0, 0.6, 'mf'), 0.0, -1.0, 0.15), (harp('F4', 0, 0.6, 'mf', damp=0.15), 0.05, 0.0, -0.15),
          (marimba('F4', 0, 0.35), 0.052, -10.0, 0.0))
SOUNDS['disconnect'] = dict(tier='small', mix=hall(k.lp(y, 6000), wet=-15, decay=1.0, tail=1.0))

TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
meta = {}
for name, d in SOUNDS.items():
    y = k.finish(d['mix'], lufs=TIERS[d['tier']], hp_hz=60.0)
    k.write('%s/%s.wav' % (OUT, name), y)
    meta[name] = dict(tier=d['tier'], seconds=round(len(y) / k.SR, 3))
json.dump(dict(set='C', sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'), ensure_ascii=False, indent=1)
print('C done', len(meta))
