"""Where does a tracker return after a short loss?  (wrong-return.md 3)

Reads the motion record of one session (motion-record.md 4) and prints one row per loss
(status 4) or gap of at most 60 s that a tracker came back from:

- how far the output was from the last one before the loss, once tracking had lasted 1 s;
- how far the tracker turned during the loss (its IMU goes on) and in the first tracked pose;
- how far the headset and the other trackers moved meanwhile;
- how far the tracker is from its usual place next to the headset, before and after
  ("offset": the median over samples with the same headset height and pitch);
- the same after undoing the jump as one rotation about the vertical plus a shift.

"now" is resume_guard as implemented (unlearned-posture.md 3.6), "new" the condition of
wrong-return.md 3.2.  Both judge each return against the last pose before its own loss; the
place that a suspicion keeps over further losses is not replayed.  "stayed" / "came_back" is read from the offsets only, never from the
two rules, so that the rules can be counted against it.

The output holds times, distances and angles only, never a position.  The limits below were
fixed in wrong-return.md before any real record was read by this script.

This is a design reference (Python 3, standard library only), not the product code.

Usage: python3 -I returns.py [--all] SESSION_FOLDER_OR_FILE...
       python3 -I returns.py --self-test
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
GAP_US = S                  # poses this far apart are a gap, as in learning.rs
LONGEST_US = 60 * S         # longer losses are not judged
SETTLE_US = S               # tracking has to last this long before the position is read
JUMP_M = 0.20               # resume_jump_m
TURN_DEG = 10.0
STILL_M = 0.10
WINDOW_US = 600 * S         # how far the offsets look back and ahead
JUST_US = 10 * S            # "before" is the offset of the last 10 s before the loss
NOISE_US = 120 * S
HEIGHT_M, PITCH_DEG = 0.05, 15.0
MIN_ALIKE, MIN_SAMPLES = 10, 5
OFFSET_M = 0.15             # an offset is a wrong place from here on, or from 3 x noise
CYCLE_S, CYCLE_TOLERANCE_S = 3924.0, 3.0    # the log file of a tracker (loss-kinds.md 7.2)
SHORT_US = 1_500_000
LISTED_M = 0.10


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


def angle_deg(a, b):
    q = mul(b, conj(a))
    return math.degrees(2 * math.atan2(math.hypot(*q[1:]), abs(q[0])))


def yaw_only(q):
    """The part of a rotation about +Y."""
    return unit((q[0], 0.0, q[2], 0.0)) or (1.0, 0.0, 0.0, 0.0)


def sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def add(a, b):
    return tuple(x + y for x, y in zip(a, b))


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


def rows(path):
    for file in segments(path):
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


class Tracker:
    """Settled tracked poses at 10 Hz, and the returns to tracking."""

    def __init__(self):
        self.track = []             # (t, position, rotation)
        self.returns = []
        self.short = []             # when a loss of at most 1.5 s began
        self.anew = []              # when it was in status 3
        self.last = None            # time of the last pose
        self.since = None           # start of the present run of tracked poses
        self.before = None          # the last settled pose
        self.lost_at = None
        self.lost_q = None          # rotation of the last pose of the loss
        self.turn = None            # largest turn of the loss away from `before`
        self.first_turn = None
        self.kind = None

    def lose(self, t, kind):
        if self.lost_at is None:
            self.lost_at, self.kind = t, kind
        self.since = None

    def forget(self):
        """The transform changed or the tracker started anew: nothing to compare with."""
        self.before, self.lost_at, self.since = None, None, None
        self.lost_q, self.turn, self.first_turn, self.kind = None, None, None, None

    def pose(self, t, status, p, q):
        if self.last is not None and t - self.last >= GAP_US:
            self.lose(self.last, "gap")
        self.last = t
        if status == 4:
            self.lose(t, "loss")
            if q:
                self.lost_q = q
                if self.before:
                    self.turn = max(self.turn or 0.0, angle_deg(self.before[2], q))
            return
        if status == 3:             # it starts anew: the product drops the comparison as well
            self.forget()
            self.anew.append(t)
            return
        if status != 2:             # no pose, but what came before stays, as in learning.rs
            self.lose(t, "other")
            return
        if p is None or q is None:
            return
        if self.since is None:
            self.since = t
            if self.lost_q:
                self.first_turn = angle_deg(self.lost_q, q)
        if t - self.since < SETTLE_US:
            return
        if self.lost_at is not None:
            if self.before and self.since - self.before[0] <= LONGEST_US:
                self.returns.append({
                    "lost": self.lost_at, "back": self.since, "at": t, "kind": self.kind,
                    "before": self.before, "after": (t, p, q),
                    "turn_loss": self.turn, "turn_return": self.first_turn})
            if self.since - self.lost_at <= SHORT_US:
                self.short.append(self.lost_at)
            self.lost_at, self.kind = None, None
        self.lost_q, self.turn, self.first_turn = None, None, None
        self.before = (t, p, q)
        if not self.track or t - self.track[-1][0] >= S // 10:
            self.track.append((t, p, q))


def load(source):
    head, trackers, limits, stops = [], {}, [], []
    transform, wall = None, None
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
                        and (not head or t - head[-1][0] >= S // 10)):
                    q = unit(d["q"])
                    if q:
                        head.append((t, tuple(d["p"]), q))
        elif kind == "pose" and row.get("dev") is not None:
            out = row.get("out") or {}
            tracker = trackers.setdefault(row["dev"], Tracker())
            tracker.pose(t, row.get("st"), tuple(out["p"]) if out.get("p") else None,
                         unit(out["q"]) if out.get("q") else None)
        elif kind == "space":
            now = [row.get(k) for k in ("axis_map", "calibration", "body_rotation", "origin_offset")]
            if transform is not None and now != transform:      # each segment repeats it
                limits.append(t)
                for tracker in trackers.values():
                    tracker.forget()
            transform = now
        elif kind == "est" and row.get("event") in ("runaway", "recover", "tracked"):
            stops.append((t, row.get("dev"), row["event"]))
    head.sort(key=lambda h: h[0])
    return head, trackers, sorted(limits), stops, wall


def nearest(items, t, within=S // 4):
    """The item closest in time, from a list sorted by its first field."""
    i = bisect.bisect_left(items, (t,))
    near = [x for x in items[max(0, i - 1):i + 1] if abs(x[0] - t) <= within]
    return min(near, key=lambda x: abs(x[0] - t)) if near else None


def stopped(stops, dev):
    """When the runaway stop, not the camera, gave the output of `dev`."""
    out, start = [], None
    for t, d, event in stops:
        if d != dev:
            continue
        if event == "runaway":
            start = t if start is None else start
        elif start is not None:
            out.append((start - S // 10, t + S))
            start = None
    if start is not None:
        out.append((start - S // 10, 1 << 62))
    return out


def relation(head, track):
    """At 1 Hz: (time, headset height, headset pitch, tracker seen from the headset's yaw)."""
    out = []
    for t, p, _ in track:
        if out and t - out[-1][0] < S:
            continue
        h = nearest(head, t)
        if not h:
            continue
        ahead = rotate(h[2], (0.0, 0.0, -1.0))
        level = math.hypot(ahead[0], ahead[2])
        if level < 0.3:             # looking straight up or down: no yaw
            continue
        half = math.atan2(-ahead[0], -ahead[2]) / 2
        seen = rotate((math.cos(half), 0.0, -math.sin(half), 0.0), sub(p, h[1]))
        out.append((t, h[1][1], math.degrees(math.atan2(ahead[1], level)), seen))
    return out


def offset(usual, now):
    """The median difference from the usual place: (up, level) in metres, or None."""
    gaps = []
    for _, height, pitch, seen in now:
        alike = [u[3] for u in usual
                 if abs(u[1] - height) <= HEIGHT_M and abs(u[2] - pitch) <= PITCH_DEG]
        if len(alike) >= MIN_ALIKE:
            gaps.append([s - statistics.median(a) for s, a in zip(seen, zip(*alike))])
    if len(gaps) < MIN_SAMPLES:
        return None
    x, y, z = (statistics.median(g) for g in zip(*gaps))
    return y, math.hypot(x, z)


def size(o):
    return None if o is None else math.hypot(*o)


def analyse(source):
    head, trackers, limits, stops, wall = load(source)
    result = []
    for dev, tracker in sorted(trackers.items()):
        halts = stopped(stops, dev)
        halted = lambda t: any(a <= t <= b for a, b in halts)
        track = [s for s in tracker.track if not halted(s[0])]
        around = sorted(limits + tracker.anew)
        for i, r in enumerate(tracker.returns):
            b, a = r["before"], r["after"]
            if halted(b[0]) or halted(a[0]):
                continue
            jump = sub(a[1], b[1])
            h0, h1 = nearest(head, b[0]), nearest(head, a[0])
            hmd = math.dist(h0[1], h1[1]) if h0 and h1 else None
            others = []
            for other, o in trackers.items():
                p0, p1 = nearest(o.track, b[0]), nearest(o.track, a[0])
                if other != dev and p0 and p1:
                    others.append(math.dist(p0[1], p1[1]))
            moves = ([hmd] if hmd is not None else []) + others
            still = bool(moves) and max(moves) < STILL_M
            turn = angle_deg(b[2], a[2])
            row = {
                "dev": dev, "at_s": r["lost"] / S, "wall_ms": wall and wall + r["lost"] // 1000,
                "kind": r["kind"], "length_s": (r["back"] - r["lost"]) / S,
                "jump_m": math.hypot(*jump), "up_m": jump[1], "turn_loss": r["turn_loss"],
                "turn_return": r["turn_return"], "turn": turn, "hmd_m": hmd,
                "others_m": max(others) if others else None, "still": still,
                "now": (math.hypot(*jump) > JUMP_M and still and turn < TURN_DEG
                        and (r["turn_loss"] or 0.0) < TURN_DEG),
                "new": (math.hypot(*jump) > JUMP_M and still
                        and (turn if r["turn_loss"] is None else r["turn_loss"]) < TURN_DEG),
                "cycle": next((k for k in range(1, 5) for t in tracker.short
                               if abs((r["lost"] - t) / S - k * CYCLE_S) <= k * CYCLE_TOLERANCE_S
                               and r["back"] - r["lost"] <= SHORT_US), None),
                "before": None, "after": None, "undone": None, "noise": None, "label": "-"}
            if row["jump_m"] >= LISTED_M:
                start = max([t for t in around if t <= b[0]], default=0)
                end = min([t for t in around if t > a[0]]
                          + [x["lost"] for x in tracker.returns[i + 1:i + 2]] + [a[0] + WINDOW_US])
                start = max(start, b[0] - WINDOW_US)
                old = [s for s in track if start <= s[0] <= b[0]]
                fresh = [s for s in track if a[0] <= s[0] < end]
                seen = relation(head, old)
                usual = [s for s in seen if s[0] <= b[0] - JUST_US]
                row["before"] = offset(usual, [s for s in seen if s[0] > b[0] - JUST_US])
                row["after"] = offset(usual, relation(head, fresh))
                recent = [s for s in seen if s[0] > b[0] - NOISE_US]
                row["noise"] = offset([s for s in seen if s[0] <= b[0] - NOISE_US], recent)
                back = yaw_only(mul(b[2], conj(a[2])))
                shift = sub(b[1], rotate(back, a[1]))
                row["undone"] = offset(usual, relation(
                    head, [(t, add(rotate(back, p), shift), q) for t, p, q in fresh]))
                before, after = size(row["before"]), size(row["after"])
                limit = max(OFFSET_M, 3 * (size(row["noise"]) or 0.0))
                if before is not None and after is not None:
                    if after >= limit and before < after / 2:
                        row["label"] = "stayed"
                    elif before >= limit and after < before / 2:
                        row["label"] = "came_back"
                    else:
                        row["label"] = "unclear"
                row["watched_s"] = (end - a[0]) / S
            result.append(row)
    return sorted(result, key=lambda r: r["at_s"])


def listing(report, everything):
    cm = lambda v: "-" if v is None else f"{v * 100:.1f}"
    deg = lambda v: "-" if v is None else f"{v:.1f}"
    pair = lambda o: "-" if o is None else f"{o[0] * 100:+.0f}/{o[1] * 100:.0f}"
    print("at_s local dev kind length_s jump_cm up_cm turn_loss turn_return hmd_cm others_cm "
          "now new cycle before after undone noise watched_s label")
    for r in report:
        if not everything and r["jump_m"] < LISTED_M:
            continue
        local = (time.strftime("%H:%M:%S", time.localtime(r["wall_ms"] / 1000))
                 if r["wall_ms"] else "-")
        print(f"{r['at_s']:.1f} {local} {r['dev']} {r['kind']} {r['length_s']:.1f} "
              f"{cm(r['jump_m'])} {r['up_m'] * 100:+.1f} {deg(r['turn_loss'])} "
              f"{deg(r['turn_return'])} {cm(r['hmd_m'])} {cm(r['others_m'])} "
              f"{int(r['now'])} {int(r['new'])} {r['cycle'] or '-'} {pair(r['before'])} "
              f"{pair(r['after'])} {pair(r['undone'])} {pair(r['noise'])} "
              f"{r.get('watched_s', 0):.0f} {r['label']}")


def summary(report):
    cm = lambda v: f"{v * 100:.1f}"
    still = sorted(r["jump_m"] for r in report if r["still"])
    print(f"returns {len(report)}, with everything else still {len(still)}")
    if still:
        at = lambda q: cm(still[min(len(still) - 1, int(q * len(still)))])
        print(f"  their jump [cm]: median {at(0.5)}, 90% {at(0.9)}, 95% {at(0.95)}, max {cm(still[-1])}")
        print("  their number by jump [cm]: " + ", ".join(
            f"{a}-{b} {sum(a <= 100 * j < b for j in still)}"
            for a, b in ((0, 5), (5, 10), (10, 15), (15, 20), (20, 30), (30, 60), (60, 1000))))
    for rule in ("now", "new"):
        hit = [r["label"] for r in report if r[rule]]
        print(f"rule {rule}: {len(hit)} (" + ", ".join(
            f"{k} {hit.count(k)}" for k in ("stayed", "came_back", "unclear", "-")) + ")")
    missed = sum(r["label"] == "stayed" and not r["new"] for r in report)
    print(f"stayed without rule new: {missed}")


# ---------------------------------------------------------------- self-test

def yaw(deg):
    a = math.radians(deg) / 2
    return (math.cos(a), 0.0, math.sin(a), 0.0)


def body(t, rng):
    """A sitting and a standing body: headset, torso and one foot, with small sway."""
    stand = 1.0 if (t // 40) % 2 else 0.0
    sway = [0.01 * math.sin(t / 3 + k) for k in range(3)]
    turn = yaw(15 * math.sin(t / 11))
    h = (0.2 + sway[0], 1.15 + 0.45 * stand + sway[1], -0.3 + 0.2 * stand + sway[2])
    noise = lambda: tuple(rng.gauss(0, 0.004) for _ in range(3))
    torso = add(add(h, rotate(turn, (0.02, -0.45, 0.05))), noise())
    foot = add((0.3, 0.1, -0.7 + 0.35 * stand), noise())
    return h, turn, torso, foot


def session(wrong=None, wrong_from=None, wrong_to=None, losses=(), hold=None, turn_in_loss=0.0,
            calibrated_at=None, length=700, seed=1):
    """`wrong` is a rigid error (yaw, shift) of the torso tracker between two times."""
    rng, out = random.Random(seed), [{"type": "header", "version": 1}]
    space = {"type": "space", "t": 0, "axis_map": "+x+y+z", "calibration": {"scale": 1.0}}
    out.append(space)
    held = None
    for i in range(length * 20):
        t = i / 20
        at = lambda u: hold[0] if hold and hold[0] <= u <= hold[1] else u
        h, q, torso, foot = body(at(t), rng)
        us = round(t * S)
        if calibrated_at is not None and i == calibrated_at * 20:
            out.append({**space, "t": us, "calibration": {"scale": 1.01}})
        if i == 300 * 20:
            out.append({**space, "t": us})      # a new segment repeats the transform
        out.append({"type": "vr", "t": us, "dev": [{"c": "hmd", "ok": True, "r": 200, "worn": True,
                                                     "p": h, "q": q}]})
        lost = next((x for x in losses if x[0] <= t < x[0] + x[1]), None)
        tq = q
        if wrong and wrong_from <= t < (wrong_to or 1e9) and not lost:
            turn, shift = wrong
            tq = mul(yaw(turn), q)
            torso = add(rotate(yaw(turn), torso), shift)
        if lost:
            tq = mul(yaw(turn_in_loss * (t - lost[0]) / lost[1]), q)
            torso = held
        held = torso
        status = (lost[2] if len(lost) > 2 else 4) if lost else 2
        if status != "gap":                     # a gap has no poses at all
            out.append({"type": "pose", "t": us + 3, "dev": 0, "st": status,
                        "out": {"s": 0, "p": torso, "q": tq}})
        out.append({"type": "pose", "t": us + 5, "dev": 1, "st": 2, "out": {"s": 0, "p": foot, "q": q}})
    return out


def self_test():
    quiet = (395.0, 415.0)          # the body does not move around the loss at 400 s
    up = (0.0, (0.0, 0.27, 0.0))

    def one(**options):
        found = [r for r in analyse(session(**options)) if r["dev"] == 0 and r["at_s"] >= 399]
        assert len(found) == 1, found
        return found[0]

    good = one(losses=[(400, 0.5)], hold=quiet)
    assert good["jump_m"] < 0.05 and not good["now"] and not good["new"], good
    bad = one(losses=[(400, 0.5)], hold=quiet, wrong=up, wrong_from=400)
    assert bad["now"] and bad["new"] and bad["label"] == "stayed", bad
    assert abs(bad["after"][0] - 0.27) < 0.03 and size(bad["undone"]) < 0.05, bad
    # placed with another heading: today's rule misses it, and undoing the jump still fits
    turned = one(losses=[(400, 2.0)], hold=quiet, wrong=(20.0, (0.1, 0.2, 0.2)), wrong_from=400)
    assert not turned["now"] and turned["new"] and turned["label"] == "stayed", turned
    assert 18 < turned["turn_return"] < 22 and turned["turn_loss"] < 2, turned
    assert size(turned["undone"]) < 0.06 < size(turned["after"]), turned
    # it was wrong before, and the loss put it right
    right = one(losses=[(400, 0.5)], hold=quiet, wrong=up, wrong_from=380, wrong_to=400)
    assert right["new"] and right["label"] == "came_back", right
    # the body turned during the loss, or moved, or there was a gap instead of a loss
    assert not one(losses=[(400, 3)], hold=quiet, wrong=up, wrong_from=400, turn_in_loss=15)["new"]
    moving = one(losses=[(399, 4)], wrong=up, wrong_from=399)
    assert not moving["still"] and not moving["new"] and moving["label"] == "stayed", moving
    gap = one(losses=[(400, 3, "gap")], hold=quiet, wrong=up, wrong_from=400)
    assert gap["kind"] == "gap" and gap["now"] and gap["new"], gap
    assert not analyse(session(losses=[(400, 70)], hold=(395, 480)))
    # poses exactly 1 s apart are a gap
    for apart, expected in ((S - 1, 0), (S, 1), (S + 1, 1)):
        tracker, still = Tracker(), (1.0, 0.0, 0.0, 0.0)
        for i in range(20):
            tracker.pose(i * S // 10, 2, (0.0, 1.0, 0.0), still)
        for i in range(20):
            tracker.pose(19 * S // 10 + apart + i * S // 10, 2, (0.0, 1.27, 0.0), still)
        assert len(tracker.returns) == expected, (apart, tracker.returns)
    # status 3 drops the comparison, also in the middle of a loss; other statuses do not
    for losses in ([(400, 0.5, 3)], [(400, 0.5), (400.5, 0.5, 3)], [(400, 0.5, 3), (400.5, 0.5)]):
        found = analyse(session(losses=losses, hold=quiet, wrong=up, wrong_from=400))
        assert not [r for r in found if r["now"] or r["new"] or r["at_s"] >= 399], found
    other = one(losses=[(400, 0.5, -1)], hold=quiet, wrong=up, wrong_from=400)
    assert other["kind"] == "other" and other["now"] and other["new"], other
    # and it ends the comparison with the usual place
    again = analyse(session(losses=[(400, 0.5), (430, 0.5, 3)], hold=quiet, wrong=up, wrong_from=400))
    assert [round(r["watched_s"], 1) for r in again if r["new"]] == [28.5], again
    # another calibration ends what can be compared
    cut = one(losses=[(400, 0.5)], hold=quiet, wrong=up, wrong_from=400, calibrated_at=430)
    assert cut["watched_s"] < 30 and cut["label"] == "stayed", cut
    assert not [r for r in analyse(session(losses=[(400, 5)], hold=quiet, calibrated_at=402))]
    # a short loss 65 min 24 s after another one
    tracker = Tracker()
    for i in range(4000 * 5):
        t = i * S // 5
        lost = 50 <= i / 5 < 50.6 or 3974 <= i / 5 < 3974.6
        tracker.pose(t, 4 if lost else 2, (0.0, 1.0, 0.0), (1.0, 0.0, 0.0, 0.0))
    assert [round(t / S) for t in tracker.short] == [50, 3974], tracker.short
    with tempfile.TemporaryDirectory() as folder:
        name = os.path.join(folder, os.path.basename(folder) + "-001.jsonl.gz")
        with gzip.open(name, "wt", encoding="utf-8") as fh:
            fh.writelines(json.dumps(r) + "\n" for r in
                          session(losses=[(400, 0.5)], hold=quiet, wrong=up, wrong_from=400))
        assert [r["label"] for r in analyse(rows(folder)) if r["new"]] == ["stayed"]
    print("self-test passed: 16 sessions, 1 file")


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        return self_test()
    everything = "--all" in args
    args = [a for a in args if a != "--all"]
    if not args or args[0].startswith("-"):
        raise SystemExit(__doc__)
    total = []
    for i, path in enumerate(args, 1):
        print(f"# session {i}")
        report = analyse(rows(path))
        listing(report, everything)
        summary(report)
        total += report
    if len(args) > 1:
        print(f"# all {len(args)} sessions")
        summary(total)


if __name__ == "__main__":
    main()
