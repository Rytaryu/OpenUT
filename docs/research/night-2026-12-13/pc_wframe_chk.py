"""Supplementary checks for pc_wframe.py (findings-2026-12-13-night.md, chapter 2). Numbers only.

1. E_A and E_B with a wider difference window for the real rotation rate (less noise), with a higher
   threshold, and in each half of the record; the axis of an unconstrained rotation fit of the device-side form.
2. The rotation SteamVR added (q0 -> qH) against the angular velocity it returned to the client in the same read.
usage: pc_wframe_chk.py CSV NAME_NUMBER"""
import sys
import numpy as np
from pc_wframe import load, arrays, slerp_grid, qlog, qmul, qconj, ry

rows = load(sys.argv[1]); nm = sys.argv[2]
t, h, q0, qh, w, valid = arrays(rows[nm])
g = np.arange(t[0], t[-1], 1e-3)
qg = slerp_grid(t[valid], q0[valid], g)
at = lambda x: np.clip(np.round((x - g[0]) / 1e-3).astype(int), 0, len(g) - 1)
use = valid & np.isfinite(h) & (h > 0) & (h < 0.2) & (t - 0.1 > g[0]) & (t + 0.25 < g[-1])
tt, hh = t[use], h[use]
rho_w = qlog(qmul(qh[use], qconj(q0[use]))) / hh[:, None]
rho_d = qlog(qmul(qconj(q0[use]), qh[use])) / hh[:, None]


def errors(wfd, sel):
    den = (wfd[sel] ** 2).sum()
    e_a = np.sqrt(((rho_w[sel] - wfd[sel]) ** 2).sum() / den)
    e_b, psi = min((np.sqrt(((rho_d[sel] @ ry(np.radians(d)).T - wfd[sel]) ** 2).sum() / den), d) for d in range(360))
    return e_a, e_b, psi


for half in (0.008, 0.016, 0.024):
    wfd = qlog(qmul(qg[at(tt + half)], qconj(qg[at(tt - half)]))) / (2 * half)
    for thr in (2.0, 3.0):
        sel = np.linalg.norm(wfd, axis=1) >= thr
        e_a, e_b, psi = errors(wfd, sel)
        H = rho_d[sel].T @ wfd[sel]
        U, S, Vt = np.linalg.svd(H)
        R = Vt.T @ np.diag([1, 1, np.sign(np.linalg.det(Vt.T @ U.T))]) @ U.T
        ax = np.array([R[2, 1] - R[1, 2], R[0, 2] - R[2, 0], R[1, 0] - R[0, 1]])
        ax /= np.linalg.norm(ax)
        print(f"half-window {half*1e3:.0f} ms, threshold {thr} rad/s: rows {sel.sum()}  E_A {e_a:.3f}  E_B {e_b:.3f} (psi {psi})"
              f"  free-fit axis |y| {abs(ax[1]):.3f}")
wfd = qlog(qmul(qg[at(tt + 0.008)], qconj(qg[at(tt - 0.008)]))) / 0.016
mid = (tt[0] + tt[-1]) / 2
for name, part in (("first half", tt < mid), ("second half", tt >= mid)):
    sel = (np.linalg.norm(wfd, axis=1) >= 2.0) & part
    e_a, e_b, psi = errors(wfd, sel)
    print(f"{name}: rows {sel.sum()}  E_A {e_a:.3f}  E_B {e_b:.3f} (psi {psi})")
wr = w[use]
sel = np.linalg.norm(wr, axis=1) >= 2.0
den = (wr[sel] ** 2).sum()
print(f"returned angular velocity (rows {sel.sum()}): world-side form of the added rotation differs by "
      f"{np.sqrt(((rho_w[sel] - wr[sel]) ** 2).sum() / den):.3f}; device-side form (best yaw) by "
      f"{min(np.sqrt(((rho_d[sel] @ ry(np.radians(d)).T - wr[sel]) ** 2).sum() / den) for d in range(360)):.3f}")
