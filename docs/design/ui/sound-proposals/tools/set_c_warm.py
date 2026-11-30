"""Proposal C v4 — "Warm" (温もりの合奏): a small acoustic ensemble, recorded instruments in a warm hall.

The timbre is version 3's (every event played by the whole ensemble: pitch on harp, marimba and vibraphone;
a low floor; strike layers; balafon, shaker and cabasa between the partials; parallel saturation and
compression; recordings levelled by their strike). Version 4 replaces what the notes do with the shared score
(score.py): a chord per area, marks by direction, a figure of its own for each scene.
Every recording is from VCSL (CC0 1.0).
"""
import sys, json
import numpy as np
import pedalboard as pb
import sfxkit as k
import score as S

OUT = sys.argv[1] if len(sys.argv) > 1 else '../C'
P = 'Idiophones/Struck Idiophones/'
M = 'Membranophones/Struck Membranophones/'
rng = np.random.default_rng(4404)


# ---------- instruments ----------
def tuned(rel_glob, note, cents=0.0, length=None, damp=None, fout=60, onset=True, damp_start=0.02):
    target = k.note(note)
    f, m = k.nearest(rel_glob, target)
    x = k.varispeed(k.center(k.load(f, onset=onset)), target - m + cents / 100)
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
    x = k.norm(k.varispeed(k.center(k.load(f, onset=False)[int(0.3 * k.SR):]), target - m), window=0.5)
    return k.fade(k.cut(k.hp(x, 300), length, 500), att_ms, 400)


def thump(semis=0.0, rr=1, length=0.22, tau=0.05, muted=True):
    f = k.vcsl(M + 'Frame Drum/HDrumL_Hit%s_v3_rr%d_Sum.wav' % ('Muted' if muted else '', rr))[0]
    x = k.decay_env(k.norm(k.varispeed(k.center(k.load(f)), semis)), tau, 0.01)
    return k.cut(k.eq(x, ('hs', 2500, -9.0, 0.7), ('ls', 110, 3.0, 0.7)), length, 80)


def timpani(semis=0.0, rr=1, length=1.2):
    f = k.vcsl(M + 'Timpani 1/Hit/Timpani1_Hit_v2_rr%d_Sum.wav' % rr)[0]
    return k.cut(k.eq(k.norm(k.varispeed(k.center(k.load(f)), semis)), ('hs', 3000, -6.0, 0.7)), length, 300)


def log_drum(semis=0.0, v=2, length=0.4):
    f = k.vcsl(P + 'Slit Drum/LogDrumLo_MedM_v%d_rr1_Sum.wav' % v)[0]
    return k.cut(k.norm(k.varispeed(k.center(k.load(f)), semis)), length, 120)


def shaker(rr=1, length=0.12):
    f = k.vcsl(P + 'Shaker, Small/Mid_ShakerHighFaster_Down_rr%d.wav' % rr)[0]
    return k.cut(k.norm(k.hp(k.center(k.load(f)), 2500), window=0.05), length, 60)


def cabasa(rr=1, length=0.08):
    return k.cut(k.norm(k.hp(k.center(k.load(k.vcsl(P + 'Cabasa/Cabasa1_Hit_rr%d_Mid.wav' % rr)[0])), 4000), window=0.05), length, 50)


def cabasa_rub(v=1, rr=1, length=0.5):
    x = k.center(k.load(k.vcsl(P + 'Cabasa/Cabasa1_Rub_v%d_rr%d_Mid.wav' % (v, rr))[0]))
    return k.cut(k.norm(k.hp(x, 1500), window=0.4), length, 60)


def sleigh(rr=1, length=0.8):
    return k.cut(k.norm(k.hp(k.center(k.load(k.vcsl(P + 'Sleigh Bells/Sleighbells_Hit_rr%d_Mid.wav' % rr)[0])), 3000)), length, 300)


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




def up(n, semis=12):
    return k.midi(n) + semis


def strike(rr=1, level=0.0, click_note=None, dark=False):
    """The strike shared by every event: a felt thump, a grain of shaker and cabasa, and a xylophone click."""
    items = [(thump(0.0, rr, 0.2), 0.0, -9.0, 0.0), (shaker(rr, 0.12), 0.0, -18.0 - (4 if dark else 0), -0.25),
             (cabasa(rr, 0.08), 0.0, -18.0 - (4 if dark else 0), 0.25)]
    if click_note is not None and not dark:
        items.append((xylo(click_note, 0.18), 0.0, -12.0, 0.0))
    return k.gain(k.mix(*items), level)


def voice(n, length=0.45, damp=0.15, accent=0.0, pan=0.0, bright=0.0, wood=0.0):
    """The pitch on three instruments at once (string, wood, metal). bright adds glockenspiel, wood more marimba."""
    items = [(harp(n, length, damp), 0.0, 0.0, pan - 0.05), (marimba(n, min(length, 0.32), 'med'), 0.0, -3.0 + wood, pan + 0.05),
             (vibes(n, length, damp * 1.25), 0.0, -7.0, pan)]
    if bright > 0:
        items.append((glock(up(n), 0.5), 0.0, -16.0 + bright, pan))
    return k.gain(k.mix(*items), accent)


def floor(chord, length=0.6, damp=0.17, bed=True):
    c = S.CHORDS[chord]
    items = [(harp(c['root'], length, damp, 'f'), 0.0, -5.0, 0.0), (marimba(up(c['root']), 0.35, 'soft'), 0.0, -8.0, 0.0)]
    if bed:
        items += [(vibes(b, length * 0.9, damp * 0.9), 0.004 * (j + 1), -15.0 - j, (-0.3, 0.3)[j % 2])
                  for j, b in enumerate(c['bed'])]
    return k.mix(*items)


def mark(chord, direction, n):
    """One success: the direction's chord tone. Down is darker and woodier, up brighter; left and right are
    panned. The second success of a direction adds the octave above (that direction is complete)."""
    tone = S.CHORDS[chord]['tones'][direction]
    pan = S.PAN[direction]
    bright = {'up': 4.0, 'down': -99.0}.get(direction, 0.0)
    wood = 2.0 if direction == 'down' else 0.0
    items = [(voice(tone, 0.45, 0.15, pan=pan, bright=bright, wood=wood), 0.0, 0.0),
             (floor(chord, 0.55, 0.16), 0.0, 0.0),
             (balafon(k.midi(tone) - 12, 0.3, 2), 0.0, -14.0, pan),
             (strike(1 + n % 2, click_note=None if direction == 'down' else up(tone), dark=direction == 'down'), 0.0, 0.0)]
    if n == 2:
        items += [(harp(up(tone), 0.5, 0.18), 0.006, -4.0, pan), (vibes(up(tone), 0.5, 0.2), 0.006, -9.0, pan),
                  (glock(up(tone, 24), 0.4), 0.006, -18.0, pan)]
    return k.gain(k.mix(*items), 1.0 if n == 2 else 0.0)


def area_done(chord):
    """The area's chord at once, with a suspension that settles one eighth later (the identity cell)."""
    c = S.CHORDS[chord]
    sus, res = c['sus']
    tones = [t for t in c['tones'].values() if t != res]
    items = [(voice(t, 1.2, 0.5), 0.012 * j, -3.0 - 0.5 * j, (-0.35, -0.1, 0.15, 0.35)[j % 4]) for j, t in enumerate(tones)]
    items += [(floor(chord, 1.4, 0.6), 0.0, 0.0),
              (strike(2, click_note=up(c['tones']['up'])), 0.0, 0.0),
              (k.decay_env(voice(sus, 0.4, 0.4, accent=1.0), 0.03, S.EIGHTH - 0.01), 0.0, -1.0, 0.1),   # the suspension, damped at the resolution
              (voice(res, 1.2, 0.5), S.EIGHTH, 0.0, 0.1),                                              # it settles
              (glock(up(res, 12), 0.9), S.EIGHTH + 0.004, -15.0, 0.3),
              (tubular(c['tones']['down'], 1.6), 0.0, -14.0, -0.1),
              (sleigh(1, 0.7), 0.0, -24.0, -0.2)]
    if chord in ('f', 'c7'):
        items.append((timpani(-3.0 if chord == 'f' else -8.0, 1, 1.2), 0.0, -9.0, 0.0))
    return k.mix(*items)


def area_start(chord):
    """The turn to the next wall: a cabasa rubbed louder, moving from left to right (the user turns right),
    landing on the new chord's root and fifth, low and open."""
    c = S.CHORDS[chord]
    rub = k.pan_sweep(k.fade(k.decay_env(cabasa_rub(1, 1, 0.3), 0.5), 200, 30), -0.7, 0.6)
    t = 0.24
    items = [(rub, 0.0, -9.0),
             (floor(chord, 0.9, 0.3, bed=False), t, 0.0),
             (voice(c['bed'][1], 0.7, 0.25), t, -4.0, 0.25),
             (log_drum(-2.0, 2, 0.4), t, -6.0, 0.0),
             (strike(2, dark=True), t, -2.0)]
    return k.mix(*items)


def done():
    """The map is saved: the dominant seventh rises (C E G on sixteenths, B flat on an eighth) and B flat falls to
    A over a full F: the cadence the whole setup has been walking towards."""
    items = [(voice(n, 0.3, 0.12, accent=1.5 if j == 0 else 0.0, pan=-0.3 + 0.12 * j), t, -2.0)
             for j, (n, t) in enumerate(S.DONE_RUN)]
    items += [(harp('C3', 0.5, 0.3, 'f'), 0.0, -6.0, 0.0), (marimba('C3', 0.3, 'soft'), 0.0, -9.0, 0.0),
              (strike(1, click_note=up('C5')), 0.0, -1.0)]
    t = S.DONE_LAND
    items += [(harp(n, 2.2, 1.0, 'f'), t + 0.01 * j, -2.0 - 0.4 * j, -0.35 + 0.1 * j) for j, n in enumerate(S.DONE_CHORD)]
    items += [(voice(S.DONE_TOP, 2.0, 0.9, accent=1.0), t, 0.0, 0.0),
              (vibes('C5', 1.8, 0.8), t + 0.01, -9.0, -0.2), (vibes('E5', 1.8, 0.8), t + 0.02, -10.0, 0.2),
              (tubular('F4', 2.4), t, -11.0, 0.1), (chime('C6', 1.8), t + 0.03, -12.0, 0.3), (glock('A6', 1.0), t + 0.05, -16.0, 0.4),
              (glass('C5', 1.8, 250), t - 0.1, -16.0, None), (timpani(-3.0, 2, 1.6), t, -6.0, 0.0),
              (strike(2, click_note=up(S.DONE_TOP)), t, 0.0), (sleigh(2, 1.2), t, -21.0, -0.25)]
    return k.mix(*items)


def attention():
    """A call of four notes (eighth eighth sixteenth sixteenth) on hand chimes and glockenspiel over the ensemble:
    down a fifth, up a third, the top note again. The brightest, most rhythmic sound of the set."""
    items = []
    for j, (n, t) in enumerate(S.ATTENTION):
        last = j == len(S.ATTENTION) - 1
        acc = 2.0 if j == 0 else (1.0 if last else 0.0)
        items += [(chime(n, 1.0 if last else 0.14, damp=None if last else 0.05), t, acc, (-0.15, 0.1, -0.05, 0.15)[j]),
                  (glock(up(n), 0.8 if last else 0.12), t, -12.0 + acc, 0.0),
                  (voice(n, 0.5 if last else 0.12, 0.2 if last else 0.04), t, -6.0 + acc, 0.0)]
    items += [(floor('f', 0.8, 0.3), 0.0, -4.0), (strike(1, click_note=up('C6')), 0.0, 0.0)]
    return k.mix(*items)


def tuning(n, cents_from, cents_to, length, tau=0.06, start=0.0, spread=0.35):
    """A held note doubled by two voices detuned in opposite directions, so it beats; the detuning moves from
    cents_from to cents_to (exponentially, time constant tau) after `start`. In tune, the beating stops."""
    def f(sign):
        return lambda t: sign * np.where(t < start, cents_from, cents_to + (cents_from - cents_to) * np.exp(-(t - start) / tau))
    x = voice(n, length + 0.1, 0.35)
    lo, hi = k.bend(x, f(-1)), k.bend(x, f(+1))
    m = min(len(lo), len(hi))
    return k.cut(k.mix((lo[:m], 0.0, -3.0, -spread), (hi[:m], 0.0, -3.0, spread)), length, 80)


def connect():
    """Tuning in: a grace note a fourth below, then the dyad F + A, each note doubled out of tune so it beats
    (rough), locking in tune within about 0.1 s; the floor and a click arrive as it locks."""
    a, b = S.PAIR
    t = S.GRACE
    items = [(voice(S.PAIR_GRACE, 0.1, 0.03), 0.0, -3.0, -0.1),
             (tuning(a, S.TUNE_CENTS, 0, 0.6, tau=0.035), t, 0.0),
             (tuning(b, S.TUNE_CENTS, 0, 0.6, tau=0.035), t, -1.0),
             (floor('f', 0.6, 0.2, bed=False), t + 0.09, -2.0),
             (strike(2, click_note=up(b)), t + 0.09, -2.0)]
    return k.mix(*items)


def disconnect():
    """Drifting out: the dyad F + A starts in tune, each note splits into two voices drifting apart (beating) while
    the sound darkens; one eighth later a low C is cut short."""
    a, b = S.PAIR
    items = [(tuning(a, 0, S.TUNE_CENTS * 1.3, 0.4, tau=0.08, start=0.03, spread=0.5), 0.0, 0.0),
             (tuning(b, 0, S.TUNE_CENTS * 1.3, 0.4, tau=0.08, start=0.03, spread=0.5), 0.0, -1.0),
             (strike(1, click_note=up(a)), 0.0, -3.0),
             (k.cut(voice(S.PAIR_DROP, 0.12, 0.04, wood=2.0), 0.09, 30), S.EIGHTH, -3.0, 0.0),
             (k.cut(thump(-2.0, 2, 0.1, tau=0.03), 0.09, 20), S.EIGHTH, -8.0, 0.0)]
    y = k.mix(*items)
    t = np.arange(len(y)) / k.SR
    lp = k.lp(y, 1800)
    w = np.clip((t - 0.05) / 0.25, 0, 1)[:, None]   # the sound darkens as it drifts
    return (y * (1 - w) + lp * w).astype(np.float32)


def stop():
    """Stopped: a dissonant cluster (F, B, C) hit three times, slowing down and sagging, muted; the last is the
    longest. No melody: it sounds like something jamming to a halt."""
    items = []
    for j, (t, semis, db) in enumerate(S.STOP_HITS):
        last = j == len(S.STOP_HITS) - 1
        length = 0.5 if last else 0.1
        for i, n in enumerate(S.STOP_CLUSTER):
            m = k.midi(n) + semis
            items += [(harp(m, length, 0.12 if last else 0.04, 'mf'), t, db - i, (-0.2, 0.0, 0.2)[i]),
                      (marimba(m, min(length, 0.3), 'med'), t, db - 3 - i, 0.0)]
        items += [(thump(-3.0 + semis, 1 + j % 2, 0.3 if last else 0.12, tau=0.08 if last else 0.04, muted=True), t, db - 2, 0.0),
                  (log_drum(-5.0 + semis, 1, 0.3 if last else 0.1), t, db - 7, 0.0)]
    items.append((harp('F2', 0.6, 0.2, 'f'), S.STOP_HITS[-1][0], -6.0, 0.0))
    return k.lp(k.mix(*items), 3500)


def build():
    """name -> (tier, recipe); recipes run only when asked for."""
    sounds = {}
    for c in S.CHORDS:
        for n in (1, 2):
            for d in S.DIRECTIONS:
                sounds[S.mark_name(c, d, n)] = ('small', lambda c=c, d=d, n=n: bus(mark(c, d, n)))
        sounds['setup-area-done-%s' % c] = ('large', lambda c=c: bus(area_done(c), hall_wet=-12, decay=1.5, tail=1.8,
                                                                     size=28.0, room_wet=-14))
        sounds['setup-area-start-%s' % c] = ('mid', lambda c=c: bus(area_start(c), hall_wet=-14, decay=1.2, tail=1.4))
    sounds['done'] = ('large', lambda: bus(done(), hall_wet=-11, decay=1.7, tail=2.0, size=30.0, room_wet=-14))
    sounds['stop'] = ('large', lambda: bus(stop(), hall_wet=-18, decay=0.8, tail=0.8))
    sounds['attention'] = ('mid', lambda: bus(attention(), hall_wet=-14, decay=1.1, tail=1.2))
    sounds['connect'] = ('small', lambda: bus(connect(), hall_wet=-15, decay=1.0, tail=1.0))
    sounds['disconnect'] = ('small', lambda: bus(disconnect(), hall_wet=-17, decay=0.8, tail=0.8))
    return sounds


TIERS = {'small': -26.0, 'mid': -23.0, 'large': -20.0}
if __name__ == '__main__':
    only = sys.argv[2:]   # optional: build only these names
    meta = {}
    for name, (tier, recipe) in build().items():
        if only and name not in only:
            continue
        y = k.finish(recipe(), lufs=TIERS[tier], hp_hz=45.0)
        k.write('%s/%s.wav' % (OUT, name), y)
        meta[name] = dict(tier=tier, seconds=round(len(y) / k.SR, 3))
    if not only:
        json.dump(dict(set='C', version=4, sounds=meta, sources=sorted(k.USED)), open(OUT + '/manifest.json', 'w'),
                  ensure_ascii=False, indent=1)
    print('C v4 done', len(meta))
