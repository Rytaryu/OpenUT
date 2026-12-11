"""Staged scale estimation with and without an acceleration term, and evaluation on
the recorded post-completion interval.  Usage: python3 -I exp1.py a1.json ... a6.json"""
import sys
import itertools
import numpy as np
from calibx import *

K_INFL, FLOOR, HAC_LAG, JK = 1.25, 0.01, 10, 6


def stage1(att, times, span=4):
    """Scale 1: position offset, orientation offset, theta, t, e."""
    center = att.diag["pair"]["offset_ms"]
    best = None
    for d in range(center - span, center + span + 1):
        pf = PosFit(samples(att, times, d), scale_free=False, fixed_scale=1.0)
        sol = pf.solution(best_angle(pf.cost))
        if best is None or sol["rms"] < best[1]:
            best = (d, sol["rms"])
    dp = best[0]
    bo = None
    for d in range(dp - 15, dp + 16):
        of = OriFit(samples(att, times, d))
        c = of.cost(best_angle(of.cost))
        if bo is None or c < bo[1]:
            bo = (d, c)
    do = bo[0]
    pf, of, th = theta_fit(samples(att, times, dp), samples(att, times, do), scale_free=False, fixed_scale=1.0)
    sol = pf.solution(th)
    sol.update(dp=dp, do=do)
    return sol


def hac_se(pf, sol, lag=HAC_LAG):
    row = pf.scale_cov_row()[: 3 * pf.n].reshape(pf.n, 3)
    u = (row * sol["resid"]).sum(1)
    var = float(u @ u)
    for l in range(1, min(lag, len(u) - 1) + 1):
        var += 2 * (1 - l / (lag + 1)) * float(u[:-l] @ u[l:])
    return np.sqrt(max(var, 0.0))


def scale_fit(S, theta, beta, **kw):
    pf = PosFit(S, scale_free=True, beta=beta, **kw)
    sol = pf.solution(theta)
    return pf, sol


def jackknife(S, theta, beta, blocks=JK):
    n = len(S["t"])
    edges = np.linspace(0, n, blocks + 1).round().astype(int)
    vals = []
    for b in range(blocks):
        keep = np.ones(n, bool)
        keep[edges[b]:edges[b + 1]] = False
        Sb = {k: v[keep] for k, v in S.items()}
        vals.append(scale_fit(Sb, theta, beta)[1]["scale"])
    vals = np.array(vals)
    return float(np.sqrt((blocks - 1) / blocks * ((vals - vals.mean()) ** 2).sum()))


def shrink(s_hat, se_used, tau):
    if tau is None:
        return s_hat, 1.0
    w = tau ** 2 / (tau ** 2 + se_used ** 2)
    return 1 + w * (s_hat - 1), w


def stage2(att, times, st1, beta, accel=None):
    S = samples(att, times, st1["dp"], accel=accel or {})
    pf, sol = scale_fit(S, st1["theta"], beta)
    jk = jackknife(S, st1["theta"], beta)
    hac = hac_se(pf, sol)
    se_used = float(np.hypot(K_INFL * max(jk, hac), FLOOR))
    return {"S": S, "s_hat": sol["scale"], "beta": sol["beta"], "jk": jk, "hac": hac,
            "se_used": se_used, "rms": sol["rms"], "e": sol["e"], "n": pf.n}


def final_static(att, times, st1, scale):
    """Static model at a fixed scale with theta and the offset of stage 1."""
    S = samples(att, times, st1["dp"])
    pf = PosFit(S, scale_free=False, fixed_scale=scale)
    sol = pf.solution(st1["theta"])
    return {"theta": st1["theta"], "t": sol["t"], "scale": scale, "dp": st1["dp"], "e": sol["e"],
            "rms": sol["rms"]}


# ---------- evaluation on the post-completion record ----------

def after_pairs(att, T):
    tr, co = att.after
    times = co.t
    okc, pc, _ = co.at(times)
    okt, pt, qt = tr.at(times - T["dp"] * 1e-3)
    ok = okc & okt
    R = ry(T["theta"])
    phat = T["scale"] * pt[ok] @ R.T + T["t"]
    Rt = np.einsum("ij,njk->nik", R, q2m(qt[ok]))
    return times[ok], pc[ok], phat, Rt


def fit_grip(pc, phat, Rt):
    return np.einsum("nji,nj->ni", Rt, pc - phat).mean(0)


def overlap_interval(att, T):
    """Product rule: stop where the gap exceeds 60 mm for 0.5 s (grip from the first 3 s)."""
    t, pc, phat, Rt = after_pairs(att, T)
    g0 = fit_grip(pc[t <= t[0] + 3.0], phat[t <= t[0] + 3.0], Rt[t <= t[0] + 3.0])
    err = np.linalg.norm(pc - phat - np.einsum("nij,j->ni", Rt, g0), axis=1)
    end = t[-1] + 1e-9
    since = None
    for i in range(len(t)):
        if i and t[i] - t[i - 1] > GAP:
            since = None
        if err[i] > 0.060:
            since = t[i] if since is None else since
            if t[i] - since >= 0.5:
                end = since
                break
        else:
            since = None
    return t[0], end


def evaluate(att, T, interval, grip=None):
    t, pc, phat, Rt = after_pairs(att, T)
    m = (t >= interval[0]) & (t < interval[1])
    pc, phat, Rt = pc[m], phat[m], Rt[m]
    g = fit_grip(pc, phat, Rt) if grip is None else grip
    err = np.linalg.norm(pc - phat - np.einsum("nij,j->ni", Rt, g), axis=1)
    return {"rms": float(np.sqrt((err ** 2).mean())), "median": float(np.median(err)),
            "p95": float(np.quantile(err, 0.95)), "n": int(m.sum())}


def recorded_transform(att):
    f = att.fit["fit"]
    c = f["calibration"]
    return {"theta": c["yaw_rad"], "t": np.array([c["translation"][k] for k in "xyz"]),
            "scale": c["scale"], "dp": att.fit["refinement"]["position_offset_ms"],
            "e": np.array([f["lever_arm_m"][k] for k in "xyz"]) * c["scale"]}


TAUS = [("3%", 0.03), ("5%", 0.05), ("10%", 0.10), ("none", None)]


def run(paths, accel=None, verbose=True):
    atts = [Attempt(p) for p in paths]
    out = []
    for att in atts:
        times = att.fit_times()
        st1 = stage1(att, times)
        row = {"att": att, "st1": st1, "times": times}
        for name, beta in (("static", False), ("accel", True)):
            st2 = stage2(att, times, st1, beta, accel)
            row[name] = st2
            row[name + "_T"] = {}
            for label, tau in TAUS:
                s_post, w = shrink(st2["s_hat"], st2["se_used"], tau)
                T = final_static(att, times, st1, s_post)
                T["w"] = w
                row[name + "_T"][label] = T
        row["one"] = final_static(att, times, st1, 1.0)
        row["recorded"] = recorded_transform(att)
        out.append(row)
    if verbose:
        print("attempt  n  dp1 do1 theta1 | static: s_hat jk hac se_used rms | accel: s_hat beta(1e-3 s^2) jk hac se_used rms | rec s_hat")
        for i, r in enumerate(out, 1):
            a, b, st1 = r["static"], r["accel"], r["st1"]
            print(f"a{i} {a['n']:4d} {st1['dp']:3d} {st1['do']:3d} {np.degrees(st1['theta']):6.3f} | "
                  f"{a['s_hat']:.4f} {a['jk']*100:5.2f} {a['hac']*100:5.2f} {a['se_used']*100:5.2f} {a['rms']*1e3:5.2f} | "
                  f"{b['s_hat']:.4f} {b['beta']*1e3:6.3f} {b['jk']*100:5.2f} {b['hac']*100:5.2f} {b['se_used']*100:5.2f} {b['rms']*1e3:5.2f} | "
                  f"{r['att'].fit['estimated_scale']:.4f}")
    return out


def table(out, grip_mode="refit", verbose=True):
    """Post-completion error of each method on the same attempt's own record."""
    methods = [("recorded", lambda r: r["recorded"]), ("scale 1", lambda r: r["one"])]
    for kind in ("static", "accel"):
        for label, _ in TAUS:
            methods.append((f"{kind} {label}", lambda r, k=kind, l=label: r[k + "_T"][l]))
    res = {}
    rows = [r for r in out if r["att"].after]
    for r in rows:
        r["interval"] = overlap_interval(r["att"], r["recorded"])
    for name, get in methods:
        vals = []
        for r in rows:
            T = get(r)
            grip = None if grip_mode == "refit" else T["e"]
            vals.append(evaluate(r["att"], T, r["interval"], grip))
        res[name] = vals
    if verbose:
        print(f"\npost-completion error on the same attempt (grip: {grip_mode}); RMS mm per attempt, mean; median mm mean")
        print("intervals s:", [round(r["interval"][1] - r["interval"][0], 2) for r in rows],
              "n:", [v["n"] for v in res["recorded"]])
        for name, vals in res.items():
            sc = [get_scale(out, name, r) for r in rows]
            print(f"{name:12s} " + " ".join(f"{v['rms']*1e3:6.2f}" for v in vals)
                  + f" | mean {np.mean([v['rms'] for v in vals])*1e3:6.2f} | med-mean {np.mean([v['median'] for v in vals])*1e3:6.2f}"
                  + " | s " + " ".join(f"{s:.4f}" for s in sc))
    return res


def get_scale(out, name, r):
    if name == "recorded":
        return r["recorded"]["scale"]
    if name == "scale 1":
        return 1.0
    kind, label = name.split()
    return r[kind + "_T"][label]["scale"]


if __name__ == "__main__":
    out = run(sys.argv[1:])
    table(out, "refit")
    table(out, "calibration")
