"""Small toolkit for building layered UI sound effects from recordings and synthesis.

Everything is 48 kHz float32 stereo arrays shaped (n, 2). Plug-in effects (Dragonfly reverbs) run through
pedalboard. Deterministic: every random choice takes an explicit seed.
"""
import os, re, glob, functools
import numpy as np
import soundfile as sf
import soxr
import pyloudnorm as pyln
import pedalboard as pb

SR = 48000
VCSL = os.environ.get('VCSL_DIR', os.path.expanduser('~/VCSL'))  # a checkout of github.com/sgossner/VCSL (CC0)
NOTE_RE = re.compile(r'(?<![A-Za-z])([A-G])(#|b)?(-?\d)(?![0-9])')
NAMES = {'C': 0, 'D': 2, 'E': 4, 'F': 5, 'G': 7, 'A': 9, 'B': 11}


def midi(name):
    m = NOTE_RE.search(name)
    if not m:
        raise ValueError(name)
    n = NAMES[m.group(1)] + (1 if m.group(2) == '#' else -1 if m.group(2) == 'b' else 0)
    return n + 12 * (int(m.group(3)) + 1)


def hz(m):
    return 440.0 * 2 ** ((m - 69) / 12)


# Key audition: SFX_TRANSPOSE (semitones) moves every target pitch of a recipe; the recipes are written in F.
TRANSPOSE = int(os.environ.get('SFX_TRANSPOSE', '0'))


def note(n):
    """MIDI number of a target pitch written in the recipe's key (a name like 'F5', or a MIDI number), transposed."""
    return (midi(n) if isinstance(n, str) else n) + TRANSPOSE


# ---------- I/O ----------
@functools.lru_cache(maxsize=512)
def _load(path):
    x, sr = sf.read(path, dtype='float32', always_2d=True)
    if x.shape[1] == 1:
        x = np.repeat(x, 2, axis=1)
    elif x.shape[1] > 2:
        x = x[:, :2]
    if sr != SR:
        x = soxr.resample(x, sr, SR)
    return x.astype(np.float32)


USED = set()  # every recording a recipe used (for the license notes)


def load(path, onset=True, pre_ms=0.5):
    USED.add(os.path.relpath(path, VCSL) if path.startswith(VCSL) else path)
    x = _load(path).copy()
    if onset:
        m = np.abs(x).max(axis=1)
        thr = m.max() * 10 ** (-40 / 20)
        i = int(np.argmax(m > thr))
        i = max(i - int(pre_ms / 1000 * SR), 0)
        x = x[i:]
    return x


def vcsl(rel_glob):
    files = sorted(glob.glob(os.path.join(VCSL, rel_glob)))
    if not files:
        raise FileNotFoundError(rel_glob)
    return files


def nearest(rel_glob, target_midi, key=None):
    """The sample whose note name is closest to target_midi (prefers samples at or below the target)."""
    best = None
    for f in vcsl(rel_glob):
        try:
            m = midi(os.path.basename(f) if key is None else key(f))
        except ValueError:
            continue
        d = abs(target_midi - m) + (0.1 if m > target_midi else 0)
        if best is None or d < best[0]:
            best = (d, f, m)
    return best[1], best[2]


def write(path, x, bits=24):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    sf.write(path, np.clip(x, -1, 1), SR, subtype='PCM_%d' % bits)


# ---------- basic DSP ----------
def silence(sec):
    return np.zeros((int(round(sec * SR)), 2), np.float32)


def varispeed(x, semitones):
    """Pitch by resampling (tape-style): length changes with pitch, which keeps percussion natural."""
    if abs(semitones) < 1e-6:
        return x
    r = 2 ** (semitones / 12)
    return soxr.resample(x, SR * r, SR, quality='VHQ').astype(np.float32)


def gain(x, db):
    return (x * 10 ** (db / 20)).astype(np.float32)


def fade(x, fin_ms=0.0, fout_ms=5.0):
    x = x.copy()
    n = len(x)
    a = int(fin_ms / 1000 * SR)
    b = int(fout_ms / 1000 * SR)
    if a > 0:
        x[:a] *= (0.5 - 0.5 * np.cos(np.linspace(0, np.pi, a)))[:, None]
    if b > 0 and b < n:
        x[n - b:] *= (0.5 + 0.5 * np.cos(np.linspace(0, np.pi, b)))[:, None]
    return x


def norm(x, rms_db=-18.0, window=0.15):
    """Level a recording by the RMS of its first `window` seconds (the strike), so that mix gains mean what they say.
    The sample sets were recorded and normalized at very different levels (marimba about 30 dB under vibraphone)."""
    seg = x[:max(int(window * SR), 1)]
    r = float(np.sqrt(np.mean(seg ** 2)) + 1e-12)
    return (x * (10 ** (rms_db / 20) / r)).astype(np.float32)


def bend(x, cents):
    """Time-varying pitch (tape-style): `cents` is an array (one value per output sample) or a function of time."""
    n = len(x)
    if callable(cents):
        c = cents(np.arange(n) / SR)
    else:
        c = np.asarray(cents, dtype=float)
        if len(c) < n:
            c = np.pad(c, (0, n - len(c)), mode='edge')
    rate = 2 ** (c[:n] / 1200)
    pos = np.concatenate([[0.0], np.cumsum(rate)[:-1]])
    keep = pos < n - 1
    pos = pos[keep]
    out = np.stack([np.interp(pos, np.arange(n), x[:, ch]) for ch in range(x.shape[1])], 1)
    return out.astype(np.float32)


def pan_sweep(x, p_from, p_to):
    """Constant-power pan moving linearly from p_from to p_to over the signal."""
    p = np.linspace(p_from, p_to, len(x))
    th = (p + 1) * np.pi / 4
    m = x.mean(axis=1)
    return np.stack([m * np.cos(th), m * np.sin(th)], 1).astype(np.float32) * np.sqrt(2)


def center(x):
    """Balance the two channels of a recording to the same RMS (VCSL's stereo recordings lean left or right by up
    to 12 dB, which would pull a sound meant for the centre to one side). Keeps the difference between channels."""
    r = np.sqrt(np.mean(x ** 2, axis=0)) + 1e-12
    return (x * (r.mean() / r)[None, :]).astype(np.float32)


def cut(x, sec, fout_ms=30.0):
    n = int(sec * SR)
    return fade(x[:n], 0, fout_ms)


def decay_env(x, tau, start=0.0):
    """Multiply by an exponential decay from `start` seconds (a damper / gate)."""
    t = np.arange(len(x)) / SR
    e = np.where(t < start, 1.0, np.exp(-(t - start) / tau))
    return (x * e[:, None]).astype(np.float32)


def fx(x, *plugins):
    board = pb.Pedalboard(list(plugins))
    y = board(x.T.astype(np.float32), SR, reset=True)
    return y.T.astype(np.float32)


def hp(x, f, q=0.707):
    return fx(x, pb.HighpassFilter(cutoff_frequency_hz=f))


def lp(x, f):
    return fx(x, pb.LowpassFilter(cutoff_frequency_hz=f))


def eq(x, *bands):
    """bands: ('ls'|'hs'|'pk', freq, gain_db, q)"""
    ps = []
    for kind, f, g, q in bands:
        if kind == 'ls':
            ps.append(pb.LowShelfFilter(cutoff_frequency_hz=f, gain_db=g, q=q))
        elif kind == 'hs':
            ps.append(pb.HighShelfFilter(cutoff_frequency_hz=f, gain_db=g, q=q))
        else:
            ps.append(pb.PeakFilter(cutoff_frequency_hz=f, gain_db=g, q=q))
    return fx(x, *ps)


def pan(x, p):
    """p in -1..1, constant power, on a stereo (or dual-mono) signal."""
    m = x.mean(axis=1)
    a = (p + 1) * np.pi / 4
    s = x - m[:, None]
    return np.stack([m * np.cos(a) * np.sqrt(2) + s[:, 0], m * np.sin(a) * np.sqrt(2) + s[:, 1]], axis=1).astype(np.float32)


def width(x, w):
    """Mid/side width: 0 = mono, 1 = unchanged, >1 wider."""
    m = (x[:, 0] + x[:, 1]) / 2
    s = (x[:, 0] - x[:, 1]) / 2 * w
    return np.stack([m + s, m - s], axis=1).astype(np.float32)


def haas_wide(x, ms=9.0, amount=0.35):
    """Add width by a short delayed, high-passed copy on the side channel (keeps mono compatible)."""
    d = int(ms / 1000 * SR)
    m = x.mean(axis=1)
    side = np.zeros_like(m)
    side[d:] = m[:-d]
    side = hp(np.stack([side, side], 1), 700)[:, 0]
    return (x + np.stack([side, -side], 1) * amount).astype(np.float32)


def mix(*items, length=None):
    """items: (signal, start_s, gain_db[, pan]) -> summed canvas."""
    end = 0
    for it in items:
        end = max(end, int(round(it[1] * SR)) + len(it[0]))
    if length:
        end = max(end, int(length * SR))
    out = np.zeros((end, 2), np.float32)
    for it in items:
        sig, t, g = it[0], it[1], it[2]
        if len(it) > 3 and it[3] is not None:
            sig = pan(sig, it[3])
        i = int(round(t * SR))
        out[i:i + len(sig)] += gain(sig, g)
    return out


# ---------- reverbs (Dragonfly, GPL plug-ins; the processed audio is ours) ----------
_PLUG = {}


def _plugin(name):
    if name not in _PLUG:
        fname = {'Room': 'RoomReverb', 'Hall': 'HallReverb', 'Plate': 'PlateReverb',
                 'EarlyReflections': 'EarlyReflections'}[name]
        _PLUG[name] = pb.load_plugin('/usr/lib/vst3/Dragonfly%s.vst3' % fname)
    return _PLUG[name]


def reverb(x, kind='Room', wet_db=-14, tail=1.5, **params):
    """Send-style reverb: returns dry + wet. kind: Room | Hall | Plate | EarlyReflections."""
    p = _plugin(kind)
    for k, v in params.items():
        setattr(p, k, v)
    # 100 % wet from the plug-in, mixed by us
    if kind == 'EarlyReflections':
        p.dry_level, p.wet_level = 0.0, 100.0
    elif kind == 'Plate':
        p.dry_level, p.wet_level = 0.0, 100.0
    else:
        p.dry_level = 0.0
        if hasattr(p, 'early_level') and 'early_level' not in params:
            p.early_level = 60.0
        if 'late_level' not in params:
            p.late_level = 60.0
    xin = np.vstack([x, np.zeros((int(tail * SR), 2), np.float32)])
    wet = p.process(xin.T.astype(np.float32), SR, reset=True).T
    out = xin + gain(wet, wet_db)
    return out.astype(np.float32)


# ---------- finishing ----------
_METER = pyln.Meter(SR, block_size=0.100)


def loudness(x):
    xp = np.vstack([x, np.zeros((int(0.4 * SR), 2), np.float32)])
    try:
        return _METER.integrated_loudness(xp.astype(np.float64))
    except Exception:
        return -70.0


def finish(x, lufs=-26.0, ceiling_db=-3.0, floor_db=-66.0, hp_hz=90.0, end_fade_ms=25.0):
    """High-pass, set loudness, keep peaks under the ceiling, cut the silent tail, fade the end."""
    y = hp(x, hp_hz)
    l = loudness(y)
    y = gain(y, lufs - l)
    pk = 20 * np.log10(np.abs(y).max() + 1e-12)
    if pk > ceiling_db:
        y = fx(y, pb.Limiter(threshold_db=ceiling_db - 0.3, release_ms=40))
        y = gain(y, lufs - loudness(y))
        pk = 20 * np.log10(np.abs(y).max() + 1e-12)
        if pk > ceiling_db:
            y = gain(y, ceiling_db - pk)
    m = np.abs(y).max(axis=1)
    thr = 10 ** (floor_db / 20)
    idx = np.where(m > thr)[0]
    end = idx[-1] + 1 if len(idx) else len(y)
    y = fade(y[:end], 0.0, end_fade_ms)
    # start exactly at the onset (the sound plays in the frame the screen changes)
    m = np.abs(y).max(axis=1)
    st = int(np.argmax(m > 10 ** (-50 / 20)))
    y = y[max(st - int(0.0005 * SR), 0):]
    y = fade(y, 0.3, end_fade_ms).astype(np.float32)
    # second pass: trimming changes the measured loudness a little
    g = lufs - loudness(y)
    pk = 20 * np.log10(np.abs(y).max() + 1e-12)
    g = min(g, ceiling_db - pk)
    return gain(y, g)


# ---------- synthesis helpers (used by the synth proposal) ----------
def t_axis(sec):
    return np.arange(int(sec * SR)) / SR


def adsr(sec, a=0.003, d=0.1, s=0.0, r=0.1, curve=4.0):
    t = t_axis(sec)
    e = np.zeros_like(t)
    a_n = max(int(a * SR), 1)
    e[:a_n] = (1 - np.cos(np.linspace(0, np.pi, a_n))) / 2
    rest = t[a_n:] - a
    e[a_n:] = s + (1 - s) * np.exp(-rest / max(d, 1e-4))
    return e


def fm_voice(f0, sec, ratio=1.0, index=2.0, index_tau=0.08, amp_tau=0.4, att=0.002, detune_cents=4.0,
             feedback=0.0, seed=0):
    """Two-operator FM (DX-style) with a decaying modulation index, slightly detuned pair for movement."""
    t = t_axis(sec)
    out = np.zeros((len(t), 2))
    for ch, dc in enumerate((-detune_cents / 2, detune_cents / 2)):
        f = f0 * 2 ** (dc / 1200)
        idx = index * np.exp(-t / index_tau)
        mod = np.sin(2 * np.pi * f * ratio * t)
        car = np.sin(2 * np.pi * f * t + idx * mod)
        env = adsr(sec, a=att, d=amp_tau)
        out[:, ch] = car * env
    return out.astype(np.float32)


def noise(sec, seed=0, color='white'):
    rng = np.random.default_rng(seed)
    n = rng.standard_normal((int(sec * SR), 2)).astype(np.float32)
    if color == 'pink':
        f = np.fft.rfftfreq(len(n), 1 / SR)
        f[0] = f[1]
        N = np.fft.rfft(n, axis=0) / np.sqrt(f)[:, None]
        n = np.fft.irfft(N, n=len(n), axis=0).astype(np.float32)
        n /= np.abs(n).max() + 1e-9
    return n


def bandnoise(sec, f_lo, f_hi, seed=0):
    n = noise(sec, seed)
    return fx(n, pb.HighpassFilter(cutoff_frequency_hz=f_lo), pb.LowpassFilter(cutoff_frequency_hz=f_hi))


def sweep_filter(x, f_start, f_end, q=0.9, steps=48):
    """Time-varying band-pass by crossfading short blocks (a filter sweep for whooshes)."""
    n = len(x)
    out = np.zeros_like(x)
    edges = np.linspace(0, n, steps + 1).astype(int)
    fs = np.geomspace(f_start, f_end, steps)
    win_len = int(np.diff(edges).max() * 2)
    for i in range(steps):
        a, b = edges[i], edges[i + 1]
        lo = max(a - (b - a) // 2, 0)
        hi = min(b + (b - a) // 2, n)
        seg = x[lo:hi]
        y = fx(seg, pb.HighpassFilter(cutoff_frequency_hz=fs[i] / (1 + 0.5 / q)),
               pb.LowpassFilter(cutoff_frequency_hz=fs[i] * (1 + 0.5 / q)))
        w = np.hanning(len(seg))[:, None]
        out[lo:hi] += y * w
    return out.astype(np.float32)
