"""Which auxiliary regressor removes the low-motion bias of the scale?"""
import sys
import numpy as np
from calibx import *
import exp1, exp2, exp3


def fit_aux(S, theta, cols):
    """Scale with extra regressor columns (each an (n,3) array), lever ridge as usual."""
    A, targets, ptm, pcm = design(S, True, 1.0, False)
    n = len(S["t"])
    A2 = np.hstack([A] + [c.reshape(3 * n, 1) for c in cols])
    ridge = np.zeros((3, A2.shape[1])); ridge[[0, 1, 2], [3, 4, 5]] = np.sqrt(RIDGE)
    y = np.concatenate([targets[0] + np.cos(theta) * targets[1] + np.sin(theta) * targets[2], np.zeros(3)])
    x, *_ = np.linalg.lstsq(np.vstack([A2, ridge]), y, rcond=None)
    r = (y - np.vstack([A2, ridge]) @ x)[: 3 * n]
    return x[6], float(np.sqrt(r @ r / n)), x[7:]


def unit_cols(v):
    cols = []
    for i in range(3):
        for j in range(3):
            c = np.zeros_like(v); c[:, i] = v[:, j]; cols.append(c)
    return cols


def main(dirpath):
    out_all = exp1.run(exp3.load(dirpath), verbose=False)
    new_map = [r for r in out_all if r["att"].started >= exp3.NEW_MAP]
    out10 = [r for r in new_map if r["att"].started >= exp3.D10]
    rows = [r for r in out10 if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    models = {
        "none (static)": lambda S: [],
        "accel, 1 coeff": lambda S: [S["a"]],
        "velocity, 1 coeff": lambda S: [S["v"]],
        "accel + velocity, 1 coeff each": lambda S: [S["a"], S["v"]],
        "velocity, 3x3": lambda S: unit_cols(S["v"]),
        "accel, 3x3": lambda S: unit_cols(S["a"]),
        "speed^2 toward window mean... n/a": None,
    }
    print("model: low-motion mean (sd%) | high-motion mean (sd%) | residual mm mean | 12/10 error with no prior: same mean, cross mean")
    for name, f in models.items():
        if f is None:
            continue
        low, high, rms = [], [], []
        for r in new_map:
            S = samples(r["att"], r["times"], r["st1"]["dp"], accel={})
            s, e, _ = fit_aux(S, r["st1"]["theta"], f(S))
            r["aux_T"] = exp1.final_static(r["att"], r["times"], r["st1"], s)
            (low if r["att"].fit["off_pivot_rms_m"] < 0.05 else high).append(s); rms.append(e)
        same = [exp1.evaluate(r["att"], r["aux_T"], r["interval"])["rms"] * 1e3 for r in rows]
        cross = [exp1.evaluate(rj["att"], ri["aux_T"], rj["interval"])["rms"] * 1e3 for ri in out10 for rj in rows if ri is not rj]
        print(f"{name:32s}: {np.mean(low):.4f} ({np.std(low, ddof=1)*100:.2f}) | {np.mean(high):.4f} ({np.std(high, ddof=1)*100:.2f}) | {np.mean(rms)*1e3:5.2f} | {np.mean(same):6.2f} {np.mean(cross):6.2f}")


if __name__ == "__main__":
    main(sys.argv[1])
