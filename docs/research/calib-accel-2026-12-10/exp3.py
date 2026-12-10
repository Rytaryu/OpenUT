"""12/10 session: 5 attempts with post-completion records.  Same-attempt and
cross-attempt error, pooled reference scale, and sensitivity of the acceleration term."""
import sys, glob, json
import numpy as np
from calibx import *
import exp1, exp2

# Session boundaries of the records analysed on 2026-12-10 (attempt start, unix ms).
D10 = 1796860800000      # 2026-12-10 00:00 UTC: attempts with post-completion records
NEW_MAP = 1796650000000  # 2026-12-07 13:39 UTC: first attempt on the current tracker map


def load(dirpath):
    paths = [p for p in sorted(glob.glob(dirpath + "/attempt-*.json"))
             if json.load(open(p)).get("end") == "completed"]
    return paths


def methods_list():
    return ["recorded", "scale 1"] + [f"{k} {l}" for k in ("static", "accel") for l, _ in exp1.TAUS]


def get(r, name):
    if name == "recorded":
        return r["recorded"]
    if name == "scale 1":
        return r["one"]
    k, l = name.split()
    return r[k + "_T"][l]


def evaluate_all(out, rows, label, names=None):
    names = names or methods_list()
    print(f"\n== {label}: RMS mm on post-completion intervals (grip refit on the interval)")
    print("method        same-attempt: " + " ".join(f"  i{k+1}  " for k in range(len(rows))) + "| mean  median-mean || cross mean  cross median  cross max")
    res = {}
    for name in names:
        M = np.full((len(out), len(rows)), np.nan)
        Md = np.full((len(out), len(rows)), np.nan)
        for i, ri in enumerate(out):
            for j, rj in enumerate(rows):
                e = exp1.evaluate(rj["att"], get(ri, name), rj["interval"])
                M[i, j], Md[i, j] = e["rms"] * 1e3, e["median"] * 1e3
        same = np.array([M[out.index(rj), j] for j, rj in enumerate(rows)])
        samed = np.array([Md[out.index(rj), j] for j, rj in enumerate(rows)])
        mask = np.ones_like(M, bool)
        for j, rj in enumerate(rows):
            mask[out.index(rj), j] = False
        off = M[mask]
        res[name] = (M, same, off)
        print(f"{name:12s}               " + " ".join(f"{v:6.2f}" for v in same)
              + f" | {same.mean():6.2f} {samed.mean():6.2f} || {off.mean():8.2f} {np.median(off):10.2f} {off.max():10.2f}")
    return res


def pooled_scale(rows, beta=False):
    """One (theta, s, t) for all intervals, a separate grip per interval; static model."""
    blocks = []
    for r in rows:
        S = exp2.after_samples(r["att"], r["interval"], r["st1"]["dp"], accel={} if beta else None)
        blocks.append(S)
    n = sum(len(S["t"]) for S in blocks)
    pt = np.concatenate([S["pt"] for S in blocks]); pc = np.concatenate([S["pc"] for S in blocks])
    ptm, pcm = pt.mean(0), pc.mean(0)
    k = 3 + 3 * len(blocks) + 1 + (1 if beta else 0)
    A = np.zeros((n, 3, k)); row = 0
    for b, S in enumerate(blocks):
        m = len(S["t"])
        A[row:row + m, :, 0:3] = np.eye(3)
        A[row:row + m, :, 3 + 3 * b:6 + 3 * b] = S["Rt"]
        A[row:row + m, :, 3 + 3 * len(blocks)] = S["pt"] - ptm
        if beta:
            A[row:row + m, :, -1] = S["a"]
        row += m
    A = A.reshape(3 * n, k)
    pcc = pc - pcm
    z = np.zeros(n)
    parts = [np.stack([z, pcc[:, 1], z], 1), np.stack([pcc[:, 0], z, pcc[:, 2]], 1), np.stack([-pcc[:, 2], z, pcc[:, 0]], 1)]
    pinv = np.linalg.pinv(A)
    coef = [pinv @ p.reshape(-1) for p in parts]
    res = [p.reshape(-1) - A @ c for p, c in zip(parts, coef)]
    cost = lambda th: float(np.sum((res[0] + np.cos(th) * res[1] + np.sin(th) * res[2]) ** 2))
    th = best_angle(cost)
    x = coef[0] + np.cos(th) * coef[1] + np.sin(th) * coef[2]
    s = x[3 + 3 * len(blocks)]
    return {"theta": th, "scale": float(s), "rms": float(np.sqrt(cost(th) / n)), "n": n,
            "beta": float(x[-1]) if beta else 0.0}


def main(dirpath):
    paths = load(dirpath)
    out_all = exp1.run(paths, verbose=False)
    out = [r for r in out_all if r["att"].started >= D10]
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    print("intervals (s):", [round(r["interval"][1] - r["interval"][0], 2) for r in rows])
    print("== reference scale from each post-completion interval (free static / with accel)")
    for k, r in enumerate(rows):
        S = exp2.after_samples(r["att"], r["interval"], r["st1"]["dp"], accel={})
        a, b = exp2.free_fit(S, False), exp2.free_fit(S, True)
        arms = np.sqrt((S["a"] ** 2).sum(1).mean())
        Sc = samples(r["att"], r["times"], r["st1"]["dp"], accel={})
        arms_c = np.sqrt((Sc["a"] ** 2).sum(1).mean())
        print(f"i{k+1}: n {len(S['t'])} offpivot {exp2.off_pivot(S)*100:5.1f} cm  static s {a['scale']:.4f} (hac {a['hac']*100:.2f}%)"
              f"  accel s {b['scale']:.4f} beta {b['beta']*1e3:5.2f}e-3  rms {a['rms']*1e3:.1f}/{b['rms']*1e3:.1f} mm"
              f"  accel rms after {arms:.2f} m/s2, calibration window {arms_c:.2f} m/s2")
    p = pooled_scale(rows)
    pb = pooled_scale(rows, beta=True)
    print(f"pooled over {len(rows)} intervals: static s {p['scale']:.4f} theta {np.degrees(p['theta']):.3f} rms {p['rms']*1e3:.2f} mm n {p['n']};"
          f" with accel s {pb['scale']:.4f} beta {pb['beta']*1e3:.2f}e-3 rms {pb['rms']*1e3:.2f}")
    big = [r for r in rows if r["interval"][1] - r["interval"][0] > 5]
    p2 = pooled_scale(big)
    print(f"pooled over intervals longer than 5 s ({len(big)}): static s {p2['scale']:.4f}")
    evaluate_all(out, rows, "12/10 attempts only")
    return out_all, out, rows


if __name__ == "__main__":
    main(sys.argv[1])
