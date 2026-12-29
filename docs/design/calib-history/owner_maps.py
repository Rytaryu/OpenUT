"""The used scales of the first calibrations after a setup, with and without a carried centre.

Input: s_hat and the standard error of completed attempts, as the PM wrote them in the
research notes and in the issues (the designer did not read the records on the owner's PC):

- map of 12/12: findings-2026-12-12-night.md 4.1, findings-2026-12-13-night.md 4,
  findings-2026-12-14-night.md 4.1, findings-2026-12-15-night.md 1.  Most of these notes
  give no standard error, so 4.6% (the median of the 17 attempts of 12/10-12/14) is used.
- map of 12/16: owner_sequence.ATTEMPTS (#1130).
- map of 12/28: #1326 (the se is computed back from the used scale and the prior).

These attempts were used to choose MAP_SD (calib-history.md 3.9), so the output is not an
evaluation of the carried centre.

Usage: python3 -I owner_maps.py
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np

import adaptive as ad
from owner_sequence import ATTEMPTS

SE_UNKNOWN = 0.046
MAPS = [
    ("12/12", [(1.067, SE_UNKNOWN), (1.030, SE_UNKNOWN), (1.094, SE_UNKNOWN), (1.049, SE_UNKNOWN),
               (1.012, 0.030), (1.039, SE_UNKNOWN), (1.055, SE_UNKNOWN)]),
    ("12/16", [(s, se) for _, s, se, _ in ATTEMPTS]),
    ("12/28", [(1.052574, 0.0188), (1.031381, 0.0311)]),
]
TAU_DEFAULT = 0.05


def main():
    plain, carrying = ad.AdaptiveHistory(), ad.AdaptiveHistory()
    centres = []
    for label, attempts in MAPS:
        plain.clear()
        carrying.clear(carry=True)
        c = carrying.carry
        print(f"\nmap of {label}: carried " + ("nothing" if c is None else f"{c[0]:.4f}, se {c[1] * 100:.2f}%"))
        print("| n | s_hat | se | cleared: c, tau, used | carried: c, tau, w, used |")
        print("|---|---|---|---|---|")
        rows = []
        for n, (s_hat, se) in enumerate(attempts):
            cells = []
            for h in (plain, carrying):
                centre, tau = h.prior() or (1.0, TAU_DEFAULT)
                cells.append((centre, tau, tau ** 2 / (tau ** 2 + se ** 2), ad.shrink_to(centre, s_hat, se, tau)))
                h.add(s_hat, se)
            rows.append((cells[0][3], cells[1][3]))
            if n < 5:
                (c0, t0, _, u0), (c1, t1, w1, u1) = cells
                print(f"| {n} | {s_hat:.4f} | {se * 100:.1f}% | {c0:.4f}, {t0 * 100:.2f}%, {u0:.4f} "
                      f"| {c1:.4f}, {t1 * 100:.2f}%, {w1:.2f}, {u1:.4f} |")
        # the centre of this map alone: weighted mean even with fewer than 3 entries
        s, se = np.array(attempts).T
        v = se ** 2 + ad.NIGHT_SD ** 2
        centre, sd = ad.huber_centre(s, se), float(np.sqrt(1.0 / (1.0 / v).sum()))
        centres.append(centre)
        used = np.array(rows[:3])
        print(f"centre of this map alone {centre:.4f} (se {sd * 100:.2f}%)")
        for i, name in enumerate(("cleared", "carried")):
            u = used[:, i]
            print(f"{name}, first {len(u)}: rms difference from that centre "
                  f"{np.sqrt(((u - centre) ** 2).mean()) * 100:.2f}%, mean |successive difference| "
                  f"{np.abs(np.diff(u)).mean() * 100:.2f}%")
    d = np.diff(centres)
    print("\ndifference of the centres of successive maps: " + ", ".join(f"{x * 100:+.1f}%" for x in d)
          + f"; rms {np.sqrt((d ** 2).mean()) * 100:.1f}%")


if __name__ == "__main__":
    main()
