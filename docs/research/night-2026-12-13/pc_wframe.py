"""pose-compare CSV: which frame does SteamVR apply the angular velocity in? (pose-latency.md 3.4.5, #941)

For each row of the moved OpenUT device, the rotation SteamVR added between the no-prediction read (q0)
and the display-time read (qH) is turned into an angular velocity on the world side (rho_w) and on the
device side (rho_d), and both are compared with the real rotation rate from finite differences of q0.
usage: pc_wframe.py CSV [NAME_NUMBER]   (prints numbers only; no positions)"""
import sys, csv
import numpy as np


def qmul(a, b):
    w1, x1, y1, z1 = a.T; w2, x2, y2, z2 = b.T
    return np.stack([w1*w2-x1*x2-y1*y2-z1*z2, w1*x2+x1*w2+y1*z2-z1*y2,
                     w1*y2-x1*z2+y1*w2+z1*x2, w1*z2+x1*y2-y1*x2+z1*w2], 1)


def qconj(q):
    return q * np.array([1, -1, -1, -1])


def qlog(q):
    """rotation vector (axis * angle) of unit quaternions (w, x, y, z)"""
    q = q.copy()
    q[q[:, 0] < 0] *= -1
    v = q[:, 1:]
    n = np.linalg.norm(v, axis=1)
    ang = 2 * np.arctan2(n, q[:, 0])
    s = np.where(n > 1e-12, ang / np.maximum(n, 1e-12), 2.0)
    return v * s[:, None]


def qangle(a, b):
    return 2 * np.arccos(np.abs((a * b).sum(1)).clip(0, 1))


def slerp_grid(t, q, g):
    """q0 on a 1 ms grid (nlerp between neighbouring samples; samples are ~2 ms apart)"""
    i = np.searchsorted(t, g).clip(1, len(t) - 1)
    f = ((g - t[i - 1]) / (t[i] - t[i - 1])).clip(0, 1)[:, None]
    a, b = q[i - 1], q[i].copy()
    b[(a * b).sum(1) < 0] *= -1
    r = a * (1 - f) + b * f
    return r / np.linalg.norm(r, axis=1)[:, None]


def load(path):
    rows = {}
    with open(path) as f:
        for r in csv.DictReader(f):
            if r["driver"] != "openut":
                continue
            rows.setdefault(r["name_number"], []).append(r)
    return rows


def arrays(rs):
    t, h, q0, qh, w, valid = [], [], [], [], [], []
    for r in rs:
        if r["q0_w"] == "":
            continue
        t.append(float(r["t_us"]) * 1e-6)
        valid.append(r["valid"] == "1")
        q0.append([float(r[k]) for k in ("q0_w", "q0_x", "q0_y", "q0_z")])
        if r["h_ms"] != "" and r["qh_w"] != "":
            h.append(float(r["h_ms"]) * 1e-3)
            qh.append([float(r[k]) for k in ("qh_w", "qh_x", "qh_y", "qh_z")])
        else:
            h.append(np.nan); qh.append([np.nan] * 4)
        w.append([float(r[k] or 0) for k in ("w_x", "w_y", "w_z")])
    return np.array(t), np.array(h), np.array(q0), np.array(qh), np.array(w), np.array(valid)


def ry(psi):
    c, s = np.cos(psi), np.sin(psi)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


def analyse(rs, label):
    t, h, q0, qh, w, valid = arrays(rs)
    # 1 ms grid of the no-prediction orientation; drop 50 ms around invalid reads
    g = np.arange(t[0], t[-1], 1e-3)
    qg = slerp_grid(t[valid], q0[valid], g)
    bad = np.zeros(len(g), bool)
    for tb in t[~valid]:
        bad |= np.abs(g - tb) < 0.05

    def at(x):
        return np.clip(np.round((x - g[0]) / 1e-3).astype(int), 0, len(g) - 1)

    use = valid & np.isfinite(h) & (h > 0) & (h < 0.2) & (t - 0.008 > g[0]) & (t + 0.25 < g[-1])
    use &= ~bad[at(t)]
    tt, hh = t[use], h[use]
    wfd = qlog(qmul(qg[at(tt + 0.008)], qconj(qg[at(tt - 0.008)]))) / 0.016
    rho_w = qlog(qmul(qh[use], qconj(q0[use]))) / hh[:, None]
    rho_d = qlog(qmul(qconj(q0[use]), qh[use])) / hh[:, None]
    mag = np.linalg.norm(wfd, axis=1)
    sel = mag >= 2.0
    n = int(sel.sum())
    print(f"== {label}: rows with second read {int(use.sum())}, H median {np.median(hh)*1e3:.1f} ms, rows |w_fd|>=2 rad/s {n}")
    if n < 500:
        print("   not enough turning"); return None
    k = np.median(np.linalg.norm(rho_w[sel], axis=1) / mag[sel])
    den = (wfd[sel] ** 2).sum()
    e_a = np.sqrt(((rho_w[sel] - wfd[sel]) ** 2).sum() / den)
    best = (9e9, 0)
    for deg in range(360):
        e = np.sqrt(((rho_d[sel] @ ry(np.radians(deg)).T - wfd[sel]) ** 2).sum() / den)
        if e < best[0]:
            best = (e, deg)
    e_b, psi = best
    # reference: fit with a free rotation (not used for the verdict)
    print(f"   k {k:.3f}  E_A {e_a:.3f}  E_B {e_b:.3f} (psi {psi} deg)  E_B-E_A {e_b-e_a:+.3f}")
    # tilt of the device's axes against vertical, and spread of rotation axes (how well the two differ)
    truth = qg[at(tt + hh)]
    err = np.degrees(qangle(qh[use], truth))
    lag = np.degrees(qangle(q0[use], truth))
    for lo, hi in ((1, 3), (3, 6), (6, 99)):
        s = (mag >= lo) & (mag < hi)
        if s.sum() >= 100:
            print(f"   {lo}-{hi} rad/s n {int(s.sum()):5d}: display-time error rms {np.sqrt((err[s]**2).mean()):.2f} deg, "
                  f"no-prediction rms {np.sqrt((lag[s]**2).mean()):.2f} deg, r {np.sqrt((err[s]**2).mean())/np.sqrt((lag[s]**2).mean()):.2f}")
    # reported angular velocity (what the client gets back), against both forms
    rep = np.linalg.norm(w[use][sel], axis=1)
    print(f"   returned |w| / |w_fd| median {np.median(rep/mag[sel]):.3f}; time over 2 rad/s {n*np.median(np.diff(t)):.1f} s; "
          f"|w_fd| median {np.median(mag[sel]):.2f} max {mag.max():.2f} rad/s")
    # how far the device was tilted: angle between device y axis and world y
    yb = 1 - 2 * (q0[use][:, 1] ** 2 + q0[use][:, 3] ** 2)
    print(f"   tilt of device +y from vertical: mean {np.degrees(np.arccos(np.clip(yb,-1,1)))[sel].mean():.0f} deg over the used rows")
    if k < 0.3:
        verdict = "prediction does not use the angular velocity"
    elif e_a <= 0.35 and e_b - e_a >= 0.10 and 0.7 <= k <= 1.3:
        verdict = "WORLD frame"
    elif e_b <= 0.35 and e_a - e_b >= 0.10 and 0.7 <= k <= 1.3:
        verdict = "DEVICE frame"
    else:
        verdict = "undecided"
    print(f"   verdict: {verdict}")
    return dict(k=k, e_a=e_a, e_b=e_b, psi=psi, n=n)


if __name__ == "__main__":
    rows = load(sys.argv[1])
    names = sys.argv[2:] or sorted(rows)
    for nm in names:
        analyse(rows[nm], f"OpenUT-tracker-{nm}")
