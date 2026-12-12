"""Held-out check on attempts recorded after the v0.1.3 defaults were chosen (2026-12-11 session).
Same-attempt and cross-attempt error on the post-completion intervals for the recorded transform,
the acceleration estimate with the v0.1.3 prior, a fixed reference scale, and a prior centred on a
reference scale taken from an earlier day.  Prints tables only."""
import sys
import numpy as np
from calibx import *
import exp1, exp2, exp3

REFERENCE = 1.072   # reference scale of the 2026-12-10 post-completion intervals (section 3.1)


def main(dirpath):
    out = exp1.run(exp3.load(dirpath), verbose=True)
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    print("intervals (s):", [round(r["interval"][1] - r["interval"][0], 2) for r in rows])
    for k, r in enumerate(rows):
        S = exp2.after_samples(r["att"], r["interval"], r["st1"]["dp"], accel={})
        a = exp2.free_fit(S, False)
        print(f"i{k+1}: reference scale on the interval {a['scale']:.4f} (hac {a['hac']*100:.2f}%) offpivot {exp2.off_pivot(S)*100:.1f} cm")
    pooled = exp3.pooled_scale(rows)["scale"]
    print(f"pooled reference scale: {pooled:.4f}")
    for r in out:
        print(f"recorded applied scale {r['recorded']['scale']:.4f}  accel 5%: {r['accel_T']['5%']['scale']:.4f} (w {r['accel_T']['5%']['w']:.2f})"
              f"  accel none: {r['accel_T']['none']['scale']:.4f}")

    def ev(make, label):
        M = np.array([[exp1.evaluate(rj["att"], make(ri), rj["interval"])["rms"] * 1e3 for rj in rows] for ri in out])
        same = np.array([M[out.index(rj), j] for j, rj in enumerate(rows)])
        mask = np.ones_like(M, bool)
        for j, rj in enumerate(rows):
            mask[out.index(rj), j] = False
        print(f"{label:36s} same " + " ".join(f"{v:5.2f}" for v in same) + f" | mean {same.mean():5.2f} || cross mean {M[mask].mean():5.2f} max {M[mask].max():5.2f}")

    print("\n== RMS mm on post-completion intervals (grip refit on the interval)")
    ev(lambda r: r["recorded"], "recorded")
    ev(lambda r: r["accel_T"]["5%"], "accel, prior mean 1 sd 5%")
    ev(lambda r: r["accel_T"]["none"], "accel, no prior")
    ev(lambda r: exp1.final_static(r["att"], r["times"], r["st1"], REFERENCE), f"fixed scale {REFERENCE:.3f}")
    ev(lambda r: exp1.final_static(r["att"], r["times"], r["st1"], pooled), f"fixed scale {pooled:.4f} (pooled, same night)")
    for tau in (0.01, 0.02, 0.03):
        def make(r, tau=tau):
            st2 = r["accel"]
            w = tau ** 2 / (tau ** 2 + st2["se_used"] ** 2)
            return exp1.final_static(r["att"], r["times"], r["st1"], REFERENCE + w * (st2["s_hat"] - REFERENCE))
        ev(make, f"accel, prior mean {REFERENCE:.3f} sd {tau*100:.0f}%")
    print("oracle (static fit on the interval itself):")
    for r in rows:
        S = exp2.after_samples(r["att"], r["interval"], r["st1"]["dp"])
        a = exp2.free_fit(S, False)
        T = {"theta": a["theta"], "t": a["t"], "scale": a["scale"], "dp": r["st1"]["dp"]}
        print(f"  {exp1.evaluate(r['att'], T, r['interval'])['rms']*1e3:.2f}")


if __name__ == "__main__":
    main(sys.argv[1])
