"""Compare the maps taken from the trackers by the ids of keyframes and map points (findings-2026-12-14-night.md, 5.2)

Reads map_<id>.db, general.db and kf_<id>.db of every folder under the given directory (read-only).
Only ids, flags and counts are read and printed: no images, no descriptors, no positions.

usage: maps_ids.py <folder that holds <date>_<tail>/mapdata>"""
import collections
import glob
import itertools
import os
import sqlite3
import sys


def con(path):
    return sqlite3.connect("file:%s?mode=ro&immutable=1" % path, uri=True)


def main(root):
    maps = {}
    for d in sorted(glob.glob(os.path.join(root, "2026*"))):
        p = glob.glob(os.path.join(d, "mapdata", "map_*.db"))
        if not p:
            continue
        label = os.path.basename(d)[-3:] + "@" + os.path.basename(d)[4:8]
        c = con(p[0])
        g = con(os.path.join(d, "mapdata", "general.db"))
        pyr = con(glob.glob(os.path.join(d, "mapdata", "kf_*.db"))[0])
        kf = {(dev, i): bad for dev, i, bad in c.execute("select deviceId, mnId, mbBad from KeyFrame_main")}
        mp = set(c.execute("select deviceId, mnId from MapPoint_main"))
        bow = set(g.execute("select distinct keyframe_device_id, keyframe_id from database"))
        created, entered, order, same = c.execute(
            "select create_sys_time_, last_enter_sys_time_, last_enter_oder_, uuid_ from Map_main").fetchone()
        live = {k for k, bad in kf.items() if not bad}
        maps[label] = {"kf": live, "mp": mp, "uuid": same}
        print(f"== {label}: KeyFrame_main {len(kf)} (bad {len(kf) - len(live)}), in the BoW table {len(bow)}, "
              f"with images {pyr.execute('select count(*) from (select distinct deviceId, mnId from KeyFrame_pyramid)').fetchone()[0]}")
        print(f"   keyframes that are not bad, by deviceId: {dict(collections.Counter(dev for dev, _ in live))}")
        print(f"   map points by deviceId: {dict(collections.Counter(dev for dev, _ in mp))}")
        print(f"   map created {created}, last entered {entered}, enter order {order}")
    print("\nsame map uuid in every folder:", len({m["uuid"] for m in maps.values()}) == 1)
    print("\npairwise shared ids (same deviceId and mnId; keyframes that are not bad)")
    for a, b in itertools.combinations(maps, 2):
        A, B = maps[a], maps[b]
        print(f"  {a} vs {b}: keyframes shared {len(A['kf'] & B['kf'])}, only {a} {len(A['kf'] - B['kf'])}, only {b} {len(B['kf'] - A['kf'])} | "
              f"map points shared {len(A['mp'] & B['mp'])}, only {a} {len(A['mp'] - B['mp'])}, only {b} {len(B['mp'] - A['mp'])}")


if __name__ == "__main__":
    main(sys.argv[1])
