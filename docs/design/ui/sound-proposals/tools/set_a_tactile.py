"""Proposal A — "Tactile" (手ざわり): built from close recordings of small objects and percussion.

Idea: the tracker is a small precise optical device. Its sounds are the clicks, latches and taps of a well-made
mechanism (a lens ring, a latch, a wooden key), with a kalimba as the one tonal voice. Mostly dry and close;
a tiny wooden room. Every recording is from VCSL (CC0 1.0).
"""
import sys, json
import numpy as np
import sfxkit as k

OUT = sys.argv[1] if len(sys.argv) > 1 else 'out/A'
P = 'Idiophones/Struck Idiophones/'
KAL = 'Idiophones/Plucked Idiophones/Kalimba, Kenya/*.wav'
rng = np.random.default_rng(1729)


def room(x, wet=-15, tail=0.5, size=8.0, decay=0.22):
    return k.reverb(x, 'Room', wet_db=wet, tail=tail, size_m=size, decay_s=decay, predelay_ms=1.5,
                    width=130.0, high_cut_hz=13000.0, low_cut_hz=120.0, diffuse=80.0, early_level=70.0,
                    late_level=45.0, early_send=30.0)


def s(rel, idx=0):
    return k.load(k.vcsl(P + rel)[idx])


def kal(note, cents=0.0, length=None, damp=0.18):
    """A kalimba pluck at `note`, from the nearest recorded tine."""
    target = k.midi(note)
    f, m = k.nearest(KAL, target)
    x = k.varispeed(k.load(f), target - m + cents / 100)
    x = k.decay_env(x, tau=damp, start=0.02)  # the mbira's bottle-cap buzz rings long; damp it like a palm on the tine
    if length:
        x = k.cut(x, length, 60)
    return k.eq(k.hp(x, 220), ('pk', 450, -4.0, 1.0))


def tick(variant=0, semis=9.0, cents=0.0):
    """The core tactile click: a soft woodblock, pitched up so it reads small and precise."""
    files = k.vcsl(P + 'Woodblock/wood_click_pp_rr*.wav') + k.vcsl(P + 'Woodblock/wood_click_mp.wav')
    x = k.load(files[variant % len(files)])
    x = k.varispeed(x, semis + cents / 100)
    x = k.cut(x, 0.09, 25)
    return k.eq(k.hp(x, 400), ('pk', 2600, 3.0, 1.2), ('hs', 9000, -3.0, 0.7))


def grain(variant=0, semis=4.0):
    """A dry grain of beads (cabasa hit), the 'texture' layer under the tick."""
    files = k.vcsl(P + 'Cabasa/Cabasa1_Hit_rr*_Mid.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.hp(x, 2500), 0.06, 20)


def snap(variant=0, semis=3.0):
    """A latch: the quiet slapstick, shortened."""
    files = k.vcsl(P + 'Slapstick/slapstick_quiet_rr*.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.hp(x, 300), 0.08, 20)


def knock(variant=0, semis=0.0):
    files = k.vcsl(P + 'Claves/Claves2_Hit_v*_rr1_Mid.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.hp(x, 250), 0.25, 60)


def wood_key(note, cents=0.0, variant=0):
    """Claves retuned to a note: a short pitched wooden key (the claves ring near 2.4 kHz, about D7)."""
    files = k.vcsl(P + 'Claves/Claves1_Hit_v*_rr1_Mid.wav')
    x = k.load(files[variant % len(files)])
    x = k.varispeed(x, k.midi(note) - k.midi('D7') + cents / 100)
    x = k.decay_env(x, tau=0.07, start=0.01)
    return k.cut(k.hp(x, 300), 0.3, 40)


def ratchet_tick(semis=5.0):
    x = k.load(k.vcsl(P + 'Ratchet/Ratchet2_Crank_v1_rr1_Mid.wav')[0])
    return k.cut(k.hp(k.varispeed(x, semis), 600), 0.05, 15)


def bell(note, cents=0.0):
    """A single bell-tree bell (tiny, high), retuned."""
    target = k.midi(note)
    f, m = k.nearest(P + 'Bell Tree/Individual/*.wav', target)
    return k.hp(k.varispeed(k.load(f), target - m + cents / 100), 1500)


def thump(semis=-2.0, variant=0):
    files = k.vcsl('Membranophones/Struck Membranophones/Frame Drum/HDrumS_HitMuted_v2_rr*_Sum.wav')
    x = k.varispeed(k.load(files[variant % len(files)]), semis)
    return k.cut(k.eq(x, ('ls', 180, 2.0, 0.7), ('hs', 4000, -6.0, 0.7)), 0.35, 80)


def scrape(semis=4.0, length=0.22):
    x = k.load(k.vcsl(P + 'Guiro/Guiro_Hit_rr1_Mid.wav')[0])
    return k.cut(k.hp(k.varispeed(x, semis), 900), length, 50)


def chimes(length=0.9, semis=2.0):
    x = k.load(k.vcsl(P + 'Mark Trees/Legacy/windchimes_fastAsc1.wav')[0])
    return k.cut(k.hp(k.varispeed(x, semis), 2500), length, 300)


SOUNDS = {}
LADDER = ['G5', 'A5', 'B5', 'D6', 'E6', 'G6', 'A6']  # the wooden key climbs one step per mark

# 1. marks: tick (woodblock) + bead grain + a pitched wooden key; from mark 5 on, a tiny bell joins (the area fills up)
for i, note in enumerate(LADDER):
    j = rng.normal(0, 12)  # a few cents of drift so 64 marks never sound copied
    layers = [
        (tick(i, 9.0, j), 0.0, -3.0, 0.0),
        (tick(i + 1, 10.5, j), 0.016, -13.0, 0.1),           # the flam: a second, softer click 16 ms later
        (grain(i), 0.0, -15.0, -0.15),
        (wood_key(note, j, i), 0.003, 0.0, 0.0),
    ]
    if i >= 4:
        layers.append((bell(['D7', 'E7', 'G7'][i - 4]), 0.03, -20.0 + 2 * (i - 4), 0.35))
    SOUNDS['setup-mark-%d' % (i + 1)] = dict(tier='small', mix=room(k.mix(*layers), wet=-17, tail=0.4))

# 2. area done: the latch closes, two tines answer (B5 then D6 on the 75 ms grid), a short run of bells
layers = [
    (snap(0), 0.0, 0.0, 0.0),
    (tick(2, 7.0), 0.0, -6.0, 0.0),
    (kal('B5', 0, 0.8), 0.006, -4.0, -0.1),
    (kal('D6', 0, 0.9), 0.081, -3.0, 0.1),
    (bell('G6'), 0.15, -15.0, -0.4), (bell('B6'), 0.19, -16.0, 0.0), (bell('D7'), 0.23, -17.0, 0.4),
    (chimes(0.7, 3.0), 0.16, -21.0, None),
]
SOUNDS['setup-area-done'] = dict(tier='large', mix=room(k.mix(*layers), wet=-14, tail=0.8, decay=0.35))

# 3. area start (turn to the next wall): a short scrape (the turn) lands on a soft low thump and a low tine
layers = [
    (scrape(3.0, 0.18), 0.0, -4.0, -0.3),
    (thump(-1.0), 0.07, 0.0, 0.0),
    (kal('G3', 0, 0.6), 0.075, -5.0, 0.0),
    (tick(3, 4.0), 0.07, -10.0, 0.0),
]
SOUNDS['setup-area-start'] = dict(tier='mid', mix=room(k.mix(*layers), wet=-15, tail=0.6, decay=0.3))

# 4. done (tracker map saved): latch, a kalimba arpeggio on the 75 ms grid, chimes, a soft low thump underneath
arp = ['G4', 'B4', 'D5', 'G5']
layers = [(snap(1), 0.0, -2.0, 0.0), (thump(-3.0, 1), 0.0, -4.0, 0.0)]
for n, note in enumerate(arp):
    layers.append((kal(note, rng.normal(0, 6), 1.1), 0.075 * n + 0.004, -3.0 + (1.0 if n == 3 else 0.0), (n - 1.5) * 0.2))
layers += [(kal('D6', 0, 1.2), 0.30, -8.0, 0.25), (chimes(1.1, 2.0), 0.28, -18.0, None),
           (bell('G7'), 0.38, -18.0, 0.5)]
SOUNDS['done'] = dict(tier='large', mix=room(k.mix(*layers), wet=-13, tail=1.0, decay=0.45, size=10.0))

# 5. stop: two dull knocks falling a fourth, damped; a muted thump. No ring, no sparkle
layers = [
    (k.lp(knock(0, -2.0), 3500), 0.0, 0.0, 0.0),
    (k.lp(knock(1, -7.0), 2500), 0.11, -1.0, 0.0),
    (thump(-4.0), 0.11, -3.0, 0.0),
    (kal('D4', 0, 0.25), 0.112, -9.0, 0.0),
]
SOUNDS['stop'] = dict(tier='large', mix=room(k.mix(*layers), wet=-18, tail=0.4))

# 6. attention: a double knock on the door (claves, 110 ms apart) and one bright tine that rings
layers = [
    (knock(2, 3.0), 0.0, 0.0, -0.05),
    (knock(0, 3.0), 0.11, -1.5, 0.05),
    (kal('E6', 0, 0.7), 0.112, -6.0, 0.0),
    (bell('E7'), 0.12, -16.0, 0.3),
]
SOUNDS['attention'] = dict(tier='mid', mix=room(k.mix(*layers), wet=-15, tail=0.6))

# 7. connect: a ratchet tick and a latch (it clicks in), then two tines rising a fifth
layers = [
    (ratchet_tick(4.0), 0.0, -3.0, -0.2),
    (snap(2, 5.0), 0.035, -2.0, 0.0),
    (kal('G4', 0, 0.5), 0.04, -5.0, -0.1),
    (kal('D5', 0, 0.6), 0.115, -5.0, 0.1),
]
SOUNDS['connect'] = dict(tier='small', mix=room(k.mix(*layers), wet=-16, tail=0.5))

# 8. disconnect: the reverse gesture: a release click, then the tines fall, muted
rel = k.fade(k.load(k.vcsl(P + 'Slapstick/slapstick_quiet_rr1.wav')[0])[::-1].copy()[-int(0.05 * k.SR):], 30, 2)
layers = [
    (k.hp(k.varispeed(rel, 2.0), 400), 0.0, -6.0, 0.1),
    (tick(4, 5.0), 0.045, -3.0, 0.0),
    (k.lp(kal('D5', 0, 0.35), 3000), 0.05, -5.0, 0.1),
    (k.lp(kal('G4', 0, 0.45), 2500), 0.125, -5.0, -0.1),
]
SOUNDS['disconnect'] = dict(tier='small', mix=room(k.mix(*layers), wet=-17, tail=0.5))

TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
meta = {}
for name, d in SOUNDS.items():
    y = k.finish(d['mix'], lufs=TIERS[d['tier']])
    k.write('%s/%s.wav' % (OUT, name), y)
    meta[name] = dict(tier=d['tier'], seconds=round(len(y) / k.SR, 3))
json.dump(dict(set='A', sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'), ensure_ascii=False, indent=1)
print('A done', len(meta))
