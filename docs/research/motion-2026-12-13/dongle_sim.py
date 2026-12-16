"""Simulate what SteamVR shows for a tracker pose extrapolated by the velocity and angular velocity
OpenUT passes, using the decoded dongle record of a real night (npz from conv.py).

usage: dongle_sim.py [--yaw RAD] [--horizon SECONDS] NPZ... ; prints tables only.
All quantities are in the tracker's map frame.  Rotation columns: none (no extrapolation), body (the
reported rate read as a body-frame rate and integrated correctly), world (read as a map-frame rate),
negated, ideal (the finite-difference rate), sentAsLocal (the world-space vector OpenUT sends,
integrated in the frame of the sent orientation; yaw0 = no calibration yaw, yawC = --yaw)."""
import sys
import numpy as np
from scipy.signal import savgol_filter

DT = 0.008          # the tracker reports at 125 Hz
GAP = 0.02


def qmul(a, b):
    w1, x1, y1, z1 = a.T; w2, x2, y2, z2 = b.T
    return np.stack([w1*w2-x1*x2-y1*y2-z1*z2, w1*x2+x1*w2+y1*z2-z1*y2,
                     w1*y2-x1*z2+y1*w2+z1*x2, w1*z2+x1*y2-y1*x2+z1*w2], 1)


def qconj(q):
    return q * np.array([1.0, -1, -1, -1])


def qexp(rv):
    a = np.linalg.norm(rv, axis=1)
    s = np.where(a > 1e-9, np.sin(a / 2) / np.maximum(a, 1e-9), 0.5)
    return np.concatenate([np.cos(a / 2)[:, None], rv * s[:, None]], 1)


def qlog(q):
    q = q * np.sign(q[:, :1] + 1e-12)
    v = q[:, 1:]
    n = np.linalg.norm(v, axis=1)
    a = 2 * np.arctan2(n, q[:, 0])
    return v * (a / np.maximum(n, 1e-12))[:, None]


def qangle_deg(a, b):
    return np.degrees(2 * np.arccos(np.abs((a * b).sum(1)).clip(0, 1)))


def rotate(q, v):
    qv = np.concatenate([np.zeros((len(v), 1)), v], 1)
    return qmul(qmul(q, qv), qconj(q))[:, 1:]


def segments(a):
    t = a[:, 0] * 1e-6
    ok = a[:, 2] == 2
    brk = np.flatnonzero((np.diff(t) > GAP) | (np.diff(t) <= 0) | ~ok[1:] | ~ok[:-1]) + 1
    for s, e in zip(np.r_[0, brk], np.r_[brk, len(t)]):
        if e - s >= 250 and ok[s]:
            yield a[s:e]


class Acc:
    def __init__(self):
        self.rows = []

    def add(self, **kw):
        self.rows.append(kw)

    def cat(self, k):
        return np.concatenate([r[k] for r in self.rows])


def lag_xcorr(x, y, max_k=6):
    """lag k (samples) maximising corr(x[t], y[t+k]); positive: y is later than x."""
    best = None
    for k in range(-max_k, max_k + 1):
        if k >= 0:
            a, b = x[:len(x) - k], y[k:]
        else:
            a, b = x[-k:], y[:len(y) + k]
        c = float((a * b).sum() / np.sqrt((a * a).sum() * (b * b).sum() + 1e-30))
        if best is None or c > best[1]:
            best = (k, c)
    return best


YAW = 0.0


def main(paths, horizons=(0.024,)):
    acc = {h: Acc() for h in horizons}
    cons = Acc()
    total = 0.0
    for path in paths:
        z = np.load(path)
        for name in z.files:
            for seg in segments(z[name]):
                t = seg[:, 0] * 1e-6
                p, q, v, w = seg[:, 4:7], seg[:, 7:11], seg[:, 11:14], seg[:, 14:17]
                q = q / np.linalg.norm(q, axis=1)[:, None]
                # keep the quaternion sign continuous
                flip = np.cumprod(np.where((q[1:] * q[:-1]).sum(1) < 0, -1.0, 1.0))
                q[1:] *= flip[:, None]
                n = len(t)
                total += t[-1] - t[0]
                # reference: lightly smoothed position (7 samples = 56 ms, quadratic) and its derivative
                ps = savgol_filter(p, 7, 2, axis=0)
                vfd = savgol_filter(p, 7, 2, deriv=1, delta=DT, axis=0)
                afd = savgol_filter(p, 13, 2, deriv=2, delta=DT, axis=0)
                speed = np.linalg.norm(vfd, axis=1)
                # finite-difference body angular velocity over +-1 sample
                wb = np.zeros((n, 3))
                wb[1:-1] = qlog(qmul(qconj(q[:-2]), q[2:])) / (t[2:] - t[:-2])[:, None]
                wmag = np.linalg.norm(wb, axis=1)
                ww = rotate(q, wb)                      # the same in the map frame
                core = slice(8, n - 8)
                cons.add(v=v[core], vfd=vfd[core], w=w[core], wb=wb[core], ww=ww[core], speed=speed[core], wmag=wmag[core],
                         jp=np.linalg.norm(p - ps, axis=1)[core])
                for h in horizons:
                    th = t + h
                    m = (th < t[-8]) & (np.arange(n) >= 8)
                    idx = np.searchsorted(t, th).clip(1, n - 1)
                    f = ((th - t[idx - 1]) / (t[idx] - t[idx - 1])).clip(0, 1)[:, None]
                    truth_p = ps[idx - 1] * (1 - f) + ps[idx] * f
                    tq = q[idx - 1] * (1 - f) + q[idx] * f
                    tq /= np.linalg.norm(tq, axis=1)[:, None]
                    pred_b = p + v * h
                    q_body = qmul(q, qexp(w * h))
                    q_world = qmul(qexp(w * h), q)
                    q_neg = qmul(q, qexp(-w * h))
                    q_fd = qmul(q, qexp(wb * h))      # ideal: the true current rate
                    # what OpenUT sends: the world-space vector Ry(theta) R w. If SteamVR integrates the
                    # vector in the frame of the sent orientation, the shown orientation is q * exp(w' h).
                    wl = {}
                    for th_name, theta in (("0", 0.0), ("c", YAW)):
                        qy = np.broadcast_to(np.array([np.cos(theta / 2), 0, np.sin(theta / 2), 0]), q.shape)
                        wsent = rotate(qy, rotate(q, w))
                        wl[th_name] = qangle_deg(qmul(q, qexp(wsent * h)), tq)
                    tilt = qangle_deg(q, np.broadcast_to(np.array([1.0, 0, 0, 0]), q.shape))
                    along = lambda e: (e * vfd).sum(1) / np.maximum(speed, 1e-6)
                    dec = (afd * vfd).sum(1) / np.maximum(speed, 1e-6)
                    # jitter of what is shown: high-pass of the predicted stream
                    hp = lambda x: np.linalg.norm(x - savgol_filter(x, 7, 2, axis=0), axis=1)
                    acc[h].add(e_none=np.linalg.norm(p - truth_p, axis=1)[m], e_vel=np.linalg.norm(pred_b - truth_p, axis=1)[m],
                               al_none=along(p - truth_p)[m], al_vel=along(pred_b - truth_p)[m],
                               r_none=qangle_deg(q, tq)[m], r_body=qangle_deg(q_body, tq)[m], r_world=qangle_deg(q_world, tq)[m],
                               r_neg=qangle_deg(q_neg, tq)[m], r_fd=qangle_deg(q_fd, tq)[m], r_wl0=wl['0'][m], r_wlc=wl['c'][m], tilt=tilt[m],
                               speed=speed[m], wmag=wmag[m], dec=dec[m], j_none=hp(p)[m], j_vel=hp(pred_b)[m],
                               jr_none=qangle_deg(q, np.roll(q, 1, 0))[m], )
    print(f"tracking time used: {total / 3600:.2f} h")
    v, vfd, w, wb, ww = (cons.cat(k) for k in ("v", "vfd", "w", "wb", "ww"))
    speed, wmag = cons.cat("speed"), cons.cat("wmag")
    mv = (speed > 0.2) & (speed < 3)
    print("\n== reported velocity against the finite difference of the position (moving faster than 0.2 m/s)")
    for i, ax in enumerate("xyz"):
        sl = float((v[mv, i] * vfd[mv, i]).sum() / (vfd[mv, i] ** 2).sum())
        print(f"  {ax}: slope {sl:.3f} corr {np.corrcoef(v[mv, i], vfd[mv, i])[0, 1]:.4f}")
    mw = wmag > 1.0
    print("== reported angular velocity against the finite difference of the orientation (turning faster than 1 rad/s)")
    for label, ref in (("body frame", wb), ("map frame", ww)):
        out = []
        for i in range(3):
            sl = float((w[mw, i] * ref[mw, i]).sum() / (ref[mw, i] ** 2).sum())
            out.append(f"slope {sl:+.3f} corr {np.corrcoef(w[mw, i], ref[mw, i])[0, 1]:+.3f}")
        print(f"  {label}: " + " | ".join(out))
    print(f"  moving samples {mv.sum()}, turning samples {mw.sum()}")
    return acc, cons


def table(acc):
    for h, a in acc.items():
        g = {k: a.cat(k) for k in a.rows[0]}
        speed, wmag, dec = g["speed"], g["wmag"], g["dec"]
        rms = lambda x, s: np.sqrt((x[s] ** 2).mean())
        print(f"\n== horizon {h * 1e3:.0f} ms")
        print("  bin                          n      | position mm: none  velocity  (along median none/vel) | rotation deg: none  body   world  negated  ideal  sentAsLocal(yaw0) sentAsLocal(yawC) | jitter mm none/vel")
        bins = [("all (speed < 3 m/s)", speed < 3),
                ("still (<0.05 m/s, <0.3 rad/s)", (speed < 0.05) & (wmag < 0.3)),
                ("0.1-0.5 m/s", (speed >= 0.1) & (speed < 0.5)),
                ("0.5-1 m/s", (speed >= 0.5) & (speed < 1)),
                ("1-3 m/s", (speed >= 1) & (speed < 3)),
                ("turning 1-3 rad/s", (wmag >= 1) & (wmag < 3)),
                ("turning 3-6 rad/s", (wmag >= 3) & (wmag < 6)),
                ("turning >=6 rad/s", wmag >= 6),
                ("turning 1-6, raw tilt <30deg", (wmag >= 1) & (wmag < 6) & (g["tilt"] < 30)),
                ("turning 1-6, raw tilt 30-90", (wmag >= 1) & (wmag < 6) & (g["tilt"] >= 30) & (g["tilt"] < 90)),
                ("turning 1-6, raw tilt >=90", (wmag >= 1) & (wmag < 6) & (g["tilt"] >= 90)),
                ("decelerating < -3 m/s2", (dec < -3) & (speed > 0.1) & (speed < 3)),
                ("accelerating > 3 m/s2", (dec > 3) & (speed > 0.1) & (speed < 3))]
        for name, s in bins:
            if s.sum() < 100:
                print(f"  {name:28s} {s.sum():7d}"); continue
            print(f"  {name:28s} {s.sum():7d} | {rms(g['e_none'], s) * 1e3:6.1f} {rms(g['e_vel'], s) * 1e3:6.1f}   ({np.median(g['al_none'][s]) * 1e3:+6.1f} / {np.median(g['al_vel'][s]) * 1e3:+5.1f}) | "
                  f"{rms(g['r_none'], s):5.2f} {rms(g['r_body'], s):5.2f} {rms(g['r_world'], s):6.2f} {rms(g['r_neg'], s):6.2f} {rms(g['r_fd'], s):6.2f} {rms(g['r_wl0'], s):8.2f} {rms(g['r_wlc'], s):8.2f}  | {rms(g['j_none'], s) * 1e3:5.2f} / {rms(g['j_vel'], s) * 1e3:5.2f}")


if __name__ == "__main__":
    args = sys.argv[1:]
    horizons = (0.024,)
    while args and args[0].startswith("--"):
        if args[0] == "--yaw":
            YAW = float(args[1])
        elif args[0] == "--horizon":
            horizons = (float(args[1]),)
        else:
            sys.exit("unknown option " + args[0])
        args = args[2:]
    acc, cons = main(args, horizons)
    table(acc)
