"""Demos for listening: the scan animation with each set's sounds, a fatigue test (8 areas = 64 marks), and an overview.

usage: python3 demos.py <set_dir> <out_dir> <video_in>
"""
import sys, os, subprocess
import numpy as np
import soundfile as sf
import soxr

SR = 48000
set_dir, out_dir, video_in = sys.argv[1], sys.argv[2], sys.argv[3]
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


# 1. the scan of one area (times from setup-scan.mp4 of PR #174: the animation of the setup screen)
marks = [1.6, 1.9, 4.1, 4.4, 6.6, 6.9, 9.1]
ev = [(w('setup-area-start'), 0.0, 0)] + [(w('setup-mark-%d' % (i + 1)), t, 0) for i, t in enumerate(marks)]
ev += [(w('setup-area-done'), 9.35, 0), (w('setup-area-start'), 12.451, 0)]
scan = lay(ev, 13.7)
sf.write(os.path.join(out_dir, 'scan-%s.wav' % name), scan, SR, subtype='PCM_16')
subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', video_in, '-i', os.path.join(out_dir, 'scan-%s.wav' % name),
                '-map', '0:v', '-map', '1:a', '-c:v', 'copy', '-c:a', 'aac', '-b:a', '192k', '-shortest',
                os.path.join(out_dir, 'setup-scan-%s.mp4' % name)], check=True)

# 2. fatigue test: a whole setup at a brisk pace: 8 areas x 8 marks (7 mark sounds + area done), then "done"
rng = np.random.default_rng(64)
t = 0.0
ev = []
for area in range(8):
    ev.append((w('setup-area-start'), t, 0))
    t += 0.9
    for i in range(7):
        ev.append((vary(w('setup-mark-%d' % (i + 1)), rng), t, 0))
        t += float(rng.uniform(0.32, 0.75))
    ev.append((vary(w('setup-area-done'), rng, cents=6), t, 0))
    t += 1.6
ev.append((w('done'), t, 0))
fat = lay(ev, t + 3.0)
p = os.path.join(out_dir, 'fatigue-%s' % name)
sf.write(p + '.wav', fat, SR, subtype='PCM_16')
subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', p + '.wav', '-c:a', 'libmp3lame', '-q:a', '0', p + '.mp3'], check=True)
os.remove(p + '.wav')

# 3. overview: every sound once, 0.7 s apart
order = ['setup-area-start'] + ['setup-mark-%d' % i for i in range(1, 8)] + ['setup-area-done', 'done', 'stop',
                                                                          'attention', 'connect', 'disconnect']
t = 0.0
ev = []
for n in order:
    x = w(n)
    ev.append((x, t, 0))
    t += len(x) / SR + (0.25 if n.startswith('setup-mark') else 0.7)
ov = lay(ev, t + 0.5)
p = os.path.join(out_dir, 'overview-%s' % name)
sf.write(p + '.wav', ov, SR, subtype='PCM_16')
subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', p + '.wav', '-c:a', 'libmp3lame', '-q:a', '0', p + '.mp3'], check=True)
os.remove(p + '.wav')
print(name, 'scan', round(len(scan) / SR, 1), 'fatigue', round(len(fat) / SR, 1), 'overview', round(len(ov) / SR, 1))
