"""Evaluate the transforms printed by the product (`openut calib-replay`) on the post-completion
intervals, with the same error measure as exp1.evaluate.

usage: replay_eval.py <attempt folder> <replay output folder> <suffix>...
The replay output of attempt-<start>-*.json is read from <replay output folder>/<last 6 digits of
start>.<suffix>.txt (the output of `openut calib-replay FILE [options]`).  Prints tables only."""
import sys, re
import numpy as np
from calibx import *
import exp1, exp3


def parse(path):
    txt = open(path, encoding="utf-8").read()
    th = float(re.search(r"仕上げの θ ([-\d.]+) 度", txt).group(1))
    m = re.search(r"当てはめ.*時刻差 (-?\d+) ms.*倍率 ([\d.]+).*t_m x ([-\d.]+) y ([-\d.]+) z ([-\d.]+)", txt)
    return {"theta": np.radians(th), "dp": int(m.group(1)), "scale": float(m.group(2)),
            "t": np.array([float(m.group(i)) for i in (3, 4, 5)])}


def main(dirpath, outdir, suffixes):
    atts = [Attempt(p) for p in exp3.load(dirpath)]
    atts = [a for a in atts if a.after]
    iv = [exp1.overlap_interval(a, exp1.recorded_transform(a)) for a in atts]
    for suffix in suffixes:
        Ts = [parse(f"{outdir}/{str(a.started)[-6:]}.{suffix}.txt") for a in atts]
        E = [[exp1.evaluate(aj, Ti, ivj) for aj, ivj in zip(atts, iv)] for Ti in Ts]
        rms = np.array([[e["rms"] * 1e3 for e in row] for row in E])
        med = np.array([[e["median"] * 1e3 for e in row] for row in E])
        off = ~np.eye(len(atts), dtype=bool)
        print(suffix, "scale", [T["scale"] for T in Ts])
        print("   same rms", np.round(np.diag(rms), 2), f"mean {np.diag(rms).mean():.2f}", "| median", np.round(np.diag(med), 2))
        print(f"   cross rms mean {rms[off].mean():.2f} max {rms[off].max():.2f}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3:])
