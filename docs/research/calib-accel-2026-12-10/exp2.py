"""Reference scale from the post-completion records, and cross-attempt evaluation."""
import sys
import numpy as np
from calibx import *
import exp1


def after_samples(att, interval, dp, accel=None):
    tr, co = att.after
    times = co.t[(co.t >= interval[0]) & (co.t < interval[1])]
    return samples(att, times, dp, tracker=tr, controller=co,
                   accel=None if accel is None else {"track": att.tracker_all, **accel})


def off_pivot(S):
    """RMS of tracker motion that a rotation about one point cannot explain (pt ~ Rt c + p0)."""
    n = len(S["t"])
    A = np.concatenate([S["Rt"], np.tile(np.eye(3), (n, 1, 1))], axis=2).reshape(3 * n, 6)
    b = S["pt"].reshape(3 * n)
    x, *_ = np.linalg.lstsq(A, b, rcond=None)
    r = (b - A @ x).reshape(n, 3)
    return float(np.sqrt((r ** 2).sum(1).mean()))


def free_fit(S, beta=False, theta=None):
    pf = PosFit(S, scale_free=True, beta=beta, ridge=RIDGE)
    th = best_angle(pf.cost) if theta is None else theta
    sol = pf.solution(th)
    sol["hac"] = exp1.hac_se(pf, sol)
    return sol


def main(paths):
    out = exp1.run(paths, verbose=False)
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    idx = {id(r): i + 1 for i, r in enumerate(out)}

    print("== scale fitted on each post-completion interval itself (theta free; offset = stage-1 offset)")
    print("att  dur n  offpivot_cm spread_cm | static s (hac%) theta rms | accel s (hac%) beta theta rms | theta1(calib)")
    for r in rows:
        att = r["att"]
        S = after_samples(att, r["interval"], r["st1"]["dp"], accel={})
        a = free_fit(S, False)
        b = free_fit(S, True)
        spread = np.sqrt(((S["pt"] - S["pt"].mean(0)) ** 2).sum(1).mean())
        print(f"a{idx[id(r)]} {r['interval'][1]-r['interval'][0]:5.2f} {len(S['t']):3d} {off_pivot(S)*100:6.2f} {spread*100:6.2f} | "
              f"{a['scale']:.4f} ({a['hac']*100:.2f}) {np.degrees(a['theta']):6.3f} {a['rms']*1e3:5.2f} | "
              f"{b['scale']:.4f} ({b['hac']*100:.2f}) {b['beta']*1e3:6.3f} {np.degrees(b['theta']):6.3f} {b['rms']*1e3:5.2f} | "
              f"{np.degrees(r['st1']['theta']):6.3f}")

    print("\n== off-pivot motion of the calibration windows (cm) and of the after intervals")
    for r in out:
        S = samples(r["att"], r["times"], r["st1"]["dp"])
        print(f"a{idx[id(r)]} calib offpivot {off_pivot(S)*100:5.2f} (rec {r['att'].fit['off_pivot_rms_m']*100:5.2f})")

    # cross evaluation: transform of attempt i on the after interval of attempt j (grip refit)
    methods = ["recorded", "scale 1"] + [f"{k} {l}" for k in ("static", "accel") for l, _ in exp1.TAUS]

    def get(r, name):
        if name == "recorded":
            return r["recorded"]
        if name == "scale 1":
            return r["one"]
        k, l = name.split()
        return r[k + "_T"][l]

    print("\n== cross evaluation (transform from attempt i, after-interval of attempt j != i), RMS mm, grip refit")
    print("method        mean-all  mean(i!=j)  median(i!=j)  max(i!=j) | same-attempt mean")
    cross = {}
    for name in methods:
        M = np.full((len(out), len(rows)), np.nan)
        for i, ri in enumerate(out):
            for j, rj in enumerate(rows):
                M[i, j] = exp1.evaluate(rj["att"], get(ri, name), rj["interval"])["rms"] * 1e3
        cross[name] = M
        same = np.array([M[out.index(rj), j] for j, rj in enumerate(rows)])
        mask = np.ones_like(M, bool)
        for j, rj in enumerate(rows):
            mask[out.index(rj), j] = False
        off = M[mask]
        print(f"{name:12s} {M.mean():8.2f} {off.mean():10.2f} {np.median(off):10.2f} {off.max():10.2f} | {same.mean():8.2f}")
    print("\nper-source-attempt mean over the 4 after intervals (rows a1..a6):")
    for name in ("recorded", "static 3%", "static none", "accel 3%", "accel 5%", "accel 10%", "accel none"):
        print(f"{name:12s} " + " ".join(f"{v:6.2f}" for v in cross[name].mean(1)))

    # oracle: best static transform for each after interval (fit on that interval)
    print("\n== oracle (static 7-parameter fit on the evaluated interval itself): RMS mm")
    for r in rows:
        S = after_samples(r["att"], r["interval"], r["st1"]["dp"])
        a = free_fit(S, False)
        T = {"theta": a["theta"], "t": a["t"], "scale": a["scale"], "dp": r["st1"]["dp"]}
        print(f"a{idx[id(r)]}: {exp1.evaluate(r['att'], T, r['interval'])['rms']*1e3:.2f}")
    return out, rows, cross


if __name__ == "__main__":
    main(sys.argv[1:])
