"""Compare regenerated WAVs with the bundled ones (README section 6.2).

    python3 compare.py ../C /tmp/C          # bundled, regenerated

For every WAV in the first folder, prints one row: the verdict, the frame counts, the largest sample
difference (dBFS, only when the lengths match) and the loudness difference (LU).

    identical   the files are the same bytes
    equivalent  same length, and no sample differs by more than -90 dBFS
    differs     anything else (also: missing in the second folder)

Exit status 0 when every file is identical or equivalent, 1 otherwise. Only reads the two folders.
"""
import os
import sys
import glob
import numpy as np
import soundfile as sf
import pyloudnorm as pyln

LIMIT_DBFS = -90.0  # README 6.2: below this, two renders are the same sound


def loudness(x, sr):
    # same padding as sfxkit.loudness, so short sounds still give a value
    xp = np.vstack([x, np.zeros((int(0.4 * sr), x.shape[1]))])
    try:
        return pyln.Meter(sr, block_size=0.100).integrated_loudness(xp)
    except ValueError:
        return float('nan')


def dbfs(v):
    return 20 * np.log10(v) if v > 0 else float('-inf')


def compare(ref_path, new_path):
    with open(ref_path, 'rb') as f:
        ref_bytes = f.read()
    with open(new_path, 'rb') as f:
        new_bytes = f.read()
    a, sr_a = sf.read(ref_path, dtype='float64', always_2d=True)
    b, sr_b = sf.read(new_path, dtype='float64', always_2d=True)
    row = dict(frames=(len(a), len(b)), diff=None,
               lu=loudness(b, sr_b) - loudness(a, sr_a) if sr_a == sr_b else float('nan'))
    if ref_bytes == new_bytes:
        row['verdict'], row['diff'] = 'identical', float('-inf')
        return row
    if sr_a == sr_b and a.shape == b.shape:
        row['diff'] = dbfs(float(np.abs(a - b).max()))
    row['verdict'] = 'equivalent' if row['diff'] is not None and row['diff'] <= LIMIT_DBFS else 'differs'
    return row


def main(argv):
    if len(argv) != 3:
        print(__doc__.strip())
        return 2
    ref_dir, new_dir = argv[1], argv[2]
    names = sorted(os.path.basename(p) for p in glob.glob(os.path.join(ref_dir, '*.wav')))
    if not names:
        print('no WAV in %s' % ref_dir)
        return 2
    ok = True
    print('%-20s %-10s %15s %10s %8s' % ('file', 'verdict', 'frames', 'max diff', 'LU'))
    for name in names:
        new_path = os.path.join(new_dir, name)
        if not os.path.exists(new_path):
            print('%-20s %-10s' % (name, 'missing'))
            ok = False
            continue
        r = compare(os.path.join(ref_dir, name), new_path)
        fr = '%d' % r['frames'][0] if r['frames'][0] == r['frames'][1] else '%d/%d' % r['frames']
        diff = '-' if r['diff'] is None else ('none' if r['diff'] == float('-inf') else '%.1f dB' % r['diff'])
        print('%-20s %-10s %15s %10s %+8.2f' % (name, r['verdict'], fr, diff, r['lu']))
        ok = ok and r['verdict'] != 'differs'
    extra = sorted(set(os.path.basename(p) for p in glob.glob(os.path.join(new_dir, '*.wav'))) - set(names))
    for name in extra:
        print('%-20s %-10s' % (name, 'extra'))
    print('all identical or equivalent' if ok else 'some files differ')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv))
