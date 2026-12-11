"""Synthetic check on the recorded tracker trajectories: known scale, optional
acceleration-proportional error, coloured position noise, a small offset error."""
import sys, glob, json
import numpy as np
from calibx import *
import exp1, exp3


def rand_rot(rng, sigma):
    v = rng.normal(0, sigma, 3)
    ang = np.linalg.norm(v)
    if ang < 1e-12:
        return np.eye(3)
    k = v / ang
    K = np.array([[0, -k[2], k[1]], [k[2], 0, -k[0]], [-k[1], k[0], 0]])
    return np.eye(3) + np.sin(ang) * K + (1 - np.cos(ang)) * K @ K


def ar1(rng, t, sigma, tc):
    x = np.zeros((len(t), 3))
    x[0] = rng.normal(0, sigma, 3)
    for i in range(1, len(t)):
        rho = np.exp(-(t[i] - t[i - 1]) / tc)
        x[i] = rho * x[i - 1] + rng.normal(0, sigma * np.sqrt(1 - rho ** 2), 3)
    return x


def trial(rng, base, s0, beta0, noise_mm=4.0, tc=0.3):
    att, times, st1 = base["att"], base["times"], base["st1"]
    true_dp = st1["dp"] + rng.uniform(-2, 2)        # the estimator assumes st1['dp']
    St = samples(att, times, true_dp, accel={})      # truth at the true offset
    n = len(St["t"])
    theta0 = st1["theta"]
    R = ry(theta0)
    e0 = base["static"]["e"]
    t0 = np.array([0.3, 1.0, -0.2])  # arbitrary
    pc = s0 * (St["pt"] + beta0 * St["a"]) @ R.T + np.einsum("ij,njk,k->ni", R, St["Rt"], e0) + t0
    pc = pc + ar1(rng, St["t"], noise_mm * 1e-3, tc) + rng.normal(0, 0.8e-3, (n, 3))
    Q = base["Q"]
    Rc = np.einsum("ij,njk,kl->nil", R, St["Rt"], Q)
    Rc = np.einsum("nij,njk->nik", Rc, np.stack([rand_rot(rng, np.radians(0.2)) for _ in range(n)]))
    # what the estimator sees: tracker at the assumed offset
    Se = samples(att, St["t"], st1["dp"], accel={})
    keep = np.isin(St["t"], Se["t"])
    Se["pc"], Se["Rc"] = pc[keep], Rc[keep]
    pf1 = PosFit(Se, scale_free=False, fixed_scale=1.0)
    of = OriFit(Se)
    nn = pf1.n
    th = best_angle(lambda x: pf1.cost(x) / (nn * U_P ** 2) + W_O * of.cost(x) / U_O ** 2, guess=theta0)
    res = {}
    hand = St["pt"].mean(0)
    truth = lambda p: s0 * R @ p + t0
    for kind, beta in (("static", False), ("accel", True)):
        pf, sol = exp1.scale_fit(Se, th, beta)
        jk = exp1.jackknife(Se, th, beta)
        hac = exp1.hac_se(pf, sol)
        se = float(np.hypot(exp1.K_INFL * max(jk, hac), exp1.FLOOR))
        for label, tau in exp1.TAUS:
            s_post, _ = exp1.shrink(sol["scale"], se, tau)
            pf6 = PosFit(Se, scale_free=False, fixed_scale=s_post)
            f = pf6.solution(th)
            est = lambda p: s_post * ry(th) @ p + f["t"]
            below = hand - np.array([0, 1.0, 0])
            res[(kind, label)] = (s_post - s0, np.linalg.norm(est(hand) - truth(hand)),
                                  np.linalg.norm(est(below) - truth(below)))
    return res


def main(dirpath, reps):
    paths = exp3.load(dirpath)
    bases = exp1.run(paths, verbose=False)
    rng = np.random.default_rng(20261210)
    for b in bases:
        S = samples(b["att"], b["times"], b["st1"]["dp"])
        R = ry(b["st1"]["theta"])
        M = np.einsum("nji,jk,nkl->il", S["Rt"], R.T, S["Rc"]) / len(S["t"])
        U, _, Vt = np.linalg.svd(M)
        b["Q"] = U @ np.diag([1, 1, np.linalg.det(U @ Vt)]) @ Vt
    conds = [(s0, b0) for s0 in (0.95, 1.0, 1.07) for b0 in (0.0, 2.5e-3)]
    keys = [(k, l) for k in ("static", "accel") for l, _ in exp1.TAUS]
    allres = {c: {k: [] for k in keys} for c in conds}
    for c in conds:
        for b in bases:
            for _ in range(reps):
                r = trial(rng, b, *c)
                for k in keys:
                    allres[c][k].append(r[k])
    print(f"trajectories {len(bases)}, repetitions {reps}, trials per condition {len(bases)*reps}, total {len(bases)*reps*len(conds)}")
    print("scale RMSE % (bias %) | hand mm | 1 m below mm")
    for c in conds:
        print(f"-- true scale {c[0]:.2f}, acceleration coefficient {c[1]*1e3:.1f}e-3 s^2")
        for k in keys:
            a = np.array(allres[c][k])
            print(f"   {k[0]:6s} prior {k[1]:4s}: {np.sqrt((a[:,0]**2).mean())*100:5.2f} ({a[:,0].mean()*100:+5.2f}) | {a[:,1].mean()*1e3:5.1f} | {a[:,2].mean()*1e3:5.1f}")
    print("-- all conditions pooled")
    for k in keys:
        a = np.concatenate([np.array(allres[c][k]) for c in conds])
        print(f"   {k[0]:6s} prior {k[1]:4s}: {np.sqrt((a[:,0]**2).mean())*100:5.2f} | {a[:,1].mean()*1e3:5.1f} | {a[:,2].mean()*1e3:5.1f}")
    for b0 in (0.0, 2.5e-3):
        print(f"-- pooled over true scales, acceleration coefficient {b0*1e3:.1f}e-3")
        for k in keys:
            a = np.concatenate([np.array(allres[c][k]) for c in conds if c[1] == b0])
            print(f"   {k[0]:6s} prior {k[1]:4s}: {np.sqrt((a[:,0]**2).mean())*100:5.2f} | {a[:,1].mean()*1e3:5.1f} | {a[:,2].mean()*1e3:5.1f}")


if __name__ == "__main__":
    main(sys.argv[1], int(sys.argv[2]))
