"""Final solve with or without the acceleration term (12/10 session)."""
import sys
import numpy as np
from calibx import *
import exp1, exp2, exp3


def final_beta(att, times, st1, scale):
    S = samples(att, times, st1["dp"], accel={})
    pf = PosFit(S, scale_free=False, fixed_scale=scale, beta=True)
    sol = pf.solution(st1["theta"])
    return {"theta": st1["theta"], "t": sol["t"], "scale": scale, "dp": st1["dp"], "e": sol["e"], "beta": sol["beta"]}


def stage1_beta(att, times, st1):
    best = None
    center = att.diag["pair"]["offset_ms"]
    for d in range(center - 6, center + 7):
        pf = PosFit(samples(att, times, d, accel={}), scale_free=False, fixed_scale=1.0, beta=True)
        sol = pf.solution(best_angle(pf.cost))
        if best is None or sol["rms"] < best[1]:
            best = (d, sol["rms"])
    dp = best[0]
    pf, of, th = theta_fit(samples(att, times, dp, accel={}), samples(att, times, st1["do"]),
                           scale_free=False, fixed_scale=1.0, beta=True)
    return {"dp": dp, "theta": th, "do": st1["do"]}


def main(dirpath):
    out_all = exp1.run(exp3.load(dirpath), verbose=False)
    out = [r for r in out_all if r["att"].started >= exp3.D10]
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    variants = {}
    for r in out:
        att, times, st1 = r["att"], r["times"], r["st1"]
        st1b = stage1_beta(att, times, st1)
        st2b = exp1.stage2(att, times, st1b, True)
        for label, tau in exp1.TAUS:
            s_a, _ = exp1.shrink(r["accel"]["s_hat"], r["accel"]["se_used"], tau)
            s_b, _ = exp1.shrink(st2b["s_hat"], st2b["se_used"], tau)
            variants.setdefault(("A: stage1 static, final static", label), {})[id(r)] = exp1.final_static(att, times, st1, s_a)
            variants.setdefault(("B: stage1 static, final with accel", label), {})[id(r)] = final_beta(att, times, st1, s_a)
            variants.setdefault(("C: stage1 with accel, final static", label), {})[id(r)] = exp1.final_static(att, times, st1b, s_b)
            variants.setdefault(("D: stage1 with accel, final with accel", label), {})[id(r)] = final_beta(att, times, st1b, s_b)
        for s_known in (1.072,):
            variants.setdefault(("K: known scale 1.072, final static", "-"), {})[id(r)] = exp1.final_static(att, times, st1, s_known)
            variants.setdefault(("K: known scale 1.072, final with accel", "-"), {})[id(r)] = final_beta(att, times, st1, s_known)
            variants.setdefault(("K: known scale, stage1+final with accel", "-"), {})[id(r)] = final_beta(att, times, st1b, s_known)
    print("variant / prior : same-attempt RMS mm (5) | mean || cross mean (20)   [grip refit]   || same mean with calibration grip")
    for (name, label), T in variants.items():
        same = [exp1.evaluate(r["att"], T[id(r)], r["interval"])["rms"] * 1e3 for r in rows]
        sameg = [exp1.evaluate(r["att"], T[id(r)], r["interval"], grip=T[id(r)]["e"])["rms"] * 1e3 for r in rows]
        cross = [exp1.evaluate(rj["att"], T[id(ri)], rj["interval"])["rms"] * 1e3 for ri in out for rj in rows if ri is not rj]
        print(f"{name:42s} {label:4s}: " + " ".join(f"{v:6.2f}" for v in same) + f" | {np.mean(same):6.2f} || {np.mean(cross):6.2f} || {np.mean(sameg):6.2f}")


if __name__ == "__main__":
    main(sys.argv[1])
