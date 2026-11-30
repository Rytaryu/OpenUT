"""Listening demos for version 4, following the VIVE Hub scan as the owner described it (#178).

In each area the user swings the tracker about 90 degrees up, down, left and right from the area's front, back to
the front between swings; each direction counts twice (8 successes), one sound per success, a little under 3 s
apart; the 8th success plays the area-done chord. Areas 0-3 are scanned low, 4-7 high; each area has its chord
(score.AREA_CHORDS), and "done" follows the last area.

usage: python3 demos4.py <set_dir> <out_dir>
writes area-<set>.mp3 (area 0 and the start of area 1), setup-<set>.mp3 (8 areas, then "done") and
overview-<set>.mp3 (area 0's sounds in order, the four area-done chords, then the other sounds).
"""
import sys, os, subprocess
import numpy as np
import soundfile as sf
import soxr
import score as S

SR = 48000
set_dir, out_dir = sys.argv[1], sys.argv[2]
name = os.path.basename(set_dir.rstrip('/'))
os.makedirs(out_dir, exist_ok=True)


def w(n):
    x, sr = sf.read(os.path.join(set_dir, n + '.wav'), dtype='float32', always_2d=True)
    return x


def lay(events, length):
    out = np.zeros((int(length * SR), 2), np.float32)
    for x, t, g in events:
        i = int(round(t * SR))
        seg = x[: max(len(out) - i, 0)]
        out[i:i + len(seg)] += seg * 10 ** (g / 20)
    return out


def vary(x, rng, cents=12, db=0.8):
    """The runtime variation the design asks for: a few cents and a fraction of a dB per play."""
    r = 2 ** (rng.normal(0, cents) / 1200)
    y = soxr.resample(x, SR * r, SR) if abs(r - 1) > 1e-6 else x
    return (y * 10 ** (rng.normal(0, db) / 20)).astype(np.float32)


def mp3(x, path):
    sf.write(path + '.wav', x, SR, subtype='PCM_16')
    subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', path + '.wav', '-c:a', 'libmp3lame', '-q:a', '0', path + '.mp3'],
                   check=True)
    os.remove(path + '.wav')


def area(k, t0, rng, events):
    """One area: its start sound, then each direction twice (two rounds in a random order), ~2.8 s apart."""
    chord = S.AREA_CHORDS[k]
    events.append((w('setup-area-start-%s' % chord), t0, 0))
    order = [(d, 1) for d in rng.permutation(S.DIRECTIONS)] + [(d, 2) for d in rng.permutation(S.DIRECTIONS)]
    t = t0 + float(rng.uniform(1.6, 2.2))
    for i, (d, n) in enumerate(order):
        snd = w(S.mark_name(chord, d, n)) if i < 7 else w('setup-area-done-%s' % chord)
        events.append((vary(snd, rng, cents=12 if i < 7 else 6), t, 0))
        if i < 7:
            t += float(rng.uniform(2.3, 3.2))
    return t + 2.0 + float(rng.uniform(0.6, 1.2)), order


if __name__ == '__main__':
    # 1. area 0 and the start of area 1
    rng = np.random.default_rng(178)
    ev = []
    t_next, order = area(0, 0.0, rng, ev)
    ev.append((w('setup-area-start-%s' % S.AREA_CHORDS[1]), t_next, 0))
    mp3(lay(ev, t_next + 2.0), os.path.join(out_dir, 'area-%s' % name))
    print(name, 'area 0 order:', ' '.join('%s%d' % o for o in order))

    # 2. a whole setup: 8 areas, then the map is saved
    rng = np.random.default_rng(64)
    ev = []
    t = 0.0
    for a in range(8):
        t, _ = area(a, t, rng, ev)
        if a == 3:
            t += 4.0  # stand up for the high areas
    ev.append((w('done'), t - 1.5, 0))
    whole = t + 2.0
    mp3(lay(ev, whole), os.path.join(out_dir, 'setup-%s' % name))

    # 3. overview
    seq = [('setup-area-start-f', 0.6)] + [(S.mark_name('f', d, 1), 0.45) for d in S.DIRECTIONS] + \
          [(S.mark_name('f', d, 2), 0.45) for d in S.DIRECTIONS] + \
          [('setup-area-done-%s' % c, 0.7) for c in S.CHORDS] + \
          [('done', 0.9), ('stop', 0.9), ('attention', 0.9), ('connect', 0.9), ('disconnect', 0.9)]
    t = 0.0
    ev = []
    for n, gap in seq:
        x = w(n)
        ev.append((x, t, 0))
        t += min(len(x) / SR, 1.2) + gap
    mp3(lay(ev, t + 1.0), os.path.join(out_dir, 'overview-%s' % name))
    print(name, 'setup %.1f s, overview %.1f s' % (whole, t + 1.0))
