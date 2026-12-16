"""First pass of map point quality from the maps taken from the trackers (findings-2026-12-15-map-quality.md)

Reads map_<id>.db of every folder under the given directory (read-only).  Reads the ids, flags, counters
and world positions of map points.  Prints counts and statistics only: no positions, no descriptors, no images.

usage: mp_quality.py <folder that holds <date>_<tail>/mapdata>"""
import glob
import itertools
import os
import sqlite3
import struct
import sys

import numpy as np


def con(path):
    return sqlite3.connect("file:%s?mode=ro&immutable=1" % path, uri=True)


def load(d):
    c = con(glob.glob(os.path.join(d, "mapdata", "map_*.db"))[0])
    pts = {}
    for dev, i, bad, fixed, nobs, found, visible, first_dev in c.execute(
            "select deviceId, mnId, mbBad, mbIsBAFixed, nObs, mnFound, mnVisible, mnFirstKFdeviceId from MapPoint_main"):
        pts[(dev, i)] = {"bad": bad, "fixed": fixed, "nobs": nobs, "found": found, "visible": visible, "first_dev": first_dev}
    for dev, i, rows, cols, typ, data in c.execute("select deviceId, mnId, rows, cols, type, data from MapPoint_mat where name='mWorldPos'"):
        if data is not None and typ == 5 and rows * cols == 3 and (dev, i) in pts:
            pts[(dev, i)]["pos"] = np.array(struct.unpack("<3f", data))
    kf = {(dev, i): bad for dev, i, bad in c.execute("select deviceId, mnId, mbBad from KeyFrame_main")}
    return pts, kf


def q(v, ps=(10, 50, 90)):
    v = np.asarray(v, dtype=float)
    return "n %4d  " % len(v) + "  ".join("p%d %.3g" % (p, np.percentile(v, p)) for p in ps) if len(v) else "n    0"


def ratio(p):
    return p["found"] / p["visible"] if p["visible"] else np.nan


def describe(name, ps):
    ps = list(ps)
    if not ps:
        print(f"   {name:34s} n    0")
        return
    r = [ratio(p) for p in ps if p["visible"]]
    print(f"   {name:34s} n {len(ps):4d} | bad {sum(1 for p in ps if p['bad']):3d} | nObs {q([p['nobs'] for p in ps])} | found/visible {q(r)} | visible {q([p['visible'] for p in ps])}")


def main(root):
    maps = {}
    for d in sorted(glob.glob(os.path.join(root, "2026*"))):
        if not glob.glob(os.path.join(d, "mapdata", "map_*.db")):
            continue
        label = os.path.basename(d)[-3:] + "@" + os.path.basename(d)[4:8]
        maps[label] = load(d)
    for label, (pts, kf) in maps.items():
        own = {k: p for k, p in pts.items() if k[0] != 0}
        base = {k: p for k, p in pts.items() if k[0] == 0}
        print(f"== {label}: map points {len(pts)} (deviceId 0: {len(base)}, own: {len(own)}); with a position {sum(1 for p in pts.values() if 'pos' in p)}")
        describe("deviceId 0 (from the setup)", base.values())
        describe("own deviceId (added in use)", own.values())
        describe("BA-fixed", [p for p in pts.values() if p["fixed"]])
        describe("not BA-fixed", [p for p in pts.values() if not p["fixed"]])
    print("\n== the same map point (same deviceId and mnId) in two maps: distance between the stored positions (mm)")
    for a, b in itertools.combinations(maps, 2):
        A, B = maps[a][0], maps[b][0]
        common = [k for k in A if k in B and "pos" in A[k] and "pos" in B[k]]
        if not common:
            continue
        dist = np.array([np.linalg.norm(A[k]["pos"] - B[k]["pos"]) for k in common]) * 1e3
        fixed = np.array([bool(A[k]["fixed"]) and bool(B[k]["fixed"]) for k in common])
        print(f"  {a} vs {b}: common {len(common)} | identical (0 mm) {int((dist == 0).sum())} | all: {q(dist, (50, 90, 99))} max {dist.max():.3g} | "
              f"BA-fixed in both: {q(dist[fixed], (50, 90, 99))} | others: {q(dist[~fixed], (50, 90, 99))}")
    print("\n== map points of one tracker over time: removed, kept, added")
    labels = list(maps)
    for a, b in itertools.combinations(labels, 2):
        if a[:3] != b[:3]:
            continue
        A, B = maps[a][0], maps[b][0]
        print(f"  {a} -> {b}")
        describe("removed", [A[k] for k in A if k not in B])
        describe("kept (values of the earlier map)", [A[k] for k in A if k in B])
        describe("added", [B[k] for k in B if k not in A])
        removed = [k for k in A if k not in B]
        print(f"   removed by origin: deviceId 0 {sum(1 for k in removed if k[0] == 0)}, own {sum(1 for k in removed if k[0] != 0)}; "
              f"removed that were marked bad in the earlier map {sum(1 for k in removed if A[k]['bad'])}")


if __name__ == "__main__":
    main(sys.argv[1])
