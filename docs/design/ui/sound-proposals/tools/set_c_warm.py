"""Proposal C v3 — "Warm" (温もりの合奏): a small acoustic ensemble, recorded instruments in a warm hall.

Idea: setup takes a few minutes of standing and turning; the sounds keep you company like a small ensemble.
Version 3 (after the owner's spectrogram comparison: v2 was a few bright lines with black between them):
every event is played by the whole ensemble, not by one or two instruments.
- the pitch: harp, marimba and soft vibraphone in unison (string, wood and metal at once)
- the floor: a low harp string and a low marimba on F, so the harmonics start at 87 Hz and fill the low mids
- a soft chord bed (vibraphone) between the floor and the pitch
- the strike: a xylophone click an octave up, a balafon (gourd-resonated, buzzing) an octave down, a felt thump
  on a frame drum, a grain of shaker and cabasa
- the bus: parallel soft saturation and parallel compression (the decays and the noise of the strike come up
  next to the pitch), early reflections and a short hall
Rhythm: one success = one hit. Two-note sounds are "ta-taan": an eighth note then a quarter note at
quarter = 240 BPM (eighth = 125 ms; the onsets of the Meta FirstHand notification jingle sit on the same grid).
Every recording is from VCSL (CC0 1.0).
"""
import sys, json
import numpy as np
import pedalboard as pb
import sfxkit as k

OUT = sys.argv[1] if len(sys.argv) > 1 else '../C'
P = 'Idiophones/Struck Idiophones/'
M = 'Membranophones/Struck Membranophones/'
EIGHTH = 0.125          # ta-taan: the first note is an eighth, the second a quarter
SIXTEENTH = EIGHTH / 2  # arpeggios run on sixteenths
rng = np.random.default_rng(3303)


# ---------- instruments ----------
def tuned(rel_glob, note, cents=0.0, length=None, damp=None, fout=60, onset=True, damp_start=0.02):
    target = k.note(note)
    f, m = k.nearest(rel_glob, target)
    x = k.varispeed(k.load(f, onset=onset), target - m + cents / 100)
    if damp:
        x = k.decay_env(x, tau=damp, start=damp_start)
    if length:
        x = k.cut(x, length, fout)
    return k.norm(x)


def harp(n, length=0.5, damp=0.16, dyn='mf', cents=0.0):
    return k.hp(tuned('Chordophones/Composite Chordophones/Concert Harp/KSHarp_*_%s*.wav' % dyn, n, cents, length, damp), 70)


def marimba(n, length=0.3, dyn='med'):
    return k.hp(tuned(P + 'Marimba/Marimba_hit_Outrigger_*_%s_01.wav' % dyn, n, 0, length), 70)


def vibes(n, length=0.45, damp=0.2, dyn='v2'):
    return k.hp(tuned(P + 'Vibraphone/Soft Mallets/Vibes_soft_*_%s_*.wav' % dyn, n, 0, length, damp), 90)


def xylo(n, length=0.18, mallet='Medium', dyn='pp'):
    return k.hp(tuned(P + 'Xylophone/%s Mallets/Xylo_%s_*_%s_01_far.wav' % (mallet, mallet, dyn), n, 0, length), 200)


def balafon(n, length=0.3, vl=2):
    return k.hp(tuned(P + 'Balafon/Soft Mallet/EthnicXylo_softM_*_vl%d_*.wav' % vl, n, 0, length), 110)


def glock(n, length=0.9):
    return k.hp(tuned(P + 'Glockenspiel/glock_soft_*.wav', n, 0, length), 800)


def chime(n, length=1.2, damp=None):
    return k.hp(tuned(P + 'Hand Chimes/sus_*_r01_main.wav', n, 0, length, damp), 150)


def tubular(n, length=2.0, dyn='p'):
    return k.hp(tuned(P + 'Tubular Bells 1/chimes_*_%s_*.wav' % dyn, n, 0, length), 120)


def glass(n, length=1.6, att_ms=180):
    target = k.note(n)
    f, m = k.nearest('Idiophones/Friction Idiophones/Wine Glasses/Sustains/Slow/*.wav', target)
    x = k.norm(k.varispeed(k.load(f, onset=False)[int(0.3 * k.SR):], target - m), window=0.5)
    return k.fade(k.cut(k.hp(x, 300), length, 500), att_ms, 400)


def thump(semis=0.0, rr=1, length=0.22, tau=0.05, muted=True):
    f = k.vcsl(M + 'Frame Drum/HDrumL_Hit%s_v3_rr%d_Sum.wav' % ('Muted' if muted else '', rr))[0]
    x = k.decay_env(k.norm(k.varispeed(k.load(f), semis)), tau, 0.01)
    return k.cut(k.eq(x, ('hs', 2500, -9.0, 0.7), ('ls', 110, 3.0, 0.7)), length, 80)


def timpani(semis=0.0, rr=1, length=1.2):
    f = k.vcsl(M + 'Timpani 1/Hit/Timpani1_Hit_v2_rr%d_Sum.wav' % rr)[0]
    return k.cut(k.eq(k.norm(k.varispeed(k.load(f), semis)), ('hs', 3000, -6.0, 0.7)), length, 300)


def log_drum(semis=0.0, v=2, length=0.4):
    f = k.vcsl(P + 'Slit Drum/LogDrumLo_MedM_v%d_rr1_Sum.wav' % v)[0]
    return k.cut(k.norm(k.varispeed(k.load(f), semis)), length, 120)


def shaker(rr=1, length=0.12):
    f = k.vcsl(P + 'Shaker, Small/Mid_ShakerHighFaster_Down_rr%d.wav' % rr)[0]
    return k.cut(k.norm(k.hp(k.load(f), 2500), window=0.05), length, 60)


def cabasa(rr=1, length=0.08):
    return k.cut(k.norm(k.hp(k.load(k.vcsl(P + 'Cabasa/Cabasa1_Hit_rr%d_Mid.wav' % rr)[0]), 4000), window=0.05), length, 50)


def cabasa_rub(v=1, rr=1, length=0.5):
    x = k.load(k.vcsl(P + 'Cabasa/Cabasa1_Rub_v%d_rr%d_Mid.wav' % (v, rr))[0])
    return k.cut(k.norm(k.hp(x, 1500), window=0.4), length, 60)


def sleigh(rr=1, length=0.8):
    return k.cut(k.norm(k.hp(k.load(k.vcsl(P + 'Sleigh Bells/Sleighbells_Hit_rr%d_Mid.wav' % rr)[0]), 3000)), length, 300)


# ---------- the ensemble ----------
def ensemble(n, length=0.5, damp=0.16, floor='F2', bed=('A3', 'C4'), level=0.0, click=True, buzz=True,
             strike=True, rr=1, spread=0.1):
    """One event played by the whole ensemble: pitch (harp + marimba + vibes), floor, bed and strike."""
    m = k.midi(n)
    # every recording is levelled by its strike (k.norm), so these gains are the balance we hear
    items = [
        (harp(n, length, damp), 0.0, 0.0, -spread),
        (marimba(n, min(length, 0.32), 'med'), 0.0, -3.0, spread),
        (vibes(n, length, damp * 1.25), 0.0, -7.0, 0.0),
    ]
    if click:
        items.append((xylo(m + 12, 0.18), 0.0, -12.0, 2 * spread))
    if buzz:
        items.append((balafon(m - 12, 0.3, 2), 0.0, -14.0, 0.0))
    if floor:
        items += [(harp(floor, length + 0.1, damp * 1.1, 'f'), 0.0, -5.0, 0.0),
                  (marimba(k.midi(floor) + 12, 0.35, 'soft'), 0.0, -8.0, -spread)]
    for j, b in enumerate(bed or ()):
        items.append((vibes(b, length * 0.9, damp * 0.9), 0.004 * (j + 1), -14.0 - j, (-0.3, 0.3)[j % 2]))
    if strike:
        items += [(thump(0.0, rr, 0.2), 0.0, -9.0, 0.0),
                  (shaker(rr, 0.12), 0.0, -18.0, -0.25), (cabasa(rr, 0.08), 0.0, -18.0, 0.25)]
    return k.gain(k.mix(*items), level)


def warm(x, drive=4.0, mix_db=-12.0):
    """Parallel soft saturation: harmonics between the partials, the attack untouched."""
    sat = k.fx(x, pb.Gain(gain_db=drive), pb.Distortion(drive_db=6.0), pb.LowpassFilter(cutoff_frequency_hz=9000))
    return k.mix((x, 0, 0.0), (sat, 0, mix_db))


def glue(x, comp_db=-6.0):
    """A wide dip where the plucked fundamentals pile up, a little low and high shelf, parallel compression."""
    y = k.eq(x, ('pk', 550, -3.0, 0.6), ('ls', 140, 3.0, 0.7), ('hs', 5000, 3.0, 0.7))
    c = k.fx(y, pb.Compressor(threshold_db=-36, ratio=6, attack_ms=4, release_ms=90), pb.Gain(gain_db=12))
    return k.mix((y, 0, 0.0), (c, 0, comp_db))


def room(x, wet=-12):
    return k.reverb(x, 'EarlyReflections', wet_db=wet, tail=0.3, size_m=12.0, width=120.0, low_cut_hz=120.0,
                    high_cut_hz=12000.0)


def hall(x, wet=-16, decay=0.8, tail=0.8, size=22.0):
    return k.reverb(x, 'Hall', wet_db=wet, tail=tail, size_m=size, decay_s=decay, predelay_ms=8.0, width=125.0,
                    low_cut_hz=110.0, high_cut_hz=13000.0, diffuse=90.0, modulation=12.0, early_level=60.0,
                    late_level=50.0)


def bus(x, hall_wet=-16, decay=0.8, tail=0.8, size=22.0, room_wet=-12):
    return hall(room(glue(warm(x)), room_wet), hall_wet, decay, tail, size)


SOUNDS = {}
# 1. marks: one hit per success. The pitch climbs F major 9 one chord tone at a time over an F floor:
#    F A C E G | A C; the 8th success is the area-done chord.
LADDER = ['F4', 'A4', 'C5', 'E5', 'G5', 'A5', 'C6']
for i, n in enumerate(LADDER):
    y = ensemble(n, 0.5, 0.16, rr=1 + i % 2, spread=(i - 3) * 0.04 + 0.1)
    SOUNDS['setup-mark-%d' % (i + 1)] = dict(tier='small', mix=bus(y))

# 2. area done (the 8th success): the whole chord at once. A harp strums F maj 9 upward (12 ms apart, heard as one
#    gesture), vibraphone and tubular bell hold it, glockenspiel and sleigh bells on top, timpani underneath.
strum = ['F2', 'C3', 'F3', 'A3', 'C4', 'E4', 'G4', 'C5']
y = k.mix(*[(harp(n, 1.4, 0.6, 'f'), 0.012 * j, -2.0 - j * 0.4, -0.35 + 0.1 * j) for j, n in enumerate(strum)],
          (ensemble('F5', 1.2, 0.5, floor=None, bed=('A4', 'E5'), click=True, rr=2), 0.0, -2.0),
          (tubular('F4', 1.8), 0.0, -12.0, 0.1), (glock('C7', 1.0), 0.03, -14.0, 0.35),
          (sleigh(1, 0.9), 0.0, -22.0, -0.2), (timpani(-3.0, 1, 1.2), 0.0, -8.0, 0.0))
SOUNDS['setup-area-done'] = dict(tier='large', mix=bus(y, hall_wet=-12, decay=1.5, tail=1.8, size=28.0, room_wet=-14))

# 3. area start ("turn to the next wall"): a cabasa rubbed upward swells into a low wooden hit (log drum,
#    marimba and harp on C under an F floor) with a hand chime a fifth up. Motion first, then a place.
rub = k.fade(k.decay_env(cabasa_rub(1, 1, 0.32), 0.5), 220, 30)
y = k.mix((rub, 0.0, -10.0, -0.3),
          (ensemble('C4', 0.7, 0.25, floor='F2', bed=('F3',), click=False, rr=2), 0.25, 0.0),
          (log_drum(-2.0, 2, 0.4), 0.25, -6.0, 0.0), (chime('C5', 1.0, damp=0.35), 0.255, -9.0, 0.2))
SOUNDS['setup-area-start'] = dict(tier='mid', mix=bus(y, hall_wet=-14, decay=1.2, tail=1.4))

# 4. done (tracker map saved): a sixteenth-note run (C4 F4 A4 C5) lands on the downbeat of a big F maj 9:
#    harp strum, vibraphone, tubular bell, hand chime, wine glass blooming underneath, timpani and sleigh bells.
run = ['C4', 'F4', 'A4', 'C5']
items = [(ensemble(n, 0.3, 0.12, floor=None, bed=None, buzz=False, strike=False, rr=1 + j % 2, spread=-0.3 + 0.15 * j),
          SIXTEENTH * j, -3.0, None) for j, n in enumerate(run)]
t_land = SIXTEENTH * len(run)
chord = ['F2', 'C3', 'F3', 'A3', 'E4', 'G4', 'C5', 'F5']
items += [(harp(n, 2.0, 0.9, 'f'), t_land + 0.01 * j, -2.0 - 0.4 * j, -0.35 + 0.1 * j) for j, n in enumerate(chord)]
items += [(ensemble('A5', 1.8, 0.8, floor=None, bed=('C5', 'E5'), rr=1), t_land, -3.0, None),
          (tubular('F4', 2.4), t_land, -10.0, 0.1), (chime('C6', 1.8), t_land + 0.03, -11.0, 0.3),
          (glock('A6', 1.0), t_land + 0.06, -15.0, 0.4), (glass('C5', 1.8, 250), 0.05, -15.0, None),
          (timpani(-3.0, 2, 1.6), t_land, -6.0, 0.0), (sleigh(2, 1.2), t_land, -20.0, -0.25)]
SOUNDS['done'] = dict(tier='large', mix=bus(k.mix(*items), hall_wet=-11, decay=1.7, tail=2.0, size=30.0, room_wet=-14))

# 5. stop: ta-taan falling a minor third (C5, then A4) over a D floor: the chord turns minor. Muted, dark, short.
y = k.mix((ensemble('C5', 0.12, 0.05, floor=None, bed=None, click=False, buzz=False, rr=1), 0.0, -2.0),
          (ensemble('A4', 0.45, 0.14, floor='D2', bed=('F3', 'A3'), click=False, rr=2), EIGHTH, 0.0),
          (thump(-2.0, 2, 0.3, tau=0.08), EIGHTH, -4.0, 0.0))
SOUNDS['stop'] = dict(tier='large', mix=bus(k.lp(y, 4500), hall_wet=-18, decay=0.8, tail=0.8))

# 6. attention: ta-taan on the same note (E5): a hand chime rings it twice over the ensemble, like a bell that calls.
y = k.mix((chime('E5', 0.12, damp=0.05), 0.0, 0.0, -0.15),
          (ensemble('E5', 0.12, 0.05, floor=None, bed=None, buzz=False, rr=1), 0.0, -6.0),
          (chime('E5', 1.0), EIGHTH, 0.0, 0.15),
          (ensemble('E5', 0.6, 0.2, floor='C3', bed=('G3', 'C4'), rr=2), EIGHTH, -4.0))
SOUNDS['attention'] = dict(tier='mid', mix=bus(y, hall_wet=-14, decay=1.1, tail=1.2))

# 7. connect: ta-taan rising a fifth (F4, then C5): the second note lands with the floor and the bed.
y = k.mix((ensemble('F4', 0.12, 0.05, floor=None, bed=None, buzz=False, rr=1), 0.0, -2.0),
          (ensemble('C5', 0.6, 0.2, floor='F2', bed=('A3', 'F4'), rr=2), EIGHTH, 0.0),
          (glock('C7', 0.6), EIGHTH + 0.005, -18.0, 0.3))
SOUNDS['connect'] = dict(tier='small', mix=bus(y, hall_wet=-15, decay=1.0, tail=1.0))

# 8. disconnect: the same fifth falling (C5, then F4); the second note is damped and darker.
y = k.mix((ensemble('C5', 0.12, 0.05, floor=None, bed=None, buzz=False, rr=1), 0.0, -2.0),
          (ensemble('F4', 0.4, 0.1, floor='F2', bed=('C4',), click=False, rr=2), EIGHTH, 0.0))
SOUNDS['disconnect'] = dict(tier='small', mix=bus(k.lp(y, 5000), hall_wet=-17, decay=0.8, tail=0.8))

TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
if __name__ == '__main__':
    meta = {}
    for name, d in SOUNDS.items():
        y = k.finish(d['mix'], lufs=TIERS[d['tier']], hp_hz=45.0)
        k.write('%s/%s.wav' % (OUT, name), y)
        meta[name] = dict(tier=d['tier'], seconds=round(len(y) / k.SR, 3))
    json.dump(dict(set='C', version=3, sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'),
              ensure_ascii=False, indent=1)
    print('C v3 done', len(meta))
