"""Sensitivity of the acceleration-term estimate: window/order of the acceleration,
position offset, per-axis coefficients, beta in stage 1, time-split stability."""
import sys, glob, json
import numpy as np
from calibx import *
import exp1, exp2, exp3


def s_acc(att, times, st1, accel, dp=None, beta=True):
    S = samples(att, times, st1["dp"] if dp is None else dp, accel=accel)
    pf, sol = exp1.scale_fit(S, st1["theta"], beta)
    return sol


def main(dirpath):
    paths = exp3.load(dirpath)
    out_all = exp1.run(paths, verbose=False)
    new_map = [r for r in out_all if r["att"].started >= exp3.NEW_MAP]  # from 12/7 13:39 UTC
    ref = {True: 1.072}
    print("== acceleration window (half width s, polynomial order): accel s_hat per attempt (new map, 10 attempts); last columns: mean, sd of low-motion (off-pivot < 5 cm)")
    for half, order in [(0.10, 2), (0.10, 3), (0.15, 2), (0.15, 3), (0.20, 2), (0.20, 3), (0.25, 3), (0.30, 3)]:
        vals, betas, low = [], [], []
        for r in new_map:
            sol = s_acc(r["att"], r["times"], r["st1"], {"half": half, "order": order})
            vals.append(sol["scale"]); betas.append(sol["beta"] * 1e3)
            if r["att"].fit["off_pivot_rms_m"] < 0.05:
                low.append(sol["scale"])
        print(f"half {half:.2f} order {order}: " + " ".join(f"{v:.3f}" for v in vals)
              + f" | low-motion mean {np.mean(low):.4f} sd {np.std(low, ddof=1)*100:.2f}% | beta " + " ".join(f"{b:.1f}" for b in betas))
    low = [r["static"]["s_hat"] for r in new_map if r["att"].fit["off_pivot_rms_m"] < 0.05]
    high = [r["static"]["s_hat"] for r in new_map if r["att"].fit["off_pivot_rms_m"] >= 0.05]
    print(f"static: low-motion mean {np.mean(low):.4f} sd {np.std(low, ddof=1)*100:.2f}% ; high-motion (>= 5 cm) mean {np.mean(high):.4f} sd {np.std(high, ddof=1)*100:.2f}% n {len(high)}")

    print("\n== sensitivity to the position offset (s_hat change per +1 ms), static vs accel")
    for r in new_map:
        st1 = r["st1"]
        a = [s_acc(r["att"], r["times"], st1, {}, dp=st1["dp"] + d, beta=False)["scale"] for d in (-2, 2)]
        b = [s_acc(r["att"], r["times"], st1, {}, dp=st1["dp"] + d, beta=True)["scale"] for d in (-2, 2)]
        print(f"offp {r['att'].fit['off_pivot_rms_m']*100:5.1f} cm: static {(a[1]-a[0])/4*100:+.2f} %/ms  accel {(b[1]-b[0])/4*100:+.2f} %/ms")

    print("\n== first half / second half of the window (s_hat), static vs accel; and |difference|")
    ds, da = [], []
    for r in new_map:
        t = r["times"]; mid = t[len(t) // 2]
        res = []
        for beta in (False, True):
            hv = []
            for sel in (t[t < mid], t[t >= mid]):
                S = samples(r["att"], sel, r["st1"]["dp"], accel={})
                hv.append(exp1.scale_fit(S, r["st1"]["theta"], beta)[1]["scale"])
            res.append(hv)
        ds.append(abs(res[0][0] - res[0][1])); da.append(abs(res[1][0] - res[1][1]))
        print(f"offp {r['att'].fit['off_pivot_rms_m']*100:5.1f}: static {res[0][0]:.3f}/{res[0][1]:.3f}  accel {res[1][0]:.3f}/{res[1][1]:.3f}")
    print(f"mean |half difference|: static {np.mean(ds)*100:.2f}%  accel {np.mean(da)*100:.2f}%")

    print("\n== separate coefficients for horizontal and vertical acceleration (beta_h, beta_v in 1e-3 s^2) and s_hat")
    for r in new_map:
        S = samples(r["att"], r["times"], r["st1"]["dp"], accel={})
        A, targets, ptm, pcm = design(S, True, 1.0, False)
        n = len(S["t"])
        ah = S["a"].copy(); ah[:, 1] = 0
        av = S["a"].copy(); av[:, [0, 2]] = 0
        A2 = np.hstack([A, ah.reshape(3 * n, 1), av.reshape(3 * n, 1)])
        ridge = np.zeros((3, A2.shape[1])); ridge[[0, 1, 2], [3, 4, 5]] = np.sqrt(RIDGE)
        Af = np.vstack([A2, ridge])
        th = r["st1"]["theta"]
        y = np.concatenate([targets[0] + np.cos(th) * targets[1] + np.sin(th) * targets[2], np.zeros(3)])
        x, *_ = np.linalg.lstsq(Af, y, rcond=None)
        print(f"offp {r['att'].fit['off_pivot_rms_m']*100:5.1f}: s {x[6]:.4f}  beta_h {x[7]*1e3:5.2f}  beta_v {x[8]*1e3:5.2f}   (single beta: s {r['accel']['s_hat']:.4f} beta {r['accel']['beta']*1e3:.2f})")

    # beta also in stage 1 (offset and theta estimated with the acceleration term)
    print("\n== stage 1 with the acceleration term as well (12/10 attempts): offset, theta, final error")
    out = [r for r in out_all if r["att"].started >= exp3.D10]
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])
    for r in out:
        att, times = r["att"], r["times"]
        best = None
        center = att.diag["pair"]["offset_ms"]
        for d in range(center - 6, center + 7):
            S = samples(att, times, d, accel={})
            pf = PosFit(S, scale_free=False, fixed_scale=1.0, beta=True)
            sol = pf.solution(best_angle(pf.cost))
            if best is None or sol["rms"] < best[1]:
                best = (d, sol["rms"])
        dp = best[0]
        pf, of, th = theta_fit(samples(att, times, dp, accel={}), samples(att, times, r["st1"]["do"]),
                               scale_free=False, fixed_scale=1.0, beta=True)
        st1b = {"dp": dp, "theta": th, "do": r["st1"]["do"]}
        st2 = exp1.stage2(att, times, st1b, True)
        r["accel_T_b"] = {}
        for label, tau in exp1.TAUS:
            s_post, w = exp1.shrink(st2["s_hat"], st2["se_used"], tau)
            r["accel_T_b"][label] = exp1.final_static(att, times, st1b, s_post)
        print(f"offp {att.fit['off_pivot_rms_m']*100:5.1f}: offset {r['st1']['dp']} -> {dp} ms, theta {np.degrees(r['st1']['theta']):.2f} -> {np.degrees(th):.2f} deg,"
              f" s_hat {r['accel']['s_hat']:.4f} -> {st2['s_hat']:.4f}")
    for label, _ in exp1.TAUS:
        same = [exp1.evaluate(r["att"], r["accel_T_b"][label], r["interval"])["rms"] * 1e3 for r in rows]
        cross = [exp1.evaluate(rj["att"], ri["accel_T_b"][label], rj["interval"])["rms"] * 1e3
                 for ri in out for rj in rows if ri is not rj]
        print(f"accel in both stages, prior {label:4s}: same " + " ".join(f"{v:6.2f}" for v in same)
              + f" | mean {np.mean(same):.2f} || cross mean {np.mean(cross):.2f}")

    # which part of the error is the scale: evaluate reference-scale transforms
    print("\n== if the scale were known (1.072) and only theta, t came from stage 1: same / cross")
    for r in out:
        r["known_T"] = exp1.final_static(r["att"], r["times"], r["st1"], 1.072)
    same = [exp1.evaluate(r["att"], r["known_T"], r["interval"])["rms"] * 1e3 for r in rows]
    cross = [exp1.evaluate(rj["att"], ri["known_T"], rj["interval"])["rms"] * 1e3 for ri in out for rj in rows if ri is not rj]
    print("same " + " ".join(f"{v:6.2f}" for v in same) + f" | mean {np.mean(same):.2f} || cross mean {np.mean(cross):.2f}")
    print("oracle (fit on the interval): " + " ".join(
        f"{exp1.evaluate(r['att'], (lambda a: {'theta': a['theta'], 't': a['t'], 'scale': a['scale'], 'dp': r['st1']['dp']})(exp2.free_fit(exp2.after_samples(r['att'], r['interval'], r['st1']['dp']), False)), r['interval'])['rms']*1e3:6.2f}"
        for r in rows))


if __name__ == "__main__":
    main(sys.argv[1])
