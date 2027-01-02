"""Is the saved calibration still right?  Asked of the headset alone.  (space-change.md 3.11)

A wrong transform moves every OpenUT tracker together, so a model that predicts one tracker
from the others follows the error and sees little of it.  This one predicts the place of the
torso tracker from the headset only: from the part of the saved record that has no tracker
in its input (the constant, the headset height and Y^T R_H).  Whatever is wrong with the
transform is then left in the difference u = tracked - predicted, in full.

Every 5 s the mean difference is one point.  Over the points, least squares separates

    u = e + G (p - centre) + Y b

e: the error where the body is; G: how it grows with the distance (a rotation or a scale);
Y b: what turns with the headset (how the tracker is worn, how the user leans).  Once e and
G are known well enough, which takes some turning and walking, it decides once.

Reads the motion records (motion-record.md 4) of several nights in order, learns from one
night and judges the next.  To count wrong answers it also moves the trackers on purpose.
The output holds times, distances and angles only, never a position.  The limits below were
fixed in space-change.md before any real record was read by this script.

This is a design reference (Python 3, standard library only), not the product code.

Usage: python3 -I headset_check.py NIGHT NIGHT...
       NIGHT is a folder, or FOLDER@HH:MM-HH:MM[,HH:MM-HH:MM...] to leave out these times of
       the PC's clock (up to the start of the last minute), when a tracker or the transform
       is known to have been wrong.  Nothing is learned or judged then.
       python3 -I headset_check.py --self-test
       python3 -I headset_check.py --synthetic [KIND...]    (the counts of space-change.md 3.11)
"""
import bisect
import gzip
import json
import math
import os
import random
import re
import statistics
import sys
import tempfile
import time

S = 1_000_000
STEP_US = S // 10           # the models learn at 10 Hz
SETTLE_US = S
LONG_US = 60 * S            # a longer absence may be a tracker that was put on again
LEARN_MIN = 18_000          # prior_min_samples
MU = 1e-4                   # ridge_mu
INPUTS = 11                 # constant, headset height, Y^T R_H

BLOCK_US = 5 * S
BLOCK_MIN = 25              # samples of the 50 in a block
KEPT = 360                  # half an hour of blocks
SIGMA_M = 0.05              # taken as the error of one block
KNOWN_M = 0.02              # e is known when its standard error is this small ...
KNOWN_SLOPE = 0.03          # ... and G when its two terms are
PLACE_M = 0.10              # it passes within these
UP_M = 0.10
SLOPE = 0.10                # 0.10 m per metre: 5.7 degrees
FIT_M = 0.10

MOVED = [("none", 0.0, 0.0, 0.0, 0.0)]      # name, yaw about the centre, shift x, y, z
for size in (0.10, 0.15, 0.27):
    for k, name in enumerate(("+x", "-x", "+z", "-z")):
        sign = 1 - 2 * (k % 2)
        MOVED.append((f"{size:.2f} m {name}", 0.0, sign * size * (k < 2), 0.0, sign * size * (k > 1)))
MOVED += [("0.15 m up", 0.0, 0.0, 0.15, 0.0), ("0.15 m down", 0.0, 0.0, -0.15, 0.0)]
MOVED += [(f"{d:+d} deg", d, 0.0, 0.0, 0.0) for d in (5, -5, 10, -10, 30, -30, 180)]


def matrix(q):
    n = math.sqrt(sum(c * c for c in q))
    w, x, y, z = (c / n for c in q)
    return ((1 - 2 * (y * y + z * z), 2 * (x * y - w * z), 2 * (x * z + w * y)),
            (2 * (x * y + w * z), 1 - 2 * (x * x + z * z), 2 * (y * z - w * x)),
            (2 * (x * z - w * y), 2 * (y * z + w * x), 1 - 2 * (x * x + y * y)))


def heading(r):
    """The level direction ahead (loss-estimation-multi.md 4.2): (x, z), of length 1."""
    x, z = -r[0][2], -r[2][2]
    if math.hypot(x, z) < 0.2:
        sign = 1 if -r[1][2] < 0 else -1
        x, z = sign * r[0][1], sign * r[2][1]
    n = math.hypot(x, z)
    return (x / n, z / n) if n > 1e-6 else None


def level(ahead, x, z):
    """(x, z) seen from the headset -> in the room.  -z is ahead, x is right."""
    return -ahead[1] * x - ahead[0] * z, ahead[0] * x - ahead[1] * z


def seen(ahead, x, z):
    return -ahead[1] * x + ahead[0] * z, -ahead[0] * x - ahead[1] * z


def inputs(p, r, ahead):
    z = [1.0, p[1]]
    turned = [seen(ahead, r[0][k], r[2][k]) for k in range(3)]
    z += [turned[k][0] for k in range(3)] + [r[1][k] for k in range(3)]
    return z + [turned[k][1] for k in range(3)]


def solve(a, b):
    """Gaussian elimination with pivoting; `b` holds several right-hand sides per row."""
    n, m = len(a), [list(r) + list(s) for r, s in zip(a, b)]
    for c in range(n):
        p = max(range(c, n), key=lambda i: abs(m[i][c]))
        if abs(m[p][c]) < 1e-12:
            return None
        m[c], m[p] = m[p], m[c]
        for i in range(n):
            if i != c:
                f = m[i][c] / m[c][c]
                if f:
                    m[i] = [x - f * y for x, y in zip(m[i], m[c])]
    return [[x / m[i][i] for x in m[i][n:]] for i in range(n)]


class Record:
    """The means that estimate-prior.json holds for the torso without references."""

    def __init__(self):
        self.g = [[0.0] * INPUTS for _ in range(INPUTS)]
        self.h = [[0.0] * 3 for _ in range(INPUTS)]
        self.n = 0

    def add(self, z, y):
        self.n += 1
        for i, a in enumerate(z):
            row = self.g[i]
            for j in range(i + 1):
                row[j] += a * z[j]
            for k in range(3):
                self.h[i][k] += a * y[k]

    def model(self):
        g = [[self.g[max(i, j)][min(i, j)] / self.n + (MU if i == j > 0 else 0.0)
              for j in range(INPUTS)] for i in range(INPUTS)]
        return solve(g, [[v / self.n for v in row] for row in self.h])


class Check:
    """Collects blocks and decides once.  A block: (u, p of the tracker, ahead, headset p)."""

    def __init__(self):
        self.blocks, self.open = [], None

    def add(self, t, u, p, ahead, hmd):
        """Returns True when a block was closed."""
        slot, closed = t // BLOCK_US, False
        if self.open and self.open[0] != slot:
            closed = self.close()
        if not self.open:
            self.open = [slot, 0, [0.0] * 10]
        self.open[1] += 1
        for i, v in enumerate((*u, *p, *ahead, hmd[0], hmd[2])):
            self.open[2][i] += v
        return closed

    def close(self):
        _, n, total = self.open
        self.open = None
        if n < BLOCK_MIN:
            return False
        self.blocks = (self.blocks + [[v / n for v in total]])[-KEPT:]
        return True

    def fit(self, blocks=None):
        blocks = self.blocks if blocks is None else blocks
        cx, cz = (statistics.fmean(b[i] for b in blocks) for i in (3, 5))
        a, h, rows = [[0.0] * 6 for _ in range(6)], [0.0] * 6, []
        for ux, _, uz, px, _, pz, ax, az, *_ in blocks:
            x, z = px - cx, pz - cz
            rows += [((1.0, 0.0, x, z, -az, -ax), ux), ((0.0, 1.0, z, -x, ax, -az), uz)]
        for row, value in rows:
            for i in range(6):
                h[i] += row[i] * value
                for j in range(6):
                    a[i][j] += row[i] * row[j]
        inverse = solve(a, [[float(i == j) for j in range(6)] for i in range(6)])
        if inverse is None:
            return None
        m = [sum(x * y for x, y in zip(row, h)) for row in inverse]
        error = [SIGMA_M * math.sqrt(max(inverse[i][i], 0.0)) for i in range(6)]
        left = [v - sum(x * y for x, y in zip(row, m)) for row, v in rows]
        up = statistics.fmean(b[1] for b in blocks)
        rms = math.sqrt(sum(v * v for v in left) / len(blocks))
        return {"known": max(error[:2]) <= KNOWN_M and max(error[2:4]) <= KNOWN_SLOPE,
                "place": math.hypot(m[0], m[1]), "up": up, "slope": math.hypot(m[2], m[3]),
                "worn": math.hypot(m[4], m[5]), "rms": rms}

    def moved(self, yaw_deg, dx, dy, dz):
        """The blocks as they would be with every tracker moved: only u and p change."""
        a = math.radians(yaw_deg)
        cx, cz = (statistics.fmean(b[i] for b in self.blocks) for i in (8, 9))
        out = []
        for b in self.blocks:
            x, z = b[3] - cx, b[5] - cz
            sx = math.cos(a) * x + math.sin(a) * z - x + dx
            sz = -math.sin(a) * x + math.cos(a) * z - z + dz
            out.append([b[0] + sx, b[1] + dy, b[2] + sz, b[3] + sx, b[4] + dy, b[5] + sz, *b[6:]])
        return out


def passes(f):
    return (f["place"] <= PLACE_M and abs(f["up"]) <= UP_M and f["slope"] <= SLOPE
            and f["rms"] <= FIT_M)


def rows(path):
    if os.path.isfile(path):
        files = [path]
    else:
        name, best = os.path.basename(os.path.normpath(path)), {}
        for f in os.listdir(path):
            m = re.fullmatch(re.escape(name) + r"-(\d+)\.jsonl(\.gz)?", f)
            if m and (m.group(2) or int(m.group(1)) not in best):
                best[int(m.group(1))] = os.path.join(path, f)
        files = [best[k] for k in sorted(best)]
    for file in files:
        with open(file, "rb") as fh:
            packed = fh.read(2) == b"\x1f\x8b"
        with (gzip.open if packed else open)(file, "rt", encoding="utf-8") as fh:
            try:
                for line in fh:
                    try:
                        row = json.loads(line)
                    except ValueError:
                        continue
                    if isinstance(row, dict):
                        yield row
            except EOFError:        # a segment that was cut while it was written
                continue


def load(source):
    """Headset poses, settled tracked positions at 10 Hz per tracker, and what starts anew."""
    head, tracks, since, last, absent = [], {}, {}, {}, {}
    fresh, stops, transform, wall = [(0, None)], {}, None, None
    for row in source:
        kind, t = row.get("type"), row.get("t")
        if kind == "header":
            if row.get("version") != 1:
                raise SystemExit("unknown version of the motion record")
            wall = row.get("started_wall_ms", wall)
        elif kind == "vr":
            for d in row.get("dev", []):
                if (d.get("c") == "hmd" and d.get("ok") and d.get("r") == 200 and "p" in d
                        and "q" in d and d.get("worn") is not False
                        and (not head or t - head[-1][0] >= S // 20)):
                    head.append((t, d["p"], d["q"]))
        elif kind == "pose" and row.get("dev") is not None:
            dev, out = row["dev"], row.get("out") or {}
            if row.get("st") == 3 or t - absent.get(dev, t) > LONG_US:
                fresh.append((t, dev))          # powered on or put on again
            if row.get("st") != 2 or out.get("s") != 0 or not out.get("p") or dev in stops:
                since.pop(dev, None)
                absent.setdefault(dev, t)
                continue
            if t - last.get(dev, t) >= S:
                since.pop(dev, None)
                if t - last[dev] > LONG_US:
                    fresh.append((t, dev))
            absent.pop(dev, None)
            last[dev] = t
            track = tracks.setdefault(dev, [])
            if (t - since.setdefault(dev, t) >= SETTLE_US
                    and (not track or t - track[-1][0] >= STEP_US)):
                track.append((t, out["p"]))
        elif kind == "space":
            now = [row.get(k) for k in ("axis_map", "calibration", "body_rotation", "origin_offset")]
            if transform is not None and now != transform:      # each segment repeats it
                fresh.append((t, None))
            transform = now
        elif kind == "steamvr" and row.get("event") in ("connected", "space_changed"):
            fresh.append((t, None))
        elif kind == "est" and row.get("event") in ("runaway", "recover", "tracked"):
            if row["event"] == "runaway":
                stops[row.get("dev")] = t
            else:
                stops.pop(row.get("dev"), None)
    return sorted(head, key=lambda h: h[0]), tracks, sorted(fresh, key=lambda f: f[0]), wall


def nearest(items, t, within):
    i = bisect.bisect_left(items, (t,))
    near = [x for x in items[max(0, i - 1):i + 1] if abs(x[0] - t) <= within]
    return min(near, key=lambda x: abs(x[0] - t)) if near else None


def torso(head, tracks):
    """The votes of loss-estimation-multi.md 15.3, once per second."""
    votes, seconds = {}, {}
    if len(tracks) != 3:
        return None
    for dev, track in tracks.items():
        for t, p in track:
            seconds.setdefault(t // S, {}).setdefault(dev, (t, p[1]))
    for found in seconds.values():
        if len(found) == 3:
            high = sorted(((v[1], v[0], d) for d, v in found.items()), reverse=True)
            h = nearest(head, high[0][1], S // 10)
            if (h and high[0][0] - high[1][0] >= 0.25 and h[1][1] - high[0][0] >= 0.10
                    and high[1][0] <= 0.45):
                votes[high[0][2]] = votes.get(high[0][2], 0) + 1
    if not votes or sum(votes.values()) < 10:
        return None
    best = max(votes, key=votes.get)
    return best if votes[best] >= 0.9 * sum(votes.values()) else None


def left_out(text):
    """"00:42-00:49,..." as minutes of the day."""
    out = []
    for part in text.split(","):
        m = re.fullmatch(r"(\d?\d):(\d\d)-(\d?\d):(\d\d)", part)
        if not m:
            raise SystemExit(f"not a time to leave out: {part}")
        a, b, c, d = map(int, m.groups())
        out.append((60 * a + b, 60 * c + d))
    return out


def night(source, model, without=()):
    """Returns (record of this night or None, decisions with `model`)."""
    head, tracks, fresh, wall = load(source)
    if without and wall is None:
        raise SystemExit("the record has no clock time, so nothing can be left out")
    known = {}

    def skipped(t):
        minute = (wall * 1000 + t) // (60 * S)
        if minute not in known:
            c = time.localtime(minute * 60)
            now = 60 * c.tm_hour + c.tm_min
            known[minute] = any(a <= now < b if a <= b else now >= a or now < b
                                for a, b in without)
        return known[minute]
    dev = torso(head, tracks)
    if dev is None:
        return None, []
    starts = [t for t, d in fresh if d in (None, dev)]
    changes = [t for t, d in fresh if d is None]
    record, kept, check, found, begun = Record(), None, Check(), [], None
    for t, p in tracks[dev]:
        if changes and t >= changes[0]:
            if record.n >= LEARN_MIN:
                kept = record
            record = Record()
            while changes and t >= changes[0]:
                changes.pop(0)
        if starts and t >= starts[0]:
            while starts and t >= starts[0]:
                starts.pop(0)
            check, begun, first = Check(), t, True
        if without and skipped(t):
            check, begun = Check(), None
            continue
        if begun is None:
            begun, first = t, False
        h = nearest(head, t, S // 10)
        if not h:
            continue
        r = matrix(h[2])
        ahead = heading(r)
        if ahead is None:
            continue
        z = inputs(h[1], r, ahead)
        x, y = seen(ahead, p[0] - h[1][0], p[2] - h[1][2]), p[1] - h[1][1]
        record.add(z, (x[0], y, x[1]))
        if model is None:
            continue
        guess = [sum(a * b[k] for a, b in zip(z, model)) for k in range(3)]
        gx, gz = level(ahead, guess[0], guess[2])
        u = (p[0] - h[1][0] - gx, y - guess[1], p[2] - h[1][2] - gz)
        if check.add(t, u, p, ahead, h[1]) and len(check.blocks) >= 6:
            fit = check.fit()
            if fit and fit["known"]:
                moved = {m[0]: passes(check.fit(check.moved(*m[1:]))) for m in MOVED}
                found.append({"at": begun, "wall": wall and wall + begun // 1000, "first": first,
                              "after_s": (t - begun) / S, "blocks": len(check.blocks), **fit,
                              "moved": moved})
                check, begun, first = Check(), t, False
    return (record if record.n >= LEARN_MIN else kept), found


def listing(found):
    print("local first after_s blocks place_cm up_cm slope_deg worn_cm rms_cm result")
    for f in found:
        local = time.strftime("%H:%M:%S", time.localtime(f["wall"] / 1000)) if f["wall"] else "-"
        slope = math.degrees(2 * math.asin(min(1.0, f["slope"] / 2)))
        print(f"{local} {int(f['first'])} {f['after_s']:.0f} {f['blocks']} {f['place'] * 100:.1f} "
              f"{f['up'] * 100:+.1f} {slope:.1f} {f['worn'] * 100:.1f} {f['rms'] * 100:.1f} "
              f"{'pass' if f['moved']['none'] else 'stay'}")


def summary(found):
    print(f"decisions {len(found)}, first after a start {sum(f['first'] for f in found)}")
    if found:
        after = sorted(f["after_s"] for f in found)
        print(f"  seconds to decide: median {statistics.median(after):.0f}, max {after[-1]:.0f}")
        for name, *_ in MOVED:
            n = sum(f["moved"][name] for f in found)
            print(f"  moved by {name}: passed {n} of {len(found)}")


# ---------------------------------------------------------------- self-test

def quaternion(yaw, pitch):
    a, b = yaw / 2, pitch / 2
    return (math.cos(a) * math.cos(b), math.cos(a) * math.sin(b),
            math.sin(a) * math.cos(b), -math.sin(a) * math.sin(b))


def session(seed, minutes, turning=math.pi, walking=0.35, worn=0.0, wrong=(0.0, 0, 0, 0),
            lean_step=0.005, chair=False, bent=0.06):
    """Standing and sitting; the torso follows the headset's yaw late, and leans at random.
    `worn`: further back by this much.  `chair`: sits down at one place.  `bent`: how far
    back the torso is when sitting.  `wrong`: yaw and shift of all trackers."""
    rng = random.Random(seed)
    out = [{"type": "header", "version": 1},
           {"type": "space", "t": 0, "axis_map": "+x+y+z", "calibration": {"scale": 1.0}}]
    lag, lean, side, phase = 0.0, 0.0, 0.0, [rng.uniform(0, 6) for _ in range(6)]
    a = math.radians(wrong[0])
    for i in range(minutes * 600):
        t = i / 10
        yaw = turning * math.sin(t / 47 + phase[0]) + 0.3 * math.sin(t / 3.1 + phase[1])
        lag += (yaw - lag) * 0.05
        lean += rng.gauss(-lean * 0.01, lean_step)      # 0.005: about 3.5 cm, for some ten seconds
        side += rng.gauss(-side * 0.01, 0.8 * lean_step)
        stand = 1.0 if (t // 90 + seed) % 3 else 0.0
        pitch = 0.25 * math.sin(t / 5 + phase[2]) - 0.1
        x = walking * (math.sin(t / 71 + phase[3]) + 0.3 * math.sin(t / 13 + phase[4]))
        z = walking * math.sin(t / 59 + phase[5])
        if chair and not stand:
            x, z = 0.8 + 0.1 * x, 0.1 * z - 0.5
        head = (x, 1.15 + 0.45 * stand + 0.01 * math.sin(t), z)

        def place(right, up, back):
            return (x + math.cos(lag) * right + math.sin(lag) * back, up,
                    z - math.sin(lag) * right + math.cos(lag) * back)
        points = [place(side, 0.55 + 0.42 * stand, 0.10 + worn + lean + bent * (1 - stand)),
                  place(-0.12, 0.1, -0.4 * (1 - stand)), place(0.12, 0.1, -0.4 * (1 - stand))]
        us = round(t * S)
        out.append({"type": "vr", "t": us, "dev": [{"c": "hmd", "ok": True, "r": 200, "worn": True,
                                                     "p": head, "q": quaternion(yaw, pitch)}]})
        for dev, p in enumerate(points):
            p = [v + rng.gauss(0, 0.003) for v in p]
            q = (math.cos(a) * p[0] + math.sin(a) * p[2] + wrong[1], p[1] + wrong[2],
                 -math.sin(a) * p[0] + math.cos(a) * p[2] + wrong[3])
            out.append({"type": "pose", "t": us + dev, "dev": dev, "st": 2, "out": {"s": 0, "p": q}})
    return out


KINDS = {       # how the user moves while the record is learned, and while it is checked
    "ordinary": ({}, {}),
    "leans twice as far": ({"lean_step": 0.010}, {"lean_step": 0.010}),
    "sits at one place": ({"chair": True}, {"chair": True}),
    "sits 10 cm further back": ({"chair": True}, {"chair": True, "bent": 0.16}),
    "faces one way (+-34 deg)": ({}, {"turning": 0.6}),
    "same, worn 15 cm further back": ({"chair": True}, {"turning": 0.6, "chair": True, "worn": 0.15}),
    "hardly turns or walks": ({}, {"turning": 0.3, "walking": 0.1}),
}


def synthetic(names):
    """30 sessions of 20 minutes per kind."""
    for name in names or KINDS:
        learned, checked = KINDS[name]
        record, _ = night(session(1, 40, **learned), None)
        found, silent = [], 0
        for seed in range(100, 130):
            _, now = night(session(seed, 20, **checked), record.model())
            silent += not now
            found += now
        after = statistics.median(f["after_s"] for f in found) if found else math.nan
        line = [f"{name}: sessions without a decision {silent} of 30, seconds to decide {after:.0f}"]
        for label, start in (("none", ("none",)), ("0.10 m", ("0.10",)), ("0.15 m", ("0.15",)),
                             ("0.27 m", ("0.27",)), ("5 deg", ("+5", "-5")),
                             ("10 deg", ("+10", "-10")), ("30/180 deg", ("+30", "-30", "+180"))):
            hits = [f["moved"][m] for f in found for m in f["moved"] if m.startswith(start)]
            line.append(f"{label} {sum(hits)}/{len(hits)}")
        print("; ".join(line))


def self_test():
    record, none = night(session(1, 40), None)
    assert record and record.n >= LEARN_MIN and not none
    model = record.model()
    tally = []
    for seed in range(2, 6):
        _, found = night(session(seed, 20), model)
        assert found, seed
        tally += found
    summary(tally)
    good = [f["moved"]["none"] for f in tally]
    assert sum(good) >= 0.9 * len(good), good
    for name, *_ in MOVED:
        if name != "none" and not name.startswith(("0.10", "+5", "-5")):
            assert not any(f["moved"][name] for f in tally), name
    # the same through the record, with every tracker moved together
    for wrong in ((0.0, 0.27, 0, 0), (0.0, 0, 0, -0.15), (10.0, 0, 0, 0), (180.0, 0.1, 0, 0.2)):
        _, found = night(session(7, 20, wrong=wrong), model)
        assert found and not any(f["moved"]["none"] for f in found), wrong
    # worn 15 cm further back: mostly still right, and it does not hide a wrong place
    _, found = night(session(8, 20, worn=0.15), model)
    assert sum(f["moved"]["none"] for f in found) >= 0.6 * len(found) > 0, found
    assert all(f["worn"] > 0.10 and f["place"] < 0.05 for f in found), found
    _, found = night(session(8, 20, worn=0.15, wrong=(0.0, 0, 0, -0.15)), model)
    assert found and not any(f["moved"]["none"] for f in found), found
    # a user who neither turns nor walks gives no answer
    assert not night(session(9, 20, turning=0.05, walking=0.02), model)[1]
    # read from a file, with a space event and a restart of the torso tracker on the way
    source = session(2, 20)
    source.insert(6 * 600 * 4, {"type": "steamvr", "t": 360 * S, "event": "space_changed"})
    source.insert(12 * 600 * 4, {"type": "pose", "t": 720 * S, "dev": 0, "st": 3, "out": None})
    with tempfile.TemporaryDirectory() as folder:
        with gzip.open(os.path.join(folder, os.path.basename(folder) + "-001.jsonl.gz"), "wt",
                       encoding="utf-8") as fh:
            fh.writelines(json.dumps(r) + "\n" for r in source)
        _, found = night(rows(folder), model)
    assert [round(f["at"] / S) for f in found if f["first"]] == [1, 360, 721], found
    # a wrong time that is left out does not count
    source[0]["started_wall_ms"] = 1_700_000_000_000 // 60_000 * 60_000
    c = [time.localtime(source[0]["started_wall_ms"] / 1000 + 60 * m) for m in (8, 14)]
    text = "-".join(f"{x.tm_hour}:{x.tm_min:02d}" for x in c)
    for row in source:
        if row.get("st") == 2 and 480 * S <= row["t"] < 840 * S:
            row["out"]["p"] = (row["out"]["p"][0] + 0.27, *row["out"]["p"][1:])
    _, everything = night(source, model)
    _, found = night(source, model, left_out(text))
    assert not all(f["moved"]["none"] for f in everything)
    assert found and all(f["moved"]["none"] for f in found), found
    assert not [f for f in found if f["at"] < 840 * S < f["at"] + f["after_s"] * S], found
    print("self-test passed: 13 sessions, 1 file")


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        return self_test()
    if args[:1] == ["--synthetic"]:
        return synthetic(args[1:])
    if len(args) < 2 or args[0].startswith("-"):
        raise SystemExit(__doc__)
    model, total = None, []
    for i, path in enumerate(args, 1):
        times = re.search(r"@([\d:,-]+)$", path)
        without = left_out(times[1]) if times else ()
        record, found = night(rows(path[:times.start()] if times else path), model, without)
        print(f"# night {i}: " + ("no torso tracker" if record is None and not found else
                                  "nothing learned" if record is None else f"learned {record.n}"))
        if found:
            listing(found)
            summary(found)
            total += found
        if record:
            model = record.model()
    print(f"# all {len(args)} nights")
    summary(total)


if __name__ == "__main__":
    main()
