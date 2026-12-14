"""12/12 session (first night on v0.1.3): post-completion error of the recorded transforms,
reference scale of each post-completion interval, and how the remaining error depends on
the motion (controller speed, tracker angular speed, apparent time lag).

usage: exp9.py <attempt folder> [<first start unix ms>]
Prints tables only.  findings-2026-12-12-night.md, chapters 3 and 4."""
import sys
import numpy as np
from calibx import *
import exp1, exp2, exp3


def angular_speed(Rt, t):
    """Angular speed (deg/s) of the tracker orientation between neighbouring pairs."""
    w = np.zeros(len(t))
    for i in range(1, len(t)):
        d = Rt[i - 1].T @ Rt[i]
        ang = np.arccos(np.clip((np.trace(d) - 1) / 2, -1, 1))
        dt = t[i] - t[i - 1]
        w[i] = np.degrees(ang) / dt if 0 < dt <= GAP else np.nan
    w[0] = w[1] if len(t) > 1 else np.nan
    return w


def velocity(t, p, half=0.05):
    """Central-difference velocity over +-half seconds."""
    v = np.full_like(p, np.nan)
    for i in range(len(t)):
        a = np.searchsorted(t, t[i] - half, side="left")
        b = np.searchsorted(t, t[i] + half, side="right") - 1
        if b > a and t[b] - t[a] >= half and np.max(np.diff(t[a:b + 1])) <= GAP:
            v[i] = (p[b] - p[a]) / (t[b] - t[a])
    return v


def residuals(att, T, interval):
    t, pc, phat, Rt = exp1.after_pairs(att, T)
    m = (t >= interval[0]) & (t < interval[1])
    t, pc, phat, Rt = t[m], pc[m], phat[m], Rt[m]
    g = exp1.fit_grip(pc, phat, Rt)
    r = pc - phat - np.einsum("nij,j->ni", Rt, g)
    return t, pc, r, Rt


def lag_ms(r, v):
    """Least-squares tau of r = tau * v (positive: the tracker is behind the controller)."""
    ok = np.isfinite(v).all(1)
    if ok.sum() < 20:
        return np.nan, np.nan, 0
    r, v = r[ok], v[ok]
    tau = float((r * v).sum() / (v * v).sum())
    ss = float(((r - r.mean(0)) ** 2).sum())
    r2 = 1 - float(((r - tau * v) ** 2).sum()) / float((r ** 2).sum())
    return tau * 1e3, r2, int(ok.sum())


def bins(name, x, err, edges):
    out = []
    for lo, hi in zip(edges[:-1], edges[1:]):
        m = (x >= lo) & (x < hi)
        out.append(f"{np.median(err[m]) * 1e3:5.1f}({m.sum():3d})" if m.sum() >= 5 else "   - (  0)")
    return f"{name}: " + " ".join(out)


def main(dirpath, first=0):
    paths = [p for p in exp3.load(dirpath)]
    atts = [Attempt(p) for p in paths]
    atts = [a for a in atts if a.started >= first and a.after]
    print("att  start(last 6)  scale  dp | interval s  n | rms  median  p95 mm | lag ms (R2) | lag on tracker speed |"
          " after-interval scale static (hac%)  accel (hac%)  offpivot cm")
    pooled = []
    for k, att in enumerate(atts, 1):
        T = exp1.recorded_transform(att)
        iv = exp1.overlap_interval(att, T)
        e = exp1.evaluate(att, T, iv)
        t, pc, r, Rt = residuals(att, T, iv)
        v = velocity(t, pc)
        tau, r2, n = lag_ms(r, v)
        # tracker-side velocity (transformed positions) gives the same lag if the model holds
        _, _, phat, _ = exp1.after_pairs(att, T)
        tt, pcc, ph, _ = exp1.after_pairs(att, T)
        m = (tt >= iv[0]) & (tt < iv[1])
        vt = velocity(tt[m], ph[m])
        tau_t, r2_t, _ = lag_ms(r, vt)
        try:
            S = exp2.after_samples(att, iv, T["dp"], accel={})
            a = exp2.free_fit(S, False)
            b = exp2.free_fit(S, True)
            ref = f"{a['scale']:.4f} ({a['hac'] * 100:.2f})  {b['scale']:.4f} ({b['hac'] * 100:.2f})  {exp2.off_pivot(S) * 100:5.1f}"
        except Exception as ex:  # too short an interval
            ref = f"- ({type(ex).__name__})"
        print(f"a{k} {str(att.started)[-6:]} {T['scale']:.4f} {T['dp']:3d} | {iv[1] - iv[0]:5.2f} {e['n']:4d} | "
              f"{e['rms'] * 1e3:5.1f} {e['median'] * 1e3:5.1f} {e['p95'] * 1e3:5.1f} | {tau:6.1f} ({r2:.2f}) | {tau_t:6.1f} ({r2_t:.2f}) | {ref}")
        err = np.linalg.norm(r, axis=1)
        speed = np.linalg.norm(v, axis=1)
        w = angular_speed(Rt, t)
        pooled.append((err, speed, w, r, v))
    if not pooled:
        return
    err = np.concatenate([p[0] for p in pooled])
    speed = np.concatenate([p[1] for p in pooled])
    w = np.concatenate([p[2] for p in pooled])
    r = np.concatenate([p[3] for p in pooled])
    v = np.concatenate([p[4] for p in pooled])
    print("\npooled over the attempts above: median error mm (samples)")
    print(bins("controller speed m/s  [0,0.1) [0.1,0.3) [0.3,0.6) [0.6,1.0) [1.0,inf)", speed, err,
               [0, 0.1, 0.3, 0.6, 1.0, np.inf]))
    print(bins("tracker angular speed deg/s  [0,30) [30,90) [90,180) [180,360) [360,inf)", w, err,
               [0, 30, 90, 180, 360, np.inf]))
    slow = (speed < 0.3)
    print(bins("angular speed, controller slower than 0.3 m/s", w[slow], err[slow], [0, 30, 90, 180, 360, np.inf]))
    tau, r2, n = lag_ms(r, v)
    print(f"pooled lag {tau:.1f} ms  R2 {r2:.2f}  n {n}")
    ok = np.isfinite(v).all(1)
    X, *_ = np.linalg.lstsq(v[ok], r[ok], rcond=None)
    print("pooled residual-velocity matrix (mm per m/s; rows residual xyz, columns velocity xyz):")
    print(np.round(X.T * 1e3, 1))
    res = r[ok] - v[ok] @ X
    print(f"rms before {np.sqrt((r[ok] ** 2).sum(1).mean()) * 1e3:.1f} mm, after removing the velocity term "
          f"{np.sqrt((res ** 2).sum(1).mean()) * 1e3:.1f} mm, after removing a single lag "
          f"{np.sqrt(((r[ok] - tau * 1e-3 * v[ok]) ** 2).sum(1).mean()) * 1e3:.1f} mm")


def methods(dirpath, first=0, reference=1.072):
    """Same-attempt error of other ways to set the scale, on the same intervals (recomputed)."""
    paths = [p for p in exp3.load(dirpath) if Attempt(p).started >= first]
    out = exp1.run(paths, verbose=False)
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = exp1.overlap_interval(r["att"], r["recorded"])

    def ev(make, label):
        v = np.array([exp1.evaluate(r["att"], make(r), r["interval"])["rms"] * 1e3 for r in rows])
        s = [make(r)["scale"] for r in rows]
        print(f"{label:34s} " + " ".join(f"{x:5.1f}" for x in v) + f" | mean {v.mean():5.1f} | scale " + " ".join(f"{x:.3f}" for x in s))

    print("\n== same-attempt RMS mm on the post-completion intervals (grip refit)")
    ev(lambda r: r["recorded"], "recorded (product)")
    ev(lambda r: r["static_T"]["3%"], "static, prior sd 3% (as 0.1.2)")
    ev(lambda r: r["accel_T"]["5%"], "accel, prior sd 5% (as 0.1.3)")
    ev(lambda r: r["accel_T"]["none"], "accel, no prior")
    ev(lambda r: r["one"], "scale 1")
    ev(lambda r: exp1.final_static(r["att"], r["times"], r["st1"], reference), f"fixed scale {reference:.3f}")
    for tau in (0.02,):
        def make(r, tau=tau):
            st2 = r["accel"]
            w = tau ** 2 / (tau ** 2 + st2["se_used"] ** 2)
            return exp1.final_static(r["att"], r["times"], r["st1"], reference + w * (st2["s_hat"] - reference))
        ev(make, f"accel, prior mean {reference:.3f} sd {tau * 100:.0f}%")
    orc = []
    for r in rows:
        S = exp2.after_samples(r["att"], r["interval"], r["st1"]["dp"])
        a = exp2.free_fit(S, False)
        T = {"theta": a["theta"], "t": a["t"], "scale": a["scale"], "dp": r["st1"]["dp"]}
        orc.append(exp1.evaluate(r["att"], T, r["interval"])["rms"] * 1e3)
    print(f"{'oracle (fit on the interval)':34s} " + " ".join(f"{x:5.1f}" for x in orc) + f" | mean {np.mean(orc):5.1f}")


if __name__ == "__main__":
    first = int(sys.argv[2]) if len(sys.argv) > 2 else 0
    main(sys.argv[1], first)
    methods(sys.argv[1], first)
