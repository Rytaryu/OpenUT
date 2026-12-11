"""Independent re-implementation of the OpenUT figure-eight fit, for offline experiments.

Not the product code: sampling, the theta search and the staged order are rewritten
from docs/design/walkthrough.md 4.3.3 and calib-staged.md.  Run with `python3 -I`.
"""
import json
import numpy as np
from scipy.optimize import minimize_scalar

U_P = 0.01
U_O = 0.05235987755982989
W_O = 3.0
RIDGE = 0.0025
GAP = 0.050


def secs(d):
    return d["secs"] + d["nanos"] * 1e-9


def qnorm(q):
    return q / np.linalg.norm(q, axis=-1, keepdims=True)


def q2m(q):
    w, x, y, z = q[..., 0], q[..., 1], q[..., 2], q[..., 3]
    m = np.empty(q.shape[:-1] + (3, 3))
    m[..., 0, 0] = 1 - 2 * (y * y + z * z)
    m[..., 0, 1] = 2 * (x * y - w * z)
    m[..., 0, 2] = 2 * (x * z + w * y)
    m[..., 1, 0] = 2 * (x * y + w * z)
    m[..., 1, 1] = 1 - 2 * (x * x + z * z)
    m[..., 1, 2] = 2 * (y * z - w * x)
    m[..., 2, 0] = 2 * (x * z - w * y)
    m[..., 2, 1] = 2 * (y * z + w * x)
    m[..., 2, 2] = 1 - 2 * (x * x + y * y)
    return m


def ry(theta):
    c, s = np.cos(theta), np.sin(theta)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


class Track:
    """Time-ordered poses with linear / slerp interpolation and a gap limit."""

    def __init__(self, t, p, q):
        order = np.argsort(t, kind="stable")
        self.t = np.asarray(t)[order]
        self.p = np.asarray(p)[order]
        q = qnorm(np.asarray(q)[order])
        for i in range(1, len(q)):  # keep one hemisphere so that lerp is safe
            if np.dot(q[i], q[i - 1]) < 0:
                q[i] = -q[i]
        self.q = q

    def at(self, times):
        times = np.atleast_1d(times)
        i = np.searchsorted(self.t, times, side="right")
        ok = (i > 0) & (i < len(self.t))
        i0 = np.clip(i - 1, 0, len(self.t) - 1)
        i1 = np.clip(i, 0, len(self.t) - 1)
        dt = self.t[i1] - self.t[i0]
        ok &= dt <= GAP
        f = np.where(dt > 0, (times - self.t[i0]) / np.where(dt > 0, dt, 1), 0.0)
        p = self.p[i0] + (self.p[i1] - self.p[i0]) * f[:, None]
        q = qnorm(self.q[i0] + (self.q[i1] - self.q[i0]) * f[:, None])  # nlerp, 8 ms steps
        return ok, p, q

    def accel(self, times, half=0.150, order=3):
        """Second derivative of a local polynomial over +-half seconds (map frame)."""
        times = np.atleast_1d(times)
        out = np.full((len(times), 3), np.nan)
        vel = np.full((len(times), 3), np.nan)
        lo = np.searchsorted(self.t, times - half, side="left")
        hi = np.searchsorted(self.t, times + half, side="right")
        for k, (a, b, tc) in enumerate(zip(lo, hi, times)):
            if b - a < order + 3:
                continue
            tt = self.t[a:b] - tc
            if tt[0] > -0.6 * half or tt[-1] < 0.6 * half or np.max(np.diff(tt)) > GAP:
                continue
            A = np.vander(tt, order + 1, increasing=True)
            coef, *_ = np.linalg.lstsq(A, self.p[a:b], rcond=None)
            vel[k] = coef[1]
            out[k] = 2 * coef[2]
        return out, vel


class Attempt:
    def __init__(self, path):
        d = json.load(open(path))
        self.path = path
        self.raw = d
        self.started = d["started_at_unix_ms"]
        diag = d["diagnostics"]
        self.diag = diag
        self.fit = diag["fit"]
        pair = diag["pair"]
        self.tracker_id, self.controller_id = pair["tracker"], pair["controller"]
        ev = d["events"]
        self.tracker = self._track(ev, "tracker", self.tracker_id)
        self.controller = self._track(ev, "controller", self.controller_id)
        self.fit_started = secs(diag["fit_started_at"])
        self.after = None
        if d.get("after"):
            a = d["after"]
            self.after_end = a.get("end")
            self.after = (
                self._track(a["events"], "tracker", a["tracker"]),
                self._track(a["events"], "controller", a["controller"]),
            )
        # all tracker samples (during + after) for acceleration near the window edges
        tr = self.tracker
        if self.after:
            at = self.after[0]
            self.tracker_all = Track(
                np.concatenate([tr.t, at.t]), np.concatenate([tr.p, at.p]), np.concatenate([tr.q, at.q])
            )
        else:
            self.tracker_all = tr

    @staticmethod
    def _track(events, kind, device):
        rows = [e for e in events if e["kind"] == kind and e["device"] == device]
        t = np.array([secs(e["at"]) for e in rows])
        p = np.array([e["position_m"] for e in rows], dtype=float)
        q = np.array([e["rotation_wxyz"] for e in rows], dtype=float)
        return Track(t, p, q)

    def counted_times(self):
        """Controller sample times that the product counted (diagnostics.samples)."""
        s = self.diag["samples"]
        times = sorted({secs(x["at"]) for x in s if x["conditions"]["counted"]})
        return np.array(times)

    def fit_times(self, window=8.0):
        """Controller times of the pair inside the last `window` seconds of counted samples."""
        ct = self.counted_times()
        t = self.controller.t
        keep = np.isin(np.round(t, 7), np.round(ct, 7))
        t = t[keep]
        return t


def samples(att, times, delta_p_ms, tracker=None, controller=None, accel=None):
    """Pairs at controller times; tracker pose taken at time - delta."""
    tracker = tracker or att.tracker
    controller = controller or att.controller
    okc, pc, qc = controller.at(times)
    tt = times - delta_p_ms * 1e-3
    okt, pt, qt = tracker.at(tt)
    ok = okc & okt
    out = {"t": times[ok], "pc": pc[ok], "Rc": q2m(qc[ok]), "pt": pt[ok], "Rt": q2m(qt[ok])}
    if accel is not None:
        src = accel.get("track", att.tracker_all)
        a, v = src.accel(tt[ok], accel.get("half", 0.150), accel.get("order", 3))
        good = np.isfinite(a).all(axis=1)
        out = {k: v_[good] for k, v_ in out.items()}
        out["a"], out["v"] = a[good], v[good]
    return out


def design(S, scale_free=True, fixed_scale=1.0, beta=False, weights=None):
    """Rows of the position equations in the frame rotated back by Ry(theta).

    Ry(-theta) pc~ = s pt~ + Rt e + t' (+ beta a); the left side is linear in (1, cos, sin).
    Returns A (3n x k) and the three target parts (const, cos, sin).
    """
    n = len(S["t"])
    ptm, pcm = S["pt"].mean(0), S["pc"].mean(0)
    pt, pc = S["pt"] - ptm, S["pc"] - pcm
    cols = []
    for ax in range(3):  # translation
        c = np.zeros((n, 3)); c[:, ax] = 1; cols.append(c)
    for ax in range(3):  # lever
        cols.append(S["Rt"][:, :, ax])
    if scale_free:
        cols.append(pt)
    if beta:
        cols.append(S["a"])
    A = np.stack(cols, axis=2).reshape(3 * n, -1)
    # Ry(-theta) x = [c x0 - s x2, x1, s x0 + c x2]
    const = np.stack([np.zeros(n), pc[:, 1], np.zeros(n)], 1)
    cos = np.stack([pc[:, 0], np.zeros(n), pc[:, 2]], 1)
    sin = np.stack([-pc[:, 2], np.zeros(n), pc[:, 0]], 1)
    if not scale_free:
        const = const - fixed_scale * pt
    targets = [x.reshape(3 * n) for x in (const, cos, sin)]
    return A, targets, ptm, pcm


class PosFit:
    def __init__(self, S, scale_free=True, fixed_scale=1.0, beta=False, ridge=RIDGE,
                 prior=None, beta_prior=None):
        """prior=(mean, sd) puts a Gaussian prior on the scale; beta_prior likewise.

        The prior rows are weighted by sigma_eff/sd where sigma_eff is supplied by the
        caller (prior = (mean, sd, sigma_eff)), so that this is a MAP estimate.
        """
        self.S = S
        self.scale_free, self.fixed_scale, self.beta = scale_free, fixed_scale, beta
        A, targets, self.ptm, self.pcm = design(S, scale_free, fixed_scale, beta)
        k = A.shape[1]
        extra_rows, extra_t = [], []
        for ax in range(3, 6):
            r = np.zeros(k); r[ax] = np.sqrt(ridge); extra_rows.append(r); extra_t.append(0.0)
        self.i_scale = 6 if scale_free else None
        self.i_beta = (7 if scale_free else 6) if beta else None
        if prior is not None and scale_free:
            mean, sd, sig = prior
            r = np.zeros(k); r[self.i_scale] = sig / sd; extra_rows.append(r); extra_t.append(mean * sig / sd)
        if beta_prior is not None and beta:
            mean, sd, sig = beta_prior
            r = np.zeros(k); r[self.i_beta] = sig / sd; extra_rows.append(r); extra_t.append(mean * sig / sd)
        E = np.array(extra_rows)
        self.A = A
        self.Afull = np.vstack([A, E])
        et = np.array(extra_t)
        self.tfull = [np.concatenate([targets[0], et]), np.concatenate([targets[1], 0 * et]),
                      np.concatenate([targets[2], 0 * et])]
        self.pinv = np.linalg.pinv(self.Afull)
        self.coef = [self.pinv @ t for t in self.tfull]
        self.res = [t - self.Afull @ c for t, c in zip(self.tfull, self.coef)]
        self.n = len(S["t"])

    def cost(self, theta):
        c, s = np.cos(theta), np.sin(theta)
        r = self.res[0] + c * self.res[1] + s * self.res[2]
        return float(r @ r)

    def solution(self, theta):
        c, s = np.cos(theta), np.sin(theta)
        x = self.coef[0] + c * self.coef[1] + s * self.coef[2]
        scale = x[self.i_scale] if self.scale_free else self.fixed_scale
        R = ry(theta)
        e = x[3:6]
        t_world = self.pcm + R @ (x[0:3] - scale * self.ptm)
        r = (self.tfull[0] + c * self.tfull[1] + s * self.tfull[2] - self.Afull @ x)[: 3 * self.n]
        rms = float(np.sqrt((r @ r) / self.n))
        return {
            "theta": theta, "scale": float(scale), "t": t_world, "e": e,
            "beta": float(x[self.i_beta]) if self.beta else 0.0,
            "rms": rms, "x": x, "resid": r.reshape(self.n, 3),
        }

    def scale_cov_row(self):
        """Row of (A^T A)^-1 A^T for the scale: influence of each equation on s."""
        return self.pinv[self.i_scale]


class OriFit:
    def __init__(self, S):
        Rt, Rc = S["Rt"], S["Rc"]
        B = [np.diag([0.0, 1.0, 0.0]), np.diag([1.0, 0.0, 1.0]),
             np.array([[0, 0, -1.0], [0, 0, 0], [1.0, 0, 0]])]
        RtT = np.transpose(Rt, (0, 2, 1))
        self.M = [np.einsum("nij,jk,nkl->il", RtT, b, Rc) / len(Rt) for b in B]

    def cost(self, theta):
        m = self.M[0] + np.cos(theta) * self.M[1] + np.sin(theta) * self.M[2]
        sv = np.linalg.svd(m, compute_uv=False)
        sign = -1.0 if np.linalg.det(m) < 0 else 1.0
        return float(np.clip(3.0 - (sv[0] + sv[1] + sign * sv[2]), 0.0, 3.0))


def best_angle(f, guess=None):
    grid = np.linspace(-np.pi, np.pi, 721)[:-1] if guess is None else guess + np.linspace(-0.2, 0.2, 81)
    vals = np.array([f(x) for x in grid])
    i = int(np.argmin(vals))
    step = grid[1] - grid[0]
    r = minimize_scalar(f, bounds=(grid[i] - step, grid[i] + step), method="bounded",
                        options={"xatol": 1e-10})
    return float(r.x)


def theta_fit(Sp, So, **kw):
    """theta from positions and orientations (product's F(theta)), with a position model."""
    pf = PosFit(Sp, **kw)
    of = OriFit(So)
    n = pf.n
    th = best_angle(lambda x: pf.cost(x) / (n * U_P ** 2) + W_O * of.cost(x) / U_O ** 2)
    th = best_angle(lambda x: pf.cost(x) / (n * U_P ** 2) + W_O * of.cost(x) / U_O ** 2, guess=th)
    return pf, of, th
