"""Synthetic figure-eight attempts with a known transform (calib-staged.md 10.8).

The motion follows calib-staged.md 4.2 (with a period of 2.2-3.2 s, see 10.9): a
figure-eight on a 55 cm sphere around the shoulder, the hand orientation following a
fraction f of the arm and a wrist wobble.  The truth is generated in SteamVR space (real
metres) and mapped into the tracker map with the true scale s0, so the arm length is
physical.  After the figure-eight the attempt has a post-completion interval in which
the user stands still, turns in place, walks and raises the hand while holding both
devices (walkthrough.md 4.3.7 9).

Random numbers come from numpy.random.RandomState (a frozen stream), so the same seed
gives the same attempts on any numpy version.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np

import calibref as cr

TRACKER_DT = 0.008          # tracker samples every 8 ms
CONTROLLER_DT = 0.0466      # controller samples every 46.6 ms
FIT_SECONDS = 8.4           # figure-eight samples used by the fit
LEAD_SECONDS = 2.5          # figure-eight before the fit samples start (the product
                            # needs 8 s of counted samples before it fits)
AFTER_SECONDS = 15.0


def rot_axis(axis, angle):
    axis = np.asarray(axis, float)
    angle = np.atleast_1d(angle)
    K = np.array([[0, -axis[2], axis[1]], [axis[2], 0, -axis[0]], [-axis[1], axis[0], 0]])
    s, c = np.sin(angle)[:, None, None], np.cos(angle)[:, None, None]
    return np.eye(3)[None] + s * K[None] + (1 - c) * (K @ K)[None]


def rand_rotation(rng):
    q = rng.normal(size=4)
    return cr.quat_to_matrix(q / np.linalg.norm(q))


def small_rotation(rng, sigma):
    v = rng.normal(0.0, sigma, 3)
    a = np.linalg.norm(v)
    if a < 1e-12:
        return np.eye(3)
    return rot_axis(v / a, a)[0]


def ar1(rng, t, sigma, tc):
    x = np.zeros((len(t), 3))
    if sigma <= 0:
        return x
    x[0] = rng.normal(0.0, sigma, 3)
    for i in range(1, len(t)):
        rho = np.exp(-(t[i] - t[i - 1]) / tc)
        x[i] = rho * x[i - 1] + rng.normal(0.0, sigma * np.sqrt(1 - rho ** 2), 3)
    return x


def min_jerk(u):
    u = np.clip(u, 0.0, 1.0)
    return u ** 3 * (10 - 15 * u + 6 * u ** 2)


def smooth_step_track(t, keys):
    """Piecewise minimum-jerk interpolation of (time, value) keys; values may be vectors."""
    keys = sorted(keys, key=lambda k: k[0])
    out = np.zeros((len(t),) + np.shape(keys[0][1]))
    out[:] = keys[0][1]
    for (t0, v0), (t1, v1) in zip(keys, keys[1:]):
        m = (t >= t0) & (t <= t1)
        s = min_jerk((t[m] - t0) / (t1 - t0))
        out[m] = np.asarray(v0) + np.multiply.outer(s, np.asarray(v1) - np.asarray(v0))
    out[t > keys[-1][0]] = keys[-1][1]
    return out


class Truth:
    def __init__(self, scale, theta, t):
        self.scale, self.theta, self.t = scale, theta, np.asarray(t, float)

    def to_map(self, p_real):
        return (p_real - self.t) @ cr.ry(self.theta) / self.scale

    def to_real(self, p_map):
        return self.scale * p_map @ cr.ry(self.theta).T + self.t


def make_attempt(rng, s0, accel_coef, motion="hand", wobble_deg=1.7, controller_periodic_mm=5.0,
                 controller_wander_mm=3.0, tracker_noise_mm=0.8):
    """One synthetic attempt.  Returns a dict with the samples, the truth and the after interval.

    motion: "hand" (hand orientation follows the arm, f = 1), "wide" (f = 0.5) or "body"
    (the hand keeps its orientation, f = 0: the attempts that moved the whole body).
    accel_coef: c [s^2]; the reported tracker map position is the truth minus c * a.
    """
    f = {"hand": 1.0, "wide": 0.5, "body": 0.0}[motion]
    theta0 = rng.uniform(-np.pi, np.pi)
    t0 = np.array([rng.uniform(-1.5, 1.5), rng.uniform(-0.3, 0.3), rng.uniform(-1.5, 1.5)])
    truth = Truth(s0, theta0, t0)
    body_yaw = rng.uniform(-np.pi, np.pi)
    shoulder = np.array([rng.uniform(-1.5, 1.5), 1.4 + rng.uniform(-0.2, 0.2), rng.uniform(-1.5, 1.5)])
    arm = 0.55
    width = 0.50 * rng.uniform(0.8, 1.2)
    height = 0.30 * rng.uniform(0.8, 1.2)
    period = rng.uniform(2.2, 3.2)
    tilt = np.radians(rng.uniform(0, 20))
    phase = rng.uniform(0, 2 * np.pi)
    mount = rand_rotation(rng)                         # tracker body in the hand frame
    lever = rng.normal(size=3)
    lever = 0.13 * lever / np.linalg.norm(lever)       # controller centre in the tracker frame
    Q = rand_rotation(rng)                             # controller orientation in the tracker frame
    delay = rng.uniform(-0.015, 0.015)                 # controller pose = truth at time - delay
    wob = [(rng.uniform(0.3, 1.5), rng.uniform(0, 2 * np.pi)) for _ in range(9)]

    fig_end = LEAD_SECONDS + FIT_SECONDS
    total = fig_end + AFTER_SECONDS
    w = 2 * np.pi / period
    wob_axes = np.eye(3)

    def pose(times):
        """Tracker position and orientation in SteamVR space at exact times."""
        td = np.atleast_1d(np.asarray(times, float))
        az = (width / 2 / arm) * np.sin(w * td + phase)
        el = -tilt + (height / 2 / arm) * np.sin(2 * (w * td + phase))
        # after the figure-eight: still, turn in place, walk, raise the hand, still
        ta = td - fig_end
        yaw_turn = smooth_step_track(ta, [(0, 0.0), (2.0, 0.0), (3.5, np.radians(60)), (5.0, 0.0)])
        walk = smooth_step_track(ta, [(0, 0.0), (5.0, 0.0), (7.5, 1.0), (10.0, 0.0)])
        raise_el = smooth_step_track(ta, [(0, 0.0), (10.0, 0.0), (11.5, np.radians(35)), (13.0, 0.0)])
        # blend the figure-eight into a hold over 0.8 s (continuous up to the acceleration)
        b = min_jerk(np.clip(ta / 0.8, 0.0, 1.0))
        az = (1 - b) * az + b * end_az
        el = (1 - b) * el + b * (end_el + raise_el)
        yaw = body_yaw + yaw_turn
        fwd = np.stack([np.sin(body_yaw) * walk, 0 * walk, np.cos(body_yaw) * walk], 1)
        sh = body_centre[None] + fwd + rot_axis([0, 1, 0], yaw_turn) @ (shoulder - body_centre)
        R_arm = rot_axis([0, 1, 0], yaw + az) @ rot_axis([1, 0, 0], -el)
        wrist = sh + arm * R_arm[:, :, 2]
        wobble = np.repeat(np.eye(3)[None], len(td), 0)
        for k in range(3):
            ang = sum(np.radians(wobble_deg) * np.sin(2 * np.pi * fq * td + ph)
                      for fq, ph in wob[3 * k:3 * k + 3])
            wobble = wobble @ rot_axis(wob_axes[k], ang)
        R_hand = rot_axis([0, 1, 0], yaw + f * az) @ rot_axis([1, 0, 0], -f * el) @ wobble
        return wrist + R_hand @ np.array([0.0, 0.0, 0.06]), R_hand @ mount

    end_az = (width / 2 / arm) * np.sin(w * fig_end + phase)
    end_el = -tilt + (height / 2 / arm) * np.sin(2 * (w * fig_end + phase))
    body_centre = shoulder + np.array([-0.18 * np.cos(body_yaw), 0, 0.18 * np.sin(body_yaw)])

    def map_position(times):
        return truth.to_map(pose(times)[0])

    def map_accel(times, h=1e-3):
        return (map_position(times + h) - 2 * map_position(times) + map_position(times - h)) / h ** 2

    # --- tracker map poses (125 Hz) with the acceleration-proportional error
    tt = np.arange(0.0, total, TRACKER_DT)
    p_true, R_tr = pose(tt)
    pt_map = truth.to_map(p_true) - accel_coef * map_accel(tt)
    pt_map = pt_map + rng.normal(0.0, tracker_noise_mm * 1e-3, pt_map.shape)
    Rt_map = np.einsum("ij,njk->nik", cr.ry(theta0).T, R_tr)
    track = cr.Track(tt, pt_map, cr.matrix_to_quat(Rt_map))

    # --- controller (SteamVR) poses, 46.6 ms; the pose is the truth at time - delay
    ct = np.arange(0.02, total, CONTROLLER_DT)
    pc_true, Rc_tr = pose(ct - delay)
    pc = pc_true + np.einsum("nij,j->ni", Rc_tr, lever)
    amp = rng.uniform(0, controller_periodic_mm * 1e-3, (2, 3))
    ph = rng.uniform(0, 2 * np.pi, (2, 3))
    pc = pc + amp[0] * np.sin(w * ct[:, None] + ph[0]) + amp[1] * np.sin(2 * w * ct[:, None] + ph[1])
    pc = pc + ar1(rng, ct, controller_wander_mm * 1e-3, 0.15) + rng.normal(0.0, 0.0008, pc.shape)
    Rc = np.einsum("nij,jk->nik", Rc_tr, Q)
    Rc = np.stack([r @ small_rotation(rng, np.radians(0.2)) for r in Rc])

    fit = (ct >= LEAD_SECONDS) & (ct < fig_end)
    aft = (ct >= fig_end) & (ct < total - 0.1)
    coarse = int(5 * np.round(delay * 1e3 / 5))
    att = cr.Attempt(ct[fit], pc[fit], Rc[fit], track.until(fig_end), coarse)
    hand_map = map_position(ct[fit] - delay).mean(0)
    in_fit = (tt >= LEAD_SECONDS) & (tt < fig_end)
    return {
        "attempt": att, "truth": truth, "hand_map": hand_map, "lever": lever, "map_accel": map_accel,
        "after": (ct[aft], pc[aft], Rc[aft], track), "delay": delay, "f": f,
        "off_pivot": off_pivot(pt_map[in_fit], Rt_map[in_fit]),
        "accel_rms": float(np.sqrt((map_accel(tt[in_fit]) ** 2).sum(1).mean() * s0 ** 2)),
        "raw": {"tracker_t": tt, "tracker_p": pt_map, "tracker_q": cr.matrix_to_quat(Rt_map),
                "controller_t": ct, "controller_p": pc, "controller_q": cr.matrix_to_quat(Rc),
                "fig_end": fig_end, "total": total},
        "params": {"scale": s0, "accel_coef": accel_coef, "motion": motion, "theta": theta0,
                   "translation": t0.tolist(), "delay_s": delay, "lever_m": lever.tolist()},
    }


def off_pivot(p, R):
    """off_pivot_rms_m of walkthrough 4.3.3 (8)."""
    pm, Rm = p - p.mean(0), R - R.mean(0)
    G = np.einsum("nji,njk->ik", Rm, Rm)
    g = np.einsum("nji,nj->i", Rm, pm)
    c = np.linalg.lstsq(G, g, rcond=None)[0]
    r = pm - np.einsum("nij,j->ni", Rm, c)
    return float(np.sqrt((r ** 2).sum(1).mean()))


def truth_errors(sample, T):
    """Distance between the estimated and true images of the hand and of 1 m below it [m]."""
    truth = sample["truth"]
    est = lambda p: T["scale"] * cr.ry(T["theta"]) @ p + T["t"]
    hand = sample["hand_map"]
    below = hand - np.array([0.0, 1.0, 0.0])
    return (np.linalg.norm(est(hand) - truth.to_real(hand[None])[0]),
            np.linalg.norm(est(below) - truth.to_real(below[None])[0]))


def overlap_rms(sample, T):
    """walkthrough.md 4.3.9 evaluation 1, 3, 4 on the whole after interval [m]."""
    ct, pc, Rc, track = sample["after"]
    ok, pt, Rt = track.at(ct - T["dp"] * 1e-3)
    R = cr.ry(T["theta"])
    phat = T["scale"] * pt[ok] @ R.T + T["t"]
    Rhat = np.einsum("ij,njk->nik", R, Rt[ok])
    diff = pc[ok] - phat
    A = Rhat.reshape(-1, 3)
    e = np.linalg.lstsq(A, diff.reshape(-1), rcond=None)[0]
    d = np.linalg.norm(diff - Rhat @ e, axis=1)
    return float(np.sqrt((d ** 2).mean()))


# ---------------------------------------------------------------- attempt records

TICK_DT = 0.035

CONFIG = {
    "fit": {
        "sample_hz": 30, "timeout": {"secs": 20, "nanos": 0}, "max_offset_ms": 150, "offset_step_ms": 5,
        "theta_orientation_weight": 3.0, "fine_offset_ms": 4, "orientation_offset_ms": 15,
        "scale_se_max": 0.015, "scale_jackknife_blocks": 6, "scale_prior_sd": 0.03,
        "scale_se_inflation": 1.25, "scale_se_floor": 0.01, "scale_hac_lag": 10,
        "min_correlation": 0.8, "max_sample_gap": {"secs": 0, "nanos": 50000000},
        "pair": {"speed_window": {"secs": 0, "nanos": 100000000}, "correlation_window": {"secs": 5, "nanos": 0},
                 "reevaluate_interval": {"secs": 0, "nanos": 250000000}, "switch_after": {"secs": 1, "nanos": 0},
                 "refine_window_ms": 25},
        "count": {"min_moving_speed_m_s": 0.1, "paired_base_m_s": 0.05, "paired_speed_fraction": 0.25,
                  "turn_window": {"secs": 2, "nanos": 0}, "min_turn_rad": 3.141592653589793,
                  "min_turn_second_std_m": 0.02, "required_duration": {"secs": 8, "nanos": 0},
                  "required_horizontal_std_m": 0.1, "required_second_std_m": 0.05,
                  "max_sample_interval": {"secs": 0, "nanos": 100000000},
                  "counting_hold": {"secs": 0, "nanos": 500000000}},
        "known_axis_group": "+x+y+z", "lever_regularization": 0.0025, "scale_observability_min_m": 0.01,
        "axis_position_unit_m": 0.01, "axis_orientation_unit_rad": 0.05235987755982989,
        "axis_residual_floor": 0.05, "yaw_tolerance_rad": 1e-08, "min_pivot_ratio": 1e-06,
        "max_position_rms_m": 0.02, "max_orientation_spread_rad": 0.05235987755982989,
        "min_axis_residual_ratio": 1.5, "min_scale": 0.9, "max_scale": 1.1, "fix_scale": False,
    },
    "fit_retry_interval": {"secs": 0, "nanos": 500000000}, "fit_grace": {"secs": 3, "nanos": 0},
    "hint_delay": {"secs": 1, "nanos": 500000000}, "hint_min_motion": {"secs": 0, "nanos": 500000000},
    "uncorrelated_min_motion": {"secs": 1, "nanos": 0}, "small_min_duration": {"secs": 3, "nanos": 0},
}


def _dur(x):
    ns = int(round(x * 1e9))
    return {"secs": ns // 1_000_000_000, "nanos": ns % 1_000_000_000}


def _pose_event(kind, at, p, q):
    return {"kind": kind, "device": 0, "at": _dur(at), "position_m": [float(v) for v in p],
            "rotation_wxyz": [float(v) for v in q]}


def record(sample, started_at_unix_ms):
    """An attempt record (version 3) with one tracker and one controller, and `after`.

    The extra top-level field `synthetic_truth` holds the true transform; the product
    ignores unknown top-level fields (calib-staged.md 10.8).
    """
    raw = sample["raw"]
    split = raw["fig_end"]
    events, after = [], []
    rows = [(t, 0, i) for i, t in enumerate(raw["tracker_t"])]
    rows += [(t, 1, i) for i, t in enumerate(raw["controller_t"])]
    rows += [(t, 2, -1) for t in np.arange(0.0, split, TICK_DT)]
    for t, kind, i in sorted(rows, key=lambda r: (r[0], r[1])):
        if kind == 2:
            events.append({"kind": "tick", "at": _dur(t)})
            continue
        if kind == 0:
            ev = _pose_event("tracker", t, raw["tracker_p"][i], raw["tracker_q"][i])
        else:
            ev = _pose_event("controller", t, raw["controller_p"][i], raw["controller_q"][i])
        (events if t < split else after).append(ev)
    p = sample["params"]
    return {
        "version": 3,
        "started_at_unix_ms": int(started_at_unix_ms),
        "config": CONFIG,
        "elapsed": _dur(split),
        "events": events,
        "end": "completed",
        "after": {"tracker": 0, "controller": 0, "end": "elapsed", "events": after},
        "synthetic_truth": {
            "scale": p["scale"], "yaw_rad": p["theta"], "translation": p["translation"],
            "accel_coef_s2": p["accel_coef"], "motion": p["motion"], "delay_s": p["delay_s"],
            "lever_m": p["lever_m"], "hand_map_m": [float(v) for v in sample["hand_map"]],
        },
    }


def main():
    import argparse
    import json
    ap = argparse.ArgumentParser(description="Write synthetic attempt records (version 3).")
    ap.add_argument("--out", required=True, help="output folder")
    ap.add_argument("--seed", type=int, default=20261210)
    ap.add_argument("--count", type=int, default=5)
    ap.add_argument("--scale", type=float, default=1.07)
    ap.add_argument("--accel", type=float, default=2.5e-3, help="c [s^2]")
    ap.add_argument("--motion", choices=("hand", "wide", "body"), default="hand")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    rng = np.random.RandomState(args.seed)
    for k in range(args.count):
        sample = make_attempt(rng, args.scale, args.accel, args.motion)
        started = 1796860800000 + 60_000 * k
        path = os.path.join(args.out, f"attempt-synthetic-{args.seed}-{k:02d}.json")
        with open(path, "w", encoding="utf-8") as fh:
            json.dump(record(sample, started), fh, separators=(",", ":"))
        print(path)


if __name__ == "__main__":
    main()
