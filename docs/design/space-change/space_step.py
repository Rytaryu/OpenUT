"""Did the raw space move at a SteamVR space event?  (space-change.md 3.10)

Reads the motion record of one session (motion-record.md 4) and prints one row per group
of space events (events within 2 s of each other):

- the jump of the headset pose in the raw space (yaw, horizontal, vertical), found as
  steps between two successive 60 Hz samples that no head movement can make;
- the horizontal distance from the headset to every tracked tracker, as the median of the
  5 s before and after the group: as recorded, and with the jump applied to the outputs
  after the group ("moved").  The distance stays about the same under the right reading.

"raw_still" means that the saved calibration stays right (case A of 1.2), "raw_moved" that
the calibration has to move with the raw space (case B).  The app log gives the change of
the standing origin at the same event; compare its yaw with the jump (3.10 step 3).

The output holds times since the start of the session, distances and angles only, never a
position.  The limits below were fixed in space-change.md before any real record was read.

This is a design reference (Python 3, standard library only), not the product code.

Usage: python3 -I space_step.py SESSION_FOLDER_OR_FILE...
       python3 -I space_step.py --self-test
"""
import bisect
import gzip
import json
import math
import os
import re
import statistics
import sys
import tempfile

GROUP_US = 2_000_000        # events closer than this are one group
BEFORE_US = 1_000_000       # the events are polled every 0.5 s, so the jump comes earlier
AFTER_US = 1_000_000
RELATION_US = 5_000_000     # the window of the distance to the trackers, on each side
GAP_US = 200_000            # longer without a valid headset pose: the jump is unclear
STEP_M, STEP_M_PER_S = 0.10, 3.0
STEP_DEG, STEP_DEG_PER_S = 10.0, 600.0
MIN_SAMPLES = 30            # per side for the distance to a tracker (about 0.3 s of poses)


def mul(a, b):
    w, x, y, z = a
    p, q, r, s = b
    return (w * p - x * q - y * r - z * s, w * q + x * p + y * s - z * r,
            w * r - x * s + y * p + z * q, w * s + x * r - y * q + z * p)


def conj(q):
    return (q[0], -q[1], -q[2], -q[3])


def rotate(q, v):
    return mul(mul(q, (0.0, *v)), conj(q))[1:]


def unit(q):
    n = math.sqrt(sum(c * c for c in q))
    return tuple(c / n for c in q) if math.isfinite(n) and n > 0 else None


def angle_deg(q):
    return math.degrees(2 * math.atan2(math.sqrt(q[1] ** 2 + q[2] ** 2 + q[3] ** 2), abs(q[0])))


def yaw_deg(q):
    """Signed twist about +Y, as origin_yaw_deg in the app log."""
    a = math.degrees(2 * math.atan2(q[2], q[0]))
    return (a + 180.0) % 360.0 - 180.0


def compose(a, b):
    """The rigid transform a after b, each (rotation, translation)."""
    r = rotate(a[0], b[1])
    return unit(mul(a[0], b[0])), tuple(x + y for x, y in zip(r, a[1]))


def apply(t, p):
    return tuple(x + y for x, y in zip(rotate(t[0], p), t[1]))


IDENTITY = ((1.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0))


def segments(path):
    if os.path.isfile(path):
        return [path]
    name = os.path.basename(os.path.normpath(path))
    best = {}
    for f in os.listdir(path):
        m = re.fullmatch(re.escape(name) + r"-(\d+)\.jsonl(\.gz)?", f)
        if m and (m.group(2) or int(m.group(1)) not in best):
            best[int(m.group(1))] = os.path.join(path, f)
    return [best[k] for k in sorted(best)]


def lines(path):
    for file in segments(path):
        with open(file, "rb") as fh:
            packed = fh.read(2) == b"\x1f\x8b"
        with (gzip.open if packed else open)(file, "rt", encoding="utf-8") as fh:
            try:
                yield from fh
            except EOFError:        # a segment that was cut while it was written
                continue


def parse(line):
    try:
        row = json.loads(line)
    except ValueError:
        return {}
    return row if isinstance(row, dict) else {}


def rows(path):
    """The header, the space events, and only the poses near an event (an hour has 1.6 M rows)."""
    events = [r for r in (parse(x) for x in lines(path) if '"steamvr"' in x[:40])
              if r.get("event") == "space_changed"]
    margin = BEFORE_US + AFTER_US + RELATION_US
    near = sorted(r["t"] for r in events)
    yield from events
    for line in lines(path):
        head = line[:60]
        if '"header"' in head:
            yield parse(line)
        elif '"vr"' in head or '"pose"' in head:
            t = re.search(r'"t":(\d+)', head)
            if t:
                i = bisect.bisect_left(near, int(t[1]) - margin)
                if i < len(near) and near[i] <= int(t[1]) + margin:
                    yield parse(line)


def load(source):
    """Headset samples, tracker outputs by device, and the groups of space events."""
    head, trackers, events = [], {}, []
    for row in source:
        kind, t = row.get("type"), row.get("t")
        if kind == "header" and row.get("version") != 1:
            raise SystemExit("unknown version of the motion record")
        if kind == "vr":
            for d in row.get("dev", []):
                if d.get("c") == "hmd" and d.get("ok") and d.get("r") == 200 and "p" in d and "q" in d:
                    q = unit(d["q"])
                    if q:
                        head.append((t, q, tuple(d["p"]), d.get("worn")))
        elif kind == "pose" and row.get("st") == 2 and row.get("dev") is not None:
            out = row.get("out") or {}
            if out.get("p"):
                trackers.setdefault(row["dev"], []).append((t, tuple(out["p"])))
        elif kind == "steamvr" and row.get("event") == "space_changed":
            events.append((t, row.get("cause") or "event"))
    head.sort(key=lambda h: h[0])
    for v in trackers.values():
        v.sort(key=lambda p: p[0])
    groups = []
    for t, cause in sorted(events):
        if groups and t - groups[-1][-1][0] <= GROUP_US:
            groups[-1].append((t, cause))
        else:
            groups.append([(t, cause)])
    return head, trackers, groups


def headset_jump(head, start, end):
    """(result, transform of the raw space, [(time, yaw, distance) of a step]) in [start, end]."""
    inside = [h for h in head if start <= h[0] <= end]
    if len(inside) < 2:
        return "no_hmd", IDENTITY, []
    if inside[0][0] - start > GAP_US or end - inside[-1][0] > GAP_US:
        return "unclear", IDENTITY, []
    total, steps = IDENTITY, []
    for (t0, q0, p0, _), (t1, q1, p1, _) in zip(inside, inside[1:]):
        dt = (t1 - t0) / 1e6
        if t1 - t0 > GAP_US:
            return "unclear", IDENTITY, []
        turn = unit(mul(q1, conj(q0)))
        if (math.dist(p0, p1) > STEP_M + STEP_M_PER_S * dt
                or angle_deg(turn) > STEP_DEG + STEP_DEG_PER_S * dt):
            back = rotate(turn, p0)
            total = compose((turn, tuple(a - b for a, b in zip(p1, back))), total)
            steps.append((t1, yaw_deg(turn), math.hypot(p1[0] - p0[0], p1[2] - p0[2])))
    return ("raw_moved" if steps else "raw_still"), total, steps


def distances(head, track, start, end, move=IDENTITY):
    """Horizontal headset-tracker distances in [start, end], each pose with the last sample."""
    out, i = [], 0
    for t, p in track:
        if not start <= t <= end:
            continue
        while i + 1 < len(head) and head[i + 1][0] <= t:
            i += 1
        if head and 0 <= t - head[i][0] <= 50_000 and head[i][3] is not False:
            q = apply(move, p)
            out.append(math.hypot(q[0] - head[i][2][0], q[2] - head[i][2][2]))
    return statistics.median(out) if len(out) >= MIN_SAMPLES else None


def analyse(source):
    head, trackers, groups = load(source)
    for group in groups:
        first, last = group[0][0], group[-1][0]
        result, jump, steps = headset_jump(head, first - BEFORE_US, last + AFTER_US)
        times = [s[0] for s in steps]
        at = [h for h in head if h[0] < (times[0] if times else first)]
        moved = [b - a for a, b in zip(at[-1][2], apply(jump, at[-1][2]))] if at else [0, 0, 0]
        relation = {}
        # with a jump, the outputs before the first step and after the last one
        lo, hi = (times[0] - 1, times[-1]) if times else (first - BEFORE_US, last + AFTER_US)
        for dev, track in sorted(trackers.items()):
            relation[dev] = (distances(head, track, lo - RELATION_US, lo),
                             distances(head, track, hi, hi + RELATION_US),
                             distances(head, track, hi, hi + RELATION_US, jump))
        yield {"at_s": first / 1e6, "events": [(t / 1e6, c) for t, c in group], "result": result,
               "steps": [(t / 1e6, yaw, m) for t, yaw, m in steps], "yaw_deg": yaw_deg(jump[0]),
               "tilt_deg": angle_deg(mul(jump[0], conj(unit((jump[0][0], 0.0, jump[0][2], 0.0)
                                                            if jump[0][0] or jump[0][2] else jump[0])))),
               "horizontal_m": math.hypot(moved[0], moved[2]), "vertical_m": moved[1],
               "relation": relation}


def show(report):
    metres = lambda v: "-" if v is None else f"{v:.2f}"
    for r in report:
        print("events " + ", ".join(f"{t:.3f} s {c}" for t, c in r["events"]))
        line = f"  hmd {r['result']}"
        if r["result"] == "raw_moved":
            line += (f" yaw_deg={r['yaw_deg']:.1f} tilt_deg={r['tilt_deg']:.1f} horizontal_m="
                     f"{r['horizontal_m']:.3f} vertical_m={r['vertical_m']:.3f} steps="
                     + ", ".join(f"{t:.3f} s ({yaw:+.1f} deg, {m:.3f} m)" for t, yaw, m in r["steps"]))
        print(line)
        for dev, (before, kept, moved) in r["relation"].items():
            print(f"  tracker {dev}: horizontal distance to the headset [m] before {metres(before)}, "
                  f"after {metres(kept)}" + (f", moved {metres(moved)}" if r["result"] == "raw_moved" else ""))


def self_test():
    """Synthetic sessions: case A, case B, two steps, a lost headset, and a fast head turn."""
    def yaw(deg):
        a = math.radians(deg) / 2
        return (math.cos(a), 0.0, math.sin(a), 0.0)

    def make(moves, events, lost=None, spin=0.0):
        # moves: (time, transform of the raw space); the body itself stays at one place, so
        # the output of the unchanged calibration does not move with the raw space
        out = [{"type": "header", "version": 1}]
        for i in range(60 * 20):
            t = round(i * 1e6 / 60)
            space = IDENTITY
            for at, m in moves:
                if t >= at * 1e6:
                    space = compose(m, space)
            q = yaw(20 * math.sin(i / 40) + spin * max(0.0, min(1.0, (t / 1e6 - 9.8) / 0.4)))
            hq, hp = compose(space, (q, (1.0 + 0.05 * math.sin(i / 30), 1.6, -0.7)))
            if lost is None or not lost[0] <= t / 1e6 <= lost[1]:
                out.append({"type": "vr", "t": t, "dev": [{"c": "hmd", "ok": True, "r": 200, "worn": True,
                                                           "p": list(hp), "q": list(hq)}]})
            body = (1.05, 1.0, -0.6)
            out.append({"type": "pose", "t": t + 3, "st": 2, "dev": 0,
                        "out": {"s": 0, "p": list(body)}})
        out += [{"type": "steamvr", "t": round(t * 1e6), "event": "space_changed", "cause": "StandingZeroPoseReset"}
                for t in events]
        return out

    def session(*args, **options):
        return next(iter(analyse(make(*args, **options))))

    d1, d2 = (yaw(124.6), (0.9, 0.0, 0.3)), (yaw(143.2), (-0.2, 0.03, 0.4))
    still = session([], [10.0])
    assert still["result"] == "raw_still" and abs(still["relation"][0][0] - still["relation"][0][1]) < 0.05, still
    moved = session([(9.8, d1)], [10.0])
    assert moved["result"] == "raw_moved" and abs(moved["yaw_deg"] - 124.6) < 2.0, moved
    before, kept, applied = moved["relation"][0]
    assert abs(before - applied) < 0.05 < abs(before - kept), moved
    twice = session([(9.8, d1), (10.3, d2)], [10.0, 10.5])
    want = yaw_deg(compose(d2, d1)[0])
    assert len(twice["steps"]) == 2 and abs(twice["steps"][0][1] - 124.6) < 2.0 and abs(twice["yaw_deg"] - want) < 3.0, (twice, want)
    assert session([(9.8, d1)], [10.0], lost=(9.7, 10.2))["result"] == "unclear"
    assert session([], [10.0], spin=160.0)["result"] == "raw_still"
    with tempfile.TemporaryDirectory() as folder:
        name = os.path.join(folder, os.path.basename(folder) + "-001.jsonl.gz")
        with gzip.open(name, "wt", encoding="utf-8") as fh:
            fh.writelines(json.dumps(r, separators=(",", ":")) + "\n" for r in make([(9.8, d1)], [10.0]))
        assert list(analyse(rows(folder))) == [moved]
    print("self-test passed: 5 sessions, 1 file")


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        return self_test()
    if not args or args[0].startswith("-"):
        raise SystemExit(__doc__)
    for i, path in enumerate(args, 1):
        print(f"# session {i}")
        show(analyse(rows(path)))


if __name__ == "__main__":
    main()
