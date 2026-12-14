"""pose-compare CSV: prediction error and jitter of the SteamVR poses of each device.

For every device number given, compares the pose SteamVR predicted to the display time with the
smoothed no-prediction pose of the same device at that time.
usage: pc_pred.py CSV DEVICE..."""
import sys, csv
import numpy as np
from scipy.signal import savgol_filter


def load(path):
    dev = {}
    with open(path) as f:
        for row in csv.DictReader(f):
            d = int(row["device"])
            a = dev.setdefault(d, [])
            if row["h_ms"] == "" or row["p0_x"] == "" or row["ph_x"] == "":
                continue
            a.append([float(row["t_us"]) * 1e-6, float(row["h_ms"]) * 1e-3]
                     + [float(row[k]) for k in ("p0_x", "p0_y", "p0_z", "q0_w", "q0_x", "q0_y", "q0_z",
                                                "ph_x", "ph_y", "ph_z", "qh_w", "qh_x", "qh_y", "qh_z",
                                                "v_x", "v_y", "v_z", "w_x", "w_y", "w_z")]
                     + [float(row["result"] or 0)])
    return {d: np.array(a) for d, a in dev.items() if a}


def qmul(a, b):
    w1, x1, y1, z1 = a.T; w2, x2, y2, z2 = b.T
    return np.stack([w1*w2-x1*x2-y1*y2-z1*z2, w1*x2+x1*w2+y1*z2-z1*y2, w1*y2-x1*z2+y1*w2+z1*x2, w1*z2+x1*y2-y1*x2+z1*w2], 1)


def qconj(q):
    return q * np.array([1, -1, -1, -1])


def qangle(a, b):
    d = np.abs((a * b).sum(1)).clip(0, 1)
    return np.degrees(2 * np.arccos(d))


def interp_q(t, tq, q):
    # nlerp on a 500 Hz grid is fine
    i = np.searchsorted(tq, t).clip(1, len(tq) - 1)
    f = ((t - tq[i - 1]) / (tq[i] - tq[i - 1])).clip(0, 1)[:, None]
    q0, q1 = q[i - 1], q[i].copy()
    s = (q0 * q1).sum(1) < 0
    q1[s] *= -1
    r = q0 * (1 - f) + q1 * f
    return r / np.linalg.norm(r, axis=1)[:, None]


def analyse(a, label):
    t, h = a[:, 0], a[:, 1]
    p0, q0, ph, qh, v, w = a[:, 2:5], a[:, 5:9], a[:, 9:12], a[:, 12:16], a[:, 16:19], a[:, 19:22]
    ok = a[:, 22] == 200
    dt = np.median(np.diff(t))
    win = int(round(0.05 / dt)) | 1          # 50 ms window
    ps = savgol_filter(p0, win, 2, axis=0)   # smooth reference trajectory (non-causal)
    vs = savgol_filter(p0, win, 2, deriv=1, delta=dt, axis=0)
    acc = savgol_filter(p0, int(round(0.1 / dt)) | 1, 2, deriv=2, delta=dt, axis=0)
    speed = np.linalg.norm(vs, axis=1)
    k = int(round(0.016 / dt))
    wfd = np.full(len(t), np.nan)
    wfd[k:-k] = np.radians(qangle(q0[2 * k:], q0[:-2 * k])) / (2 * k * dt)
    # truth at display time: smoothed no-prediction pose at t+h
    th = t + h
    inside = th < t[-1] - 0.05
    truth = np.stack([np.interp(th, t, ps[:, i]) for i in range(3)], 1)
    ep = np.linalg.norm(ph - truth, axis=1)
    lag = np.linalg.norm(ps - truth, axis=1)                      # error if nothing were predicted
    eq = qangle(qh, interp_q(th, t, q0))
    lagq = qangle(q0, interp_q(th, t, q0))
    # signed along-track error: positive = ahead of the truth (overshoot)
    along = ((ph - truth) * vs).sum(1) / np.maximum(speed, 1e-6)
    # jitter: what remains after removing a 50 ms quadratic fit
    jp0 = np.linalg.norm(p0 - ps, axis=1)
    jph = np.linalg.norm(ph - savgol_filter(ph, win, 2, axis=0), axis=1)
    qs = interp_q(t, t, q0)
    m = ok & inside & np.isfinite(wfd)
    print(f"== {label}: h median {np.median(h)*1e3:.1f} ms, samples {m.sum()}, reported |v| nonzero {np.mean(np.linalg.norm(v,axis=1)>1e-6):.2f}, |w| nonzero {np.mean(np.linalg.norm(w,axis=1)>1e-6):.2f}")

    def row(name, sel):
        s = m & sel
        if s.sum() < 50:
            print(f"  {name:28s} n {s.sum():5d}"); return
        print(f"  {name:28s} n {s.sum():5d} | pos pred err rms {np.sqrt((ep[s]**2).mean())*1e3:5.1f} mm (no-pred lag {np.sqrt((lag[s]**2).mean())*1e3:5.1f}) along median {np.median(along[s])*1e3:+5.1f} | "
              f"rot pred err rms {np.sqrt((eq[s]**2).mean()):4.2f} deg (no-pred lag {np.sqrt((lagq[s]**2).mean()):4.2f}) | jitter p0 {np.sqrt((jp0[s]**2).mean())*1e3:4.2f} ph {np.sqrt((jph[s]**2).mean())*1e3:4.2f} mm")
    row("all", np.ones(len(t), bool))
    row("still (<0.05 m/s, <0.3 rad/s)", (speed < 0.05) & (wfd < 0.3))
    row("moving 0.1-0.5 m/s", (speed >= 0.1) & (speed < 0.5))
    row("moving >=0.5 m/s", speed >= 0.5)
    row("turning 1-3 rad/s", (wfd >= 1) & (wfd < 3))
    row("turning >=3 rad/s", wfd >= 3)
    amag = np.linalg.norm(acc, axis=1)
    dec = (acc * vs).sum(1) / np.maximum(speed, 1e-6)             # along-track acceleration
    row("decelerating (<-3 m/s2)", (dec < -3) & (speed > 0.1))
    row("accelerating (>3 m/s2)", (dec > 3) & (speed > 0.1))
    return dict(t=t, speed=speed, wfd=wfd)


if __name__ == "__main__":
    d = load(sys.argv[1])
    for dev in sys.argv[2:]:
        analyse(d[int(dev)], f"device {dev}")
