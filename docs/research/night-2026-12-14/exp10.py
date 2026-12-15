"""Would the first seconds after completion improve the scale? (findings-2026-12-14-night.md, chapter 4)

For each attempt whose post-completion interval is long enough, the interval is split at W seconds.
A transform is refitted on the first W seconds only (static model, scale free), and every transform
is scored on the rest of the interval (grip refit, as in exp9.py).  Nothing of the scored part is
used by the refit, so the numbers are held-out.

usage: exp10.py <attempt folder> [<first start unix ms>]
needs: numpy, scipy, and ../calib-accel-2026-12-10 (calibx.py, exp1.py, exp2.py, exp3.py)
Prints tables only (no positions)."""
import os
import sys
import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calib-accel-2026-12-10"))
from calibx import *  # noqa: E402,F401,F403
import exp1  # noqa: E402
import exp2  # noqa: E402
import exp3  # noqa: E402

WINDOWS = (3.0, 5.0, 10.0)
MIN_REST = 5.0


def refit(att, T, lo, hi, free_theta):
    """Static fit with a free scale on the after samples in [lo, hi)."""
    S = exp2.after_samples(att, (lo, hi), T["dp"])
    if len(S["t"]) < 30:
        return None
    pf = PosFit(S, scale_free=True, beta=False, ridge=RIDGE)
    th = best_angle(pf.cost, T["theta"]) if free_theta else T["theta"]
    sol = pf.solution(th)
    return {"theta": th, "t": sol["t"], "scale": sol["scale"], "dp": T["dp"], "e": sol["e"],
            "hac": exp1.hac_se(pf, sol), "offpivot": exp2.off_pivot(S), "n": len(S["t"])}


def main(dirpath, first=0):
    atts = [Attempt(p) for p in exp3.load(dirpath)]
    atts = [a for a in atts if a.started >= first and a.after]
    for W in WINDOWS:
        print(f"\n== refit on the first {W:.0f} s after completion, scored on the rest (RMS mm)")
        print("att start(last 6) rest_s n | recorded  refit(theta fixed)  refit(theta free)  oracle | "
              "scale rec  fixed  free  rest | offpivot_cm  hac%")
        rows = []
        for k, att in enumerate(atts, 1):
            T = exp1.recorded_transform(att)
            lo, hi = exp1.overlap_interval(att, T)
            if hi - lo < W + MIN_REST:
                continue
            rest = (lo + W, hi)
            A = refit(att, T, lo, lo + W, False)
            B = refit(att, T, lo, lo + W, True)
            O = refit(att, T, rest[0], rest[1], True)
            if A is None or B is None or O is None:
                continue
            e = [exp1.evaluate(att, X, rest)["rms"] * 1e3 for X in (T, A, B, O)]
            n = exp1.evaluate(att, T, rest)["n"]
            rows.append(e + [T["scale"], A["scale"], B["scale"], O["scale"]])
            print(f"a{k} {str(att.started)[-6:]} {rest[1] - rest[0]:5.1f} {n:4d} | {e[0]:5.1f} {e[1]:5.1f} {e[2]:5.1f} {e[3]:5.1f} | "
                  f"{T['scale']:.3f} {A['scale']:.3f} {B['scale']:.3f} {O['scale']:.3f} | {A['offpivot'] * 100:5.1f} {A['hac'] * 100:5.2f}")
        if rows:
            r = np.array(rows)
            print(f"mean over {len(r)} attempts | {r[:, 0].mean():5.1f} {r[:, 1].mean():5.1f} {r[:, 2].mean():5.1f} {r[:, 3].mean():5.1f} | "
                  f"better than recorded: fixed {int((r[:, 1] < r[:, 0]).sum())}/{len(r)}, free {int((r[:, 2] < r[:, 0]).sum())}/{len(r)} | "
                  f"|scale - rest| mean: rec {np.abs(r[:, 4] - r[:, 7]).mean() * 100:.1f}%, fixed {np.abs(r[:, 5] - r[:, 7]).mean() * 100:.1f}%, "
                  f"free {np.abs(r[:, 6] - r[:, 7]).mean() * 100:.1f}%")


if __name__ == "__main__":
    main(sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 0)
