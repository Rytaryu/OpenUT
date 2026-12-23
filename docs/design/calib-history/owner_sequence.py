"""The used scales of the 10 completed attempts of #1130 under the old and the new rules.

Input: s_hat and scale_se_used of the 10 attempts completed after the 12/16 setup, as the
PM wrote them in the body of #1130 (from the app log and calibration-history.json on the
owner's PC; the designer did not read those files).  These attempts were used to choose
the values of the #1130 revision (calib-history.md 5.1), so this table is not an
evaluation of the new rule.

- old: calib-history.md 3 as of 12/15 (median of the newest 8, tau 3%, sigma_d 3%),
       starting from an empty history.  It reproduces the "used scale" column of #1130.
- new: adaptive.AdaptiveHistory (the #1130 revision), starting from an empty history.

Usage: python3 -I owner_sequence.py
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np

import adaptive as ad

# completed (JST), s_hat, scale_se_used, used scale written in #1130
ATTEMPTS = [
    ("12/16 22:59", 1.0469, 0.057, 1.0206),
    ("12/17 22:19", 1.0159, 0.024, 1.0129),
    ("12/17 23:01", 1.0670, 0.038, 1.0422),
    ("12/19 00:17", 1.0163, 0.063, 1.0412),
    ("12/19 23:09", 1.0310, 0.026, 1.0312),
    ("12/20 21:53", 1.0567, 0.038, 1.0410),
    ("12/20 22:31", 1.0725, 0.022, 1.0607),
    ("12/21 22:56", 1.0168, 0.025, 1.0291),
    ("12/21 23:22", 1.0048, 0.017, 1.0134),
    ("12/22 22:37", 1.0329, 0.028, 1.0287),
]
TAU_DEFAULT = 0.05


class OldHistory:
    """calib-history.md 3 as of 12/15 (CA-14)."""

    def __init__(self):
        self.entries = []
        self.suspended = False

    def prior(self):
        v = [s for s, _, _ in self.entries[-8:]]
        if self.suspended or len(v) < 3:
            return None
        return float(np.median(v)), 0.03

    def add(self, s_hat, se):
        v = [s for s, _, _ in self.entries[-8:]]
        sign = 0
        if len(v) >= 3:
            z = (s_hat - float(np.median(v))) / np.hypot(se, 0.03)
            if abs(z) > 2.0:
                sign = 1 if z > 0 else -1
        if sign and self.entries and self.entries[-1][2] == sign:
            self.entries = [self.entries[-1], (s_hat, se, sign)]
            self.suspended = False
        else:
            self.entries.append((s_hat, se, sign))
            self.suspended = bool(sign)
        self.entries = self.entries[-8:]


def used(hist, s_hat, se):
    p = hist.prior()
    c, tau = p if p is not None else (1.0, TAU_DEFAULT)
    w = tau ** 2 / (tau ** 2 + se ** 2)
    return c, tau, w, ad.shrink_to(c, s_hat, se, tau), len(hist.entries)


def main():
    old, new = OldHistory(), ad.AdaptiveHistory()
    print("| completed | s_hat | se | #1130 used | old: c, tau, w, used | new: n, c, tau, w, used | new z |")
    print("|---|---|---|---|---|---|---|")
    used_old, used_new = [], []
    for when, s_hat, se, written in ATTEMPTS:
        co, to, wo, so, _ = used(old, s_hat, se)
        cn, tn, wn, sn, n = used(new, s_hat, se)
        z, sign, reset = new.add(s_hat, se)
        old.add(s_hat, se)
        used_old.append(so)
        used_new.append(sn)
        zs = "-" if z is None else f"{z:+.2f}{' dev' if sign else ''}{' reset' if reset else ''}"
        print(f"| {when} | {s_hat:.4f} | {se * 100:.1f}% | {written:.4f} | {co:.4f}, {to * 100:.1f}%, {wo:.2f}, {so:.4f} "
              f"| {n}, {cn:.4f}, {tn * 100:.2f}%, {wn:.2f}, {sn:.4f} | {zs} |")
    for label, seq in (("old", used_old), ("new", used_new)):
        a = np.array(seq)
        for part, b in (("all 10", a), ("from the 4th", a[3:])):
            d = np.abs(np.diff(b))
            print(f"{label} {part}: sd {b.std(ddof=1) * 100:.2f}%, range {(b.max() - b.min()) * 100:.2f}%, "
                  f"successive |diff| mean {d.mean() * 100:.2f}% max {d.max() * 100:.2f}%")
    p = new.raw_prior()
    print(f"history after the 10th: n {len(new.entries)}, centre {p[0]:.4f}, tau {p[1] * 100:.2f}%")


if __name__ == "__main__":
    main()
