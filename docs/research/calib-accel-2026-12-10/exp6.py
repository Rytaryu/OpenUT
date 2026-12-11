"""Do transforms of earlier days still fit the 12/10 post-completion intervals?"""
import sys, datetime
import numpy as np
from calibx import *
import exp1, exp2, exp3

def main(dirpath):
    out_all = exp1.run(exp3.load(dirpath), verbose=False)
    rows = [r for r in out_all if r["att"].started >= exp3.D10 and r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    print("source attempt (UTC)  offp cm | recorded transform: RMS mm on the five 12/10 intervals, mean (other attempts only) | same theta,t-solve at scale 1.072 | accel prior none")
    for r in out_all:
        if r["att"].started < exp3.NEW_MAP:
            continue
        ts = datetime.datetime.fromtimestamp(r["att"].started / 1000, datetime.UTC).strftime("%m-%d %H:%M")
        def ev(T):
            v = [exp1.evaluate(rj["att"], T, rj["interval"])["rms"] * 1e3 for rj in rows if rj is not r]
            return np.mean(v)
        Tk = exp1.final_static(r["att"], r["times"], r["st1"], 1.072)
        print(f"{ts} {r['att'].fit['off_pivot_rms_m']*100:5.1f} | {ev(r['recorded']):6.2f} | {ev(Tk):6.2f} | {ev(r['accel_T']['none']):6.2f} | theta {np.degrees(r['recorded']['theta']):.2f} t {np.round(r['recorded']['t'],3)}")
    # inverse-variance weighted history of the acceleration-term estimates (new map)
    print("\nhistory prior built from earlier attempts on the new map (inverse-variance weights with se_used), then applied to each 12/10 attempt")
    hist = [r for r in out_all if exp3.NEW_MAP <= r["att"].started < exp3.D10]
    for kind in ("static", "accel"):
        s = np.array([r[kind]["s_hat"] for r in hist]); se = np.array([r[kind]["se_used"] for r in hist])
        w = 1 / se ** 2
        m = float((w * s).sum() / w.sum()); sd = float(np.sqrt(1 / w.sum()))
        print(f"{kind}: prior mean {m:.4f} sd {sd*100:.2f}% from {len(hist)} attempts (s_hat {np.round(s,3)}, se {np.round(se*100,1)})")
        same, cross = [], []
        out10 = [r for r in out_all if r["att"].started >= exp3.D10]
        for r in out10:
            tau = float(np.hypot(sd, 0.01))
            w_ = tau ** 2 / (tau ** 2 + r[kind]["se_used"] ** 2)
            s_post = m + w_ * (r[kind]["s_hat"] - m)
            T = exp1.final_static(r["att"], r["times"], r["st1"], s_post)
            r["hist_T"] = T
        same = [exp1.evaluate(r["att"], r["hist_T"], r["interval"])["rms"] * 1e3 for r in rows]
        cross = [exp1.evaluate(rj["att"], ri["hist_T"], rj["interval"])["rms"] * 1e3 for ri in out10 for rj in rows if ri is not rj]
        print(f"   scales {[round(r['hist_T']['scale'],4) for r in out10]} same " + " ".join(f"{v:6.2f}" for v in same) + f" | mean {np.mean(same):.2f} || cross {np.mean(cross):.2f}")

if __name__ == "__main__":
    main(sys.argv[1])
