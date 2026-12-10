"""Check the re-implementation against the values stored in each attempt record."""
import sys
import numpy as np
from calibx import *


def refine(att, times, scale_free=True, fixed_scale=1.0, center=None, span=4):
    center = att.diag["pair"]["offset_ms"] if center is None else center
    best = None
    for d in range(center - span, center + span + 1):
        S = samples(att, times, d)
        pf = PosFit(S, scale_free=scale_free, fixed_scale=fixed_scale)
        th = best_angle(pf.cost)
        sol = pf.solution(th)
        if best is None or sol["rms"] < best[1]:
            best = (d, sol["rms"])
    dp = best[0]
    Sp = samples(att, times, dp)
    bo = None
    for d in range(dp - 15, dp + 16):
        So = samples(att, times, d)
        of = OriFit(So)
        th = best_angle(of.cost)
        c = of.cost(th)
        if bo is None or c < bo[1]:
            bo = (d, c)
    do = bo[0]
    So = samples(att, times, do)
    pf, of, th = theta_fit(Sp, So, scale_free=scale_free, fixed_scale=fixed_scale)
    sol = pf.solution(th)
    sol.update(dp=dp, do=do, n=pf.n, th_pos=best_angle(pf.cost))
    return sol


if __name__ == "__main__":
    for path in sys.argv[1:]:
        att = Attempt(path)
        times = att.fit_times()
        free = refine(att, times, True)
        f, d = att.fit["fit"], att.fit
        w = d["scale_weight"]
        shr = refine(att, times, False, 1 + w * (free["scale"] - 1))
        print(f"{path}: n {free['n']} (rec {f['sample_count']})  free s {free['scale']:.5f} (rec {d['estimated_scale']:.5f})"
              f"  dp {free['dp']} do {free['do']}  rms {free['rms']*1e3:.2f}")
        print(f"    shrunk: s {shr['scale']:.5f} (rec {f['calibration']['scale']:.5f}) theta {np.degrees(shr['theta']):.3f}"
              f" (rec {np.degrees(f['calibration']['yaw_rad']):.3f}) dp {shr['dp']} (rec {d['refinement']['position_offset_ms']})"
              f" do {shr['do']} (rec {d['refinement']['orientation_offset_ms']}) rms {shr['rms']*1e3:.2f} (rec {f['position_rms_m']*1e3:.2f})"
              f" |t-t_rec| {np.linalg.norm(shr['t']-np.array([f['calibration']['translation'][k] for k in 'xyz']))*1e3:.2f} mm"
              f" lever {np.linalg.norm(shr['e'])/shr['scale']*1e3:.1f} (rec {f['lever_m']*1e3:.1f})")
