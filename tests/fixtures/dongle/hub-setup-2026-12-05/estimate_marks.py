#!/usr/bin/env python3
"""Count how many of VIVE Hub's 64 marks a fixed-target rule would also count.

A rough estimate used in docs/research/findings-2026-12-05-hub-setup.md, not a
port of crates/openut-runtime/src/setup/scan.rs. What it does and omits:

* Reference: the area's forward is the camera direction (-Y of the tracker)
  0.2 s after the area appears in VIVE Hub's window (events.csv, area_shown),
  flattened to the horizontal plane. Up is +Y.
* Aim: the angle from forward, split into left and up components in the plane
  of the swing (the same construction as ScanConfig::aim).
* A mark of marks.csv counts when, between 0.5 s before and 1.2 s after VIVE
  Hub showed it, the aim stays within TOLERANCE_DEG of that direction's target
  (TARGET_DEG from forward) for HOLD_S without a break.
* Omitted: arming at the front, the overspeed rule, and the area's own state.
  Adding them can only lower the count.

Usage: python3 estimate_marks.py [target_deg] [tolerance_deg] [hold_s]
"""
import csv
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TARGET_DEG = float(sys.argv[1]) if len(sys.argv) > 1 else 90.0
TOLERANCE_DEG = float(sys.argv[2]) if len(sys.argv) > 2 else 20.0
HOLD_S = float(sys.argv[3]) if len(sys.argv) > 3 else 0.2


def rows(name):
    with open(os.path.join(HERE, name), newline="", encoding="utf-8") as source:
        return list(csv.DictReader(source))


def rotate(q, v):
    w, x, y, z = q
    tx = 2 * (y * v[2] - z * v[1])
    ty = 2 * (z * v[0] - x * v[2])
    tz = 2 * (x * v[1] - y * v[0])
    return (
        v[0] + w * tx + (y * tz - z * ty),
        v[1] + w * ty + (z * tx - x * tz),
        v[2] + w * tz + (x * ty - y * tx),
    )


def dot(a, b):
    return sum(p * q for p, q in zip(a, b))


poses = [
    (float(r["t_s"]), rotate([float(r[k]) for k in ("qw", "qx", "qy", "qz")], (0.0, -1.0, 0.0)))
    for r in rows("host-pose.csv")
]
starts = [float(r["t_s"]) for r in rows("events.csv") if r["kind"] == "area_shown"]
targets = {"up": (0.0, 1.0), "down": (0.0, -1.0), "left": (1.0, 0.0), "right": (-1.0, 0.0)}
up = (0.0, 1.0, 0.0)


def facing_at(time):
    return next(f for t, f in poses if t >= time)


counted = {}
total = {}
for mark in rows("marks.csv"):
    direction = mark["direction"]
    shown = float(mark["t_s"])
    start = facing_at(starts[int(mark["area"])] + 0.2)
    lift = dot(start, up)
    flat = [s - u * lift for s, u in zip(start, up)]
    norm = math.sqrt(dot(flat, flat))
    forward = [c / norm for c in flat]
    left = (
        up[1] * forward[2] - up[2] * forward[1],
        up[2] * forward[0] - up[0] * forward[2],
        up[0] * forward[1] - up[1] * forward[0],
    )
    goal = [c * TARGET_DEG for c in targets[direction]]
    held_since = None
    reached = False
    for time, facing in poses:
        if time < shown - 0.5 or time > shown + 1.2:
            continue
        amplitude = math.degrees(math.acos(max(-1.0, min(1.0, dot(facing, forward)))))
        x, y = dot(facing, left), dot(facing, up)
        length = math.hypot(x, y)
        aim = (x / length * amplitude, y / length * amplitude) if length > 1e-9 else (0.0, 0.0)
        if math.hypot(aim[0] - goal[0], aim[1] - goal[1]) <= TOLERANCE_DEG:
            held_since = time if held_since is None else held_since
            reached = reached or time - held_since >= HOLD_S
        else:
            held_since = None
    total[direction] = total.get(direction, 0) + 1
    counted[direction] = counted.get(direction, 0) + int(reached)

print(f"target {TARGET_DEG:g} deg, tolerance {TOLERANCE_DEG:g} deg, hold {HOLD_S:g} s")
for direction in ("up", "down", "left", "right"):
    print(f"  {direction:5} {counted[direction]:2} / {total[direction]}")
print(f"  total {sum(counted.values()):2} / {sum(total.values())}")
