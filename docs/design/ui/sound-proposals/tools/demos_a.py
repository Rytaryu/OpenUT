"""Listening demos for proposal A (made for version 3; A keeps the version-1 sound names setup-mark-1..7), following the VIVE Hub scan as the owner described it (#178):
in each area the user swings the tracker about 90 degrees up, down, left and right from the area's front, and back
to the front between swings; every swing that arrives counts once (8 per area: 4 directions x 2), one short sound
per success, a little under 3 s apart. 8 areas (4 low, 4 high), 20-25 s each.

usage: python3 demos3.py <set_dir> <out_dir>
writes area-<set>.mp3 (one area and the start of the next), setup-<set>.mp3 (a whole setup: 8 areas, then "done")
and overview-<set>.mp3 (every sound once).
"""
import sys, os, subprocess
import numpy as np
import soundfile as sf
import soxr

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


def area(t0, rng, events):
    """One area: the low 'next area' sound, then 8 successes ~2.8 s apart (the 8th is the area-done chord)."""
    events.append((w('setup-area-start'), t0, 0))
    t = t0 + float(rng.uniform(1.6, 2.2))
    for i in range(8):
        snd = w('setup-mark-%d' % (i + 1)) if i < 7 else w('setup-area-done')
        events.append((vary(snd, rng, cents=12 if i < 7 else 6), t, 0))
        if i < 7:
            t += float(rng.uniform(2.3, 3.2))
    return t + 2.0 + float(rng.uniform(0.6, 1.2))  # the "turn right" picture for 2-3 s, then the turn


# 1. one area and the start of the next
rng = np.random.default_rng(178)
ev = []
t_next = area(0.0, rng, ev)
ev.append((w('setup-area-start'), t_next, 0))
mp3(lay(ev, t_next + 2.0), os.path.join(out_dir, 'area-%s' % name))
one = t_next + 2.0

# 2. a whole setup: 8 areas, then the map is saved
rng = np.random.default_rng(64)
ev = []
t = 0.0
for a in range(8):
    t = area(t, rng, ev)
    if a == 3:
        t += 4.0  # stand up for the high areas
ev.append((w('done'), t - 1.5, 0))
mp3(lay(ev, t + 2.0), os.path.join(out_dir, 'setup-%s' % name))
whole = t + 2.0

# 3. overview: every sound once
order = ['setup-area-start'] + ['setup-mark-%d' % i for i in range(1, 8)] + ['setup-area-done', 'done', 'stop',
                                                                          'attention', 'connect', 'disconnect']
t = 0.0
ev = []
for n in order:
    x = w(n)
    ev.append((x, t, 0))
    t += len(x) / SR + (0.35 if n.startswith('setup-mark') else 0.7)
mp3(lay(ev, t + 0.5), os.path.join(out_dir, 'overview-%s' % name))
print(name, 'area %.1f s, setup %.1f s, overview %.1f s' % (one, whole, t + 0.5))
