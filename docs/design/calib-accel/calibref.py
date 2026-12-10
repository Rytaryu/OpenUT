"""Reference implementation of the staged figure-eight fit with an acceleration term.

Design reference for docs/design/calib-staged.md (chapter 10, #862).  It is not the
product code and is not built or tested by CI.  It follows the formulas of
docs/design/walkthrough.md 4.3.3 (9) and calib-staged.md chapters 2 and 10 so that the
implementation can be cross-checked against it.  Only numpy is required.

Conventions
- Map points are tracker positions after the axis map M (identity in this module).
- A transform maps a map point p to s * Ry(theta) @ p + t (SteamVR space).
- The position model is pc_i = s Ry pt_i + Ry Rt_i e + t (+ beta Ry a_i).
"""
import json

import numpy as np

U_P = 0.01                      # axis_position_unit_m
U_O = np.radians(3.0)           # axis_orientation_unit_rad
W_O = 3.0                       # theta_orientation_weight
RIDGE = 0.0025                  # lever_regularization (lambda)
GAP = 0.050                     # max_sample_gap [s]
FINE_MS = 4                     # fine_offset_ms
ORI_MS = 15                     # orientation_offset_ms
JK_BLOCKS = 6                   # scale_jackknife_blocks
JK_FINE_MS = 2                  # offset range re-searched inside a jackknife block
INFLATION = 1.25                # scale_se_inflation (k)
FLOOR = 0.01                    # scale_se_floor (f)
HAC_LAG = 10                    # scale_hac_lag (L)
ACCEL_HALF = 0.150              # accel_half_window [s]
ACCEL_ORDER = 3                 # accel_poly_order
ACCEL_MIN_SIDE = 0.6            # each side of the window must cover 0.6 * half


# ---------------------------------------------------------------- geometry

def ry(theta):
    c, s = np.cos(theta), np.sin(theta)
    return np.array([[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]])


def quat_to_matrix(q):
    """wxyz quaternions (..., 4) to rotation matrices (..., 3, 3)."""
    q = q / np.linalg.norm(q, axis=-1, keepdims=True)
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


def matrix_to_quat(m):
    """Rotation matrices (n, 3, 3) to wxyz quaternions with w >= 0."""
    out = np.empty((len(m), 4))
    for k, r in enumerate(m):
        tr = np.trace(r)
        if tr > 0:
            s = np.sqrt(tr + 1.0) * 2
            q = [0.25 * s, (r[2, 1] - r[1, 2]) / s, (r[0, 2] - r[2, 0]) / s, (r[1, 0] - r[0, 1]) / s]
        elif r[0, 0] > r[1, 1] and r[0, 0] > r[2, 2]:
            s = np.sqrt(1.0 + r[0, 0] - r[1, 1] - r[2, 2]) * 2
            q = [(r[2, 1] - r[1, 2]) / s, 0.25 * s, (r[0, 1] + r[1, 0]) / s, (r[0, 2] + r[2, 0]) / s]
        elif r[1, 1] > r[2, 2]:
            s = np.sqrt(1.0 + r[1, 1] - r[0, 0] - r[2, 2]) * 2
            q = [(r[0, 2] - r[2, 0]) / s, (r[0, 1] + r[1, 0]) / s, 0.25 * s, (r[1, 2] + r[2, 1]) / s]
        else:
            s = np.sqrt(1.0 + r[2, 2] - r[0, 0] - r[1, 1]) * 2
            q = [(r[1, 0] - r[0, 1]) / s, (r[0, 2] + r[2, 0]) / s, (r[1, 2] + r[2, 1]) / s, 0.25 * s]
        q = np.array(q)
        out[k] = q if q[0] >= 0 else -q
    return out


# ---------------------------------------------------------------- tracker track

class Track:
    """Time-ordered tracker poses: linear position, normalised-lerp rotation, gap limit."""

    def __init__(self, t, p, q):
        order = np.argsort(t, kind="stable")
        self.t = np.asarray(t, float)[order]
        self.p = np.asarray(p, float)[order]
        q = np.asarray(q, float)[order]
        q = q / np.linalg.norm(q, axis=1, keepdims=True)
        for i in range(1, len(q)):
            if np.dot(q[i], q[i - 1]) < 0:
                q[i] = -q[i]
        self.q = q

    def until(self, limit):
        keep = self.t <= limit
        return Track(self.t[keep], self.p[keep], self.q[keep])

    def at(self, times):
        times = np.atleast_1d(np.asarray(times, float))
        i = np.searchsorted(self.t, times, side="left")
        exact = (i < len(self.t)) & (self.t[np.clip(i, 0, len(self.t) - 1)] == times)
        i1 = np.clip(i, 0, len(self.t) - 1)
        i0 = np.clip(i - 1, 0, len(self.t) - 1)
        i0 = np.where(exact, i1, i0)
        ok = exact | ((i > 0) & (i < len(self.t)))
        dt = self.t[i1] - self.t[i0]
        ok &= dt <= GAP
        f = np.where(dt > 0, (times - self.t[i0]) / np.where(dt > 0, dt, 1.0), 0.0)
        p = self.p[i0] + (self.p[i1] - self.p[i0]) * f[:, None]
        q = self.q[i0] + (self.q[i1] - self.q[i0]) * f[:, None]
        q = q / np.linalg.norm(q, axis=1, keepdims=True)
        return ok, p, quat_to_matrix(q)

    def accel(self, times, half=ACCEL_HALF, order=ACCEL_ORDER):
        """Second derivative of a local least-squares polynomial (calib-staged.md 10.2).

        Returns (ok, a).  A time is rejected when the window has fewer than order + 3
        samples, does not reach ACCEL_MIN_SIDE * half on either side, or has a gap
        larger than GAP between consecutive samples.
        """
        times = np.atleast_1d(np.asarray(times, float))
        a = np.zeros((len(times), 3))
        ok = np.zeros(len(times), bool)
        lo = np.searchsorted(self.t, times - half, side="left")
        hi = np.searchsorted(self.t, times + half, side="right")
        for k, (b, e, tc) in enumerate(zip(lo, hi, times)):
            if e - b < order + 3:
                continue
            u = (self.t[b:e] - tc) / half
            if u[0] > -ACCEL_MIN_SIDE or u[-1] < ACCEL_MIN_SIDE:
                continue
            if np.max(np.diff(self.t[b:e])) > GAP:
                continue
            V = np.vander(u, order + 1, increasing=True)
            coef = np.linalg.solve(V.T @ V, V.T @ self.p[b:e])
            a[k] = 2.0 * coef[2] / half ** 2
            ok[k] = True
        return ok, a


# ---------------------------------------------------------------- samples

class Samples:
    def __init__(self, t, pc, Rc, pt, Rt, a=None):
        self.t, self.pc, self.Rc, self.pt, self.Rt, self.a = t, pc, Rc, pt, Rt, a

    def __len__(self):
        return len(self.t)

    def subset(self, keep):
        return Samples(self.t[keep], self.pc[keep], self.Rc[keep], self.pt[keep], self.Rt[keep],
                       None if self.a is None else self.a[keep])


def pair(ctimes, cpos, crot, track, offset_ms, with_accel=False):
    """Controller samples paired with the tracker pose at time - offset."""
    tt = ctimes - offset_ms * 1e-3
    ok, pt, Rt = track.at(tt)
    s = Samples(ctimes[ok], cpos[ok], crot[ok], pt[ok], Rt[ok])
    if with_accel:
        okA, a = track.accel(tt[ok])
        s = s.subset(okA)
        s.a = a[okA]
    return s


# ---------------------------------------------------------------- position model

class PosModel:
    """Least squares of the position equation for every theta at once.

    Unknowns: t' (3), e (3), then s when scale is None, then beta when accel.
    Rows are written in the frame rotated back by Ry(theta); the target is linear in
    (1, cos theta, sin theta), so the residual is r0 + cos r1 + sin r2.
    """

    def __init__(self, S, scale=None, accel=False, ridge=RIDGE):
        n = len(S)
        self.n, self.scale, self.accel = n, scale, accel
        self.ptm, self.pcm = S.pt.mean(0), S.pc.mean(0)
        pt, pc = S.pt - self.ptm, S.pc - self.pcm
        cols = [np.tile(np.eye(3)[:, k], (n, 1)) for k in range(3)]
        cols += [S.Rt[:, :, k] for k in range(3)]
        if scale is None:
            cols.append(pt)
        if accel:
            cols.append(S.a)
        A = np.stack(cols, axis=2).reshape(3 * n, -1)
        k = A.shape[1]
        E = np.zeros((3, k))
        E[0, 3] = E[1, 4] = E[2, 5] = np.sqrt(ridge)
        self.A = np.vstack([A, E])
        z = np.zeros(n)
        const = np.stack([z, pc[:, 1], z], 1)
        cos = np.stack([pc[:, 0], z, pc[:, 2]], 1)
        sin = np.stack([-pc[:, 2], z, pc[:, 0]], 1)
        if scale is not None:
            const = const - scale * pt
        self.y = [np.concatenate([v.reshape(-1), np.zeros(3)]) for v in (const, cos, sin)]
        self.normal_inv = np.linalg.inv(self.A.T @ self.A)
        self.pinv = self.normal_inv @ self.A.T
        self.coef = [self.pinv @ y for y in self.y]
        r = [y - self.A @ c for y, c in zip(self.y, self.coef)]
        self.g = np.array([[ri @ rj for rj in r] for ri in r])
        self.i_s = 6 if scale is None else None
        self.i_b = (7 if scale is None else 6) if accel else None

    def cost(self, theta):
        """f(theta) including the ridge term; vectorised over theta."""
        c, s = np.cos(theta), np.sin(theta)
        g = self.g
        return (g[0, 0] + c * c * g[1, 1] + s * s * g[2, 2]
                + 2 * c * g[0, 1] + 2 * s * g[0, 2] + 2 * c * s * g[1, 2])

    def x(self, theta):
        c, s = np.cos(theta), np.sin(theta)
        return np.multiply.outer(np.ones_like(c), self.coef[0]) + np.multiply.outer(c, self.coef[1]) \
            + np.multiply.outer(s, self.coef[2])

    def free_scale(self, theta):
        return self.x(theta)[..., self.i_s]

    def solution(self, theta):
        c, s = np.cos(theta), np.sin(theta)
        x = self.coef[0] + c * self.coef[1] + s * self.coef[2]
        scale = x[self.i_s] if self.i_s is not None else self.scale
        R = ry(theta)
        y = self.y[0] + c * self.y[1] + s * self.y[2]
        resid = (y - self.A @ x)[: 3 * self.n].reshape(self.n, 3)
        return {
            "theta": float(theta), "scale": float(scale), "e": x[3:6].copy(),
            "t": self.pcm + R @ (x[0:3] - scale * self.ptm),
            "beta": float(x[self.i_b]) if self.i_b is not None else 0.0,
            "rms": float(np.sqrt((resid ** 2).sum() / self.n)), "resid": resid,
        }

    def hac(self, theta, lag=HAC_LAG):
        """HAC standard error of the free scale at theta (walkthrough 4.3.3 (9) 4a 1)."""
        sol = self.solution(theta)
        row = self.pinv[self.i_s, : 3 * self.n].reshape(self.n, 3)
        u = (row * sol["resid"]).sum(1)
        var = float(u @ u)
        for l in range(1, lag + 1):
            if l >= len(u):
                break
            var += 2.0 * (1.0 - l / (lag + 1.0)) * float(u[:-l] @ u[l:])
        return float(np.sqrt(max(var, 0.0)))


class OriModel:
    """h(theta) = 3 - (sigma1 + sigma2 + sign sigma3) / n (walkthrough 4.3.3 (9) 3)."""

    def __init__(self, S):
        RtT = np.transpose(S.Rt, (0, 2, 1))
        B = [np.diag([0.0, 1.0, 0.0]), np.diag([1.0, 0.0, 1.0]),
             np.array([[0.0, 0.0, -1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]])]
        n = len(S)
        self.M = [np.einsum("nij,jk,nkl->il", RtT, b, S.Rc) / n for b in B]

    def cost(self, theta):
        theta = np.atleast_1d(theta)
        m = (self.M[0][None] + np.cos(theta)[:, None, None] * self.M[1][None]
             + np.sin(theta)[:, None, None] * self.M[2][None])
        sv = np.linalg.svd(m, compute_uv=False)
        sign = np.where(np.linalg.det(m) < 0, -1.0, 1.0)
        return np.clip(3.0 - (sv[:, 0] + sv[:, 1] + sign * sv[:, 2]), 0.0, 3.0)


GRID = np.radians(np.arange(-179, 181, 1.0))


def argmin_angle(f, valid=None):
    """1 degree grid over (-180, 180], then golden-section search within +-1 degree."""
    vals = f(GRID)
    if valid is not None:
        vals = np.where(valid(GRID), vals, np.inf)
    if not np.isfinite(vals).any():
        return None
    i = int(np.argmin(vals))
    lo, hi = GRID[i] - np.radians(1), GRID[i] + np.radians(1)
    g = (np.sqrt(5) - 1) / 2
    a, b = hi - g * (hi - lo), lo + g * (hi - lo)
    fa, fb = f(np.array([a]))[0], f(np.array([b]))[0]
    while hi - lo > 1e-8:
        if fa <= fb:
            hi, b, fb = b, a, fa
            a = hi - g * (hi - lo)
            fa = f(np.array([a]))[0]
        else:
            lo, a, fa = a, b, fb
            b = lo + g * (hi - lo)
            fb = f(np.array([b]))[0]
    best = (lo + hi) / 2
    if valid is not None and not valid(np.array([best]))[0]:
        best = GRID[i]
    return float(best)


# ---------------------------------------------------------------- stages

class Attempt:
    """What the fit needs: the paired controller samples and the tracker track."""

    def __init__(self, ctimes, cpos, crot, track, coarse_offset_ms):
        self.ct, self.cp, self.cr = np.asarray(ctimes, float), np.asarray(cpos, float), crot
        self.track = track
        self.coarse = int(coarse_offset_ms)

    def samples(self, offset_ms, drop=None, with_accel=False):
        keep = np.ones(len(self.ct), bool) if drop is None else ~drop
        return pair(self.ct[keep], self.cp[keep], self.cr[keep], self.track, offset_ms, with_accel)


def theta_combined(pm, om):
    n = pm.n
    return argmin_angle(lambda th: pm.cost(th) / (n * U_P ** 2) + W_O * om.cost(th) / U_O ** 2,
                        valid=(lambda th: pm.free_scale(th) > 0) if pm.scale is None else None)


def position_offset(att, center, width, scale, drop=None):
    """Offset with the smallest position RMS, theta from positions only."""
    best = None
    for d in sorted(range(center - width, center + width + 1), key=lambda d: (abs(d - center), d)):
        S = att.samples(d, drop)
        pm = PosModel(S, scale=scale)
        th = argmin_angle(pm.cost, valid=(lambda x: pm.free_scale(x) > 0) if scale is None else None)
        if th is None:
            continue
        rms = pm.solution(th)["rms"]
        if best is None or rms < best[1] - 1e-15:
            best = (d, rms)
    return None if best is None else best[0]


def orientation_offset(att, center, drop=None):
    best = None
    for d in sorted(range(center - ORI_MS, center + ORI_MS + 1), key=lambda d: (abs(d - center), d)):
        om = OriModel(att.samples(d, drop))
        th = argmin_angle(om.cost)
        h = float(om.cost(np.array([th]))[0])
        if best is None or h < best[1] - 1e-15:
            best = (d, h)
    return best[0]


def stage1(att, drop=None, center=None, width=FINE_MS, offset_o=None):
    """calib-staged.md 2.1: scale 1, offsets, theta, t, e."""
    center = att.coarse if center is None else center
    dp = position_offset(att, center, width, 1.0, drop)
    do = orientation_offset(att, dp, drop) if offset_o is None else offset_o
    Sp, So = att.samples(dp, drop), att.samples(do, drop)
    pm, om = PosModel(Sp, scale=1.0), OriModel(So)
    th = theta_combined(pm, om)
    sol = pm.solution(th)
    spread = float(om.cost(np.array([th]))[0])
    sol.update(dp=dp, do=do, n=len(Sp), ori_h=spread)
    return sol


def scale_fit(att, theta, dp, accel, drop=None):
    S = att.samples(dp, drop, with_accel=accel)
    pm = PosModel(S, scale=None, accel=accel)
    sol = pm.solution(theta)
    sol["n"] = len(S)
    return pm, sol


def jackknife(att, st1, accel, reselect=True, blocks=JK_BLOCKS):
    """calib-staged.md 10.3: blocks of the delta_p1 samples; theta and delta_p re-searched."""
    S = att.samples(st1["dp"])
    n = len(S)
    edges = [round(k * n / blocks) for k in range(blocks + 1)]
    edges[-1] = n
    vals = []
    for b in range(blocks):
        times = S.t[edges[b]:edges[b + 1]]
        drop = np.isin(att.ct, times)
        if reselect:
            sb = stage1(att, drop, center=st1["dp"], width=JK_FINE_MS, offset_o=st1["do"])
            th, dp = sb["theta"], sb["dp"]
        else:
            th, dp = st1["theta"], st1["dp"]
        _, sol = scale_fit(att, th, dp, accel, drop)
        if not np.isfinite(sol["scale"]) or sol["scale"] <= 0:
            return None
        vals.append(sol["scale"])
    vals = np.array(vals)
    return float(np.sqrt((blocks - 1) / blocks * ((vals - vals.mean()) ** 2).sum()))


def shrink(s_hat, jk, hac, tau):
    """walkthrough 4.3.3 (9) 4a 2-3.  tau None means no prior (s_hat as is)."""
    se = float(np.hypot(INFLATION * max(jk, hac), FLOOR))
    if tau is None:
        return s_hat, 1.0, se
    w = tau ** 2 / (tau ** 2 + se ** 2)
    return 1.0 + w * (s_hat - 1.0), w, se


def final_transform(att, st1, scale):
    """calib-staged.md 2.3: theta1 and delta_p1 fixed, t and e at the given scale."""
    pm = PosModel(att.samples(st1["dp"]), scale=scale)
    sol = pm.solution(st1["theta"])
    return {"theta": st1["theta"], "scale": scale, "t": sol["t"], "e": sol["e"], "dp": st1["dp"],
            "rms": sol["rms"]}


def final_transform_grip(att, st1, scale):
    """calib-staged.md 2.4 (Sh): e fixed at the stage-1 e1, only t re-solved."""
    S = att.samples(st1["dp"])
    R = ry(st1["theta"])
    t = (S.pc - scale * S.pt @ R.T - np.einsum("ij,njk,k->ni", R, S.Rt, st1["e"])).mean(0)
    return {"theta": st1["theta"], "scale": scale, "t": t, "e": st1["e"], "dp": st1["dp"]}


def stage2(att, st1, accel, reselect=True):
    pm, sol = scale_fit(att, st1["theta"], st1["dp"], accel)
    out = {"s_hat": sol["scale"], "beta": sol["beta"], "n": sol["n"], "rms": sol["rms"],
           "hac": pm.hac(st1["theta"]), "jk": None}
    if np.isfinite(out["s_hat"]) and out["s_hat"] > 0:
        out["jk"] = jackknife(att, st1, accel, reselect)
    return out


def stage2_both(att, st1):
    """Static and acceleration estimators with a shared jackknife re-search (10.3)."""
    S = att.samples(st1["dp"])
    n = len(S)
    edges = [round(k * n / JK_BLOCKS) for k in range(JK_BLOCKS + 1)]
    edges[-1] = n
    blocks = []
    for b in range(JK_BLOCKS):
        drop = np.isin(att.ct, S.t[edges[b]:edges[b + 1]])
        sb = stage1(att, drop, center=st1["dp"], width=JK_FINE_MS, offset_o=st1["do"])
        blocks.append((drop, sb["theta"], sb["dp"]))
    out = {}
    for name, accel in (("static", False), ("accel", True)):
        pm, sol = scale_fit(att, st1["theta"], st1["dp"], accel)
        r = {"s_hat": sol["scale"], "beta": sol["beta"], "n": sol["n"], "rms": sol["rms"],
             "hac": pm.hac(st1["theta"]), "jk": None, "jk_fixed": None}
        vals, fixed = [], []
        for drop, th, dp in blocks:
            vals.append(scale_fit(att, th, dp, accel, drop)[1]["scale"])
            fixed.append(scale_fit(att, st1["theta"], st1["dp"], accel, drop)[1]["scale"])
        for key, v in (("jk", vals), ("jk_fixed", fixed)):
            v = np.array(v)
            if np.all(np.isfinite(v)) and np.all(v > 0):
                r[key] = float(np.sqrt((JK_BLOCKS - 1) / JK_BLOCKS * ((v - v.mean()) ** 2).sum()))
        out[name] = r
    return out


# ---------------------------------------------------------------- joint (current main)

def joint(att, tau):
    """walkthrough 4.3.3 (9) 1-4a: free scale, jackknife, HAC, shrink, refit at s_post."""
    dp = position_offset(att, att.coarse, FINE_MS, None)
    do = orientation_offset(att, dp)
    pm, om = PosModel(att.samples(dp)), OriModel(att.samples(do))
    th = theta_combined(pm, om)
    s_hat = pm.solution(th)["scale"]
    hac = pm.hac(th)
    S = att.samples(dp)
    n = len(S)
    edges = [round(k * n / JK_BLOCKS) for k in range(JK_BLOCKS + 1)]
    vals = []
    for b in range(JK_BLOCKS):
        drop = np.isin(att.ct, S.t[edges[b]:edges[b + 1]])
        dpb = position_offset(att, dp, JK_FINE_MS, None, drop)
        pmb, omb = PosModel(att.samples(dpb, drop)), OriModel(att.samples(do, drop))
        thb = theta_combined(pmb, omb)
        vals.append(pmb.solution(thb)["scale"])
    vals = np.array(vals)
    jk = float(np.sqrt((JK_BLOCKS - 1) / JK_BLOCKS * ((vals - vals.mean()) ** 2).sum()))
    s_post, w, se = shrink(s_hat, jk, hac, tau)
    dp2 = position_offset(att, att.coarse, FINE_MS, s_post)
    do2 = orientation_offset(att, dp2)
    pm2, om2 = PosModel(att.samples(dp2), scale=s_post), OriModel(att.samples(do2))
    th2 = theta_combined(pm2, om2)
    sol = pm2.solution(th2)
    return {"theta": th2, "scale": s_post, "t": sol["t"], "e": sol["e"], "dp": dp2, "rms": sol["rms"],
            "s_hat": s_hat, "jk": jk, "hac": hac, "w": w}


# ---------------------------------------------------------------- attempt records

def _secs(d):
    return d["secs"] + d["nanos"] * 1e-9


def load_record(path):
    """Reads an attempt record (JSON)."""
    with open(path, encoding="utf-8") as fh:
        d = json.load(fh)
    return d


def record_attempt(d, tracker, controller, coarse_ms, counted_times, until=None):
    """The fit input of a record: one tracker, the counted samples of one controller.

    Version 2 records (the 12/1 fixtures) stored the tracker rotation in the wrong
    order; the true quaternion of [a, b, c, d] is w = b, x = a, y = d, z = c
    (tests/fixtures/calib-attempts/README.md).
    """
    ev = d["events"]
    rows = [e for e in ev if e["kind"] == "tracker" and e["device"] == tracker]
    t = np.array([_secs(e["at"]) for e in rows])
    p = np.array([e["position_m"] for e in rows], float)
    q = np.array([e["rotation_wxyz"] for e in rows], float)
    if d.get("version", 3) <= 2:
        q = q[:, [1, 0, 3, 2]]
    track = Track(t, p, q)
    if until is not None:
        track = track.until(until)
    rows = [e for e in ev if e["kind"] == "controller" and e["device"] == controller]
    ct = np.array([_secs(e["at"]) for e in rows])
    keep = np.isin(np.round(ct, 7), np.round(np.asarray(counted_times), 7))
    cp = np.array([e["position_m"] for e in rows], float)[keep]
    cr = quat_to_matrix(np.array([e["rotation_wxyz"] for e in rows], float)[keep])
    return Attempt(ct[keep], cp, cr, track, coarse_ms)
