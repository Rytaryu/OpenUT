"""Synthetic check of the scale prior built from figure-eight estimates (calib-history.md 5.2).

A sequence is a number of nights with two calibrations each.  Every calibration is a
synthetic attempt of ../calib-accel/synth.py whose true scale is the night's scale.  The
methods differ only in the prior of the acceleration-term estimate (calib-staged.md 10.3):

- accel-5:      centre 1, tau 5% (the default since v0.1.3)
- hist-T:       centre from the history of figure-eight estimates (s_hat before shrinking,
                with scale_se_used) of the earlier attempts of the sequence, with the
                rules of calib-history.md 3 and tau = T
- hist-3-plain: the median of the last entries only (no deviation rule)
- oracle:       the true scale of the night (a lower bound)

The history never uses the post-completion interval (D-325).  The post-completion interval
of every attempt is used for scoring only (walkthrough.md 4.3.9, synth.overlap_rms).

The rule values below were fixed in calib-history.md before this script was run; they
were not chosen from its output.

Usage: python3 -I history_synth.py [--sequences N] [--workers W] [--json FILE]
Random numbers come from numpy.random.RandomState seeded by (scenario, sequence, attempt).
"""
import argparse
import json
import multiprocessing as mp
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calib-accel"))

import numpy as np

import calibref as cr
import synth

# calib-history.md 3 (values fixed before the run)
SCALE_RANGE = (0.85, 1.15)  # 3.2: s_hat inside the scale range
MAX_SE_USED = 0.08          # 3.2: scale_se_used at most 8%
HISTORY_LEN = 8             # 3.1: the newest 8 entries
MIN_ENTRIES = 3             # 3.3: at least 3 entries
DEV_SD = 0.03               # 3.4: sigma_d of the deviation test
DEV_Z = 2.0                 # 3.4: |z| above 2 is a deviation
TAU_DEFAULT = 0.05

NIGHTS = 7
PER_NIGHT = 2
NIGHT_SD = 0.017            # night-to-night sd of the true scale (findings-2026-12-14-night 4.3)
CHANGE_NIGHT = 3            # 0-based: the environment changes before the 4th night

SCENARIOS = [
    # name, scale before, scale after the change, acceleration coefficient c [s^2]
    ("stable 1.07", 1.07, 1.07, 0.0025),
    ("stable 1.00", 1.00, 1.00, 0.0),
    ("1.07 -> 1.00", 1.07, 1.00, 0.0025),
    ("1.00 -> 1.07", 1.00, 1.07, 0.0025),
]
METHODS = ["accel-5", "hist-2", "hist-3", "hist-5", "hist-3-plain", "oracle"]


def eligible(s_hat, se_used):
    """calib-history.md 3.2 (the synthetic attempts always complete with the accel estimator)."""
    return bool(np.isfinite(se_used) and SCALE_RANGE[0] <= s_hat <= SCALE_RANGE[1] and se_used <= MAX_SE_USED)


class History:
    """calib-history.md 3.3 and 3.4: entries, centre, deviation (suspend, then reset)."""

    def __init__(self, rules=True):
        self.rules = rules
        self.entries = []           # (s_hat, se_used, deviation sign)
        self.suspended = False
        self.resets = self.suspends = 0

    def centre(self):
        v = [s for s, _, _ in self.entries]
        if len(v) < MIN_ENTRIES:
            return None
        if self.rules and self.suspended:
            return None
        return float(np.median(v))

    def add(self, s_hat, se_used):
        v = [s for s, _, _ in self.entries]
        sign = 0
        if self.rules and len(v) >= MIN_ENTRIES:
            c = float(np.median(v))
            z = (s_hat - c) / np.hypot(se_used, DEV_SD)
            if abs(z) > DEV_Z:
                sign = 1 if z > 0 else -1
        if sign and self.entries and self.entries[-1][2] == sign:
            self.entries = [self.entries[-1], (s_hat, se_used, sign)]
            self.suspended = False
            self.resets += 1
        else:
            self.entries.append((s_hat, se_used, sign))
            self.suspended = bool(sign)
            self.suspends += bool(sign)
        self.entries = self.entries[-HISTORY_LEN:]


def shrink_to(centre, s_hat, se_used, tau):
    w = tau ** 2 / (tau ** 2 + se_used ** 2)
    return centre + w * (s_hat - centre)


def sequence(args):
    si, q = args
    name, s_before, s_after, coef = SCENARIOS[si]
    rng_night = np.random.RandomState(20261215 + 100000 * si + 1000 * q)
    hist = {"rules": History(True), "plain": History(False)}
    rows = []
    for night in range(NIGHTS):
        base = s_after if night >= CHANGE_NIGHT else s_before
        s_true = base * (1.0 + NIGHT_SD * rng_night.normal())
        for k in range(PER_NIGHT):
            rng = np.random.RandomState(20261215 + 100000 * si + 1000 * q + 10 * night + k + 1)
            smp = synth.make_attempt(rng, s_true, coef, "hand")
            att = smp["attempt"]
            st1 = cr.stage1(att)
            est = cr.stage2(att, st1, accel=True)
            if est["jk"] is None or not est["s_hat"] > 0:
                s_hat, se_used = 1.0, np.inf
            else:
                se_used = float(np.hypot(cr.INFLATION * max(est["jk"], est["hac"]), cr.FLOOR))
                s_hat = est["s_hat"]
            c_rules, c_plain = hist["rules"].centre(), hist["plain"].centre()
            scales = {"accel-5": shrink_to(1.0, s_hat, se_used, TAU_DEFAULT),
                      "oracle": s_true,
                      "hist-3-plain": (shrink_to(c_plain, s_hat, se_used, 0.03) if c_plain is not None
                                       else shrink_to(1.0, s_hat, se_used, TAU_DEFAULT))}
            for label, tau in (("hist-2", 0.02), ("hist-3", 0.03), ("hist-5", 0.05)):
                scales[label] = (shrink_to(c_rules, s_hat, se_used, tau) if c_rules is not None
                                 else shrink_to(1.0, s_hat, se_used, TAU_DEFAULT))
            res = {}
            for m in METHODS:
                T = cr.final_transform(att, st1, scales[m])
                hand, below = synth.truth_errors(smp, T)
                res[m] = {"scale_err": scales[m] / s_true - 1.0, "overlap": synth.overlap_rms(smp, T),
                          "hand": hand, "below": below}
            ok = eligible(s_hat, se_used)
            if ok:
                for h in hist.values():
                    h.add(s_hat, se_used)
            rows.append({"night": night, "k": k, "s_true": s_true, "s_hat": s_hat, "se_used": se_used,
                         "centre": c_rules, "centre_plain": c_plain, "eligible": ok, "methods": res})
    return {"scenario": si, "sequence": q, "rows": rows,
            "resets": hist["rules"].resets, "suspends": hist["rules"].suspends}


def table(results):
    out = []

    def agg(rows, m):
        se = np.array([r["methods"][m]["scale_err"] for r in rows])
        ov = np.array([r["methods"][m]["overlap"] for r in rows]) * 1e3
        bl = np.array([r["methods"][m]["below"] for r in rows]) * 1e3
        return f"{np.sqrt((se ** 2).mean()) * 100:5.2f}% {ov.mean():5.1f} {bl.mean():5.1f}"

    for si, (name, *_rest) in enumerate(SCENARIOS):
        seqs = [r for r in results if r["scenario"] == si]
        rows_all = [row for s in seqs for row in s["rows"]]
        rel = np.array([r["s_hat"] / r["s_true"] - 1 for r in rows_all if np.isfinite(r["se_used"])])
        se = np.array([r["se_used"] for r in rows_all if np.isfinite(r["se_used"])])
        used = [r for r in rows_all if r["night"] >= 1]
        out.append(f"\n## {name}: {len(seqs)} sequences, {len(rows_all)} attempts")
        out.append(f"s_hat / truth - 1: mean {rel.mean() * 100:+.2f}%, sd {rel.std() * 100:.2f}%; "
                   f"se_used median {np.median(se) * 100:.2f}% (10-90%: {np.percentile(se, 10) * 100:.2f}-"
                   f"{np.percentile(se, 90) * 100:.2f}%); eligible {sum(r['eligible'] for r in rows_all)}/{len(rows_all)}; "
                   f"nights 2-{NIGHTS} with a history centre {sum(r['centre'] is not None for r in used)}/{len(used)}")
        out.append(f"resets {sum(s['resets'] for s in seqs)}, suspensions {sum(s['suspends'] for s in seqs)}")
        groups = [(f"nights 2-{NIGHTS}", lambda r: r["night"] >= 1)]
        if not name.startswith("stable"):
            groups += [("nights 2-3 (before)", lambda r: r["night"] in (1, 2)),
                       ("change: 1st attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 0),
                       ("change: 2nd attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 1),
                       ("night 5", lambda r: r["night"] == CHANGE_NIGHT + 1),
                       ("nights 6-7", lambda r: r["night"] >= CHANGE_NIGHT + 2)]
        out.append("| group | " + " | ".join(METHODS) + " |")
        out.append("|---|" + "---|" * len(METHODS))
        for label, pred in groups:
            rows = [r for r in rows_all if pred(r)]
            out.append(f"| {label} ({len(rows)}) | " + " | ".join(agg(rows, m) for m in METHODS) + " |")
    out.append("\ncells: scale RMSE, mean post-completion RMS [mm], mean error 1 m below the hand [mm]")
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--sequences", type=int, default=24)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--json")
    a = ap.parse_args()
    jobs = [(si, q) for si in range(len(SCENARIOS)) for q in range(a.sequences)]
    with mp.Pool(a.workers) as pool:
        results = pool.map(sequence, jobs, chunksize=1)
    if a.json:
        with open(a.json, "w", encoding="utf-8") as fh:
            json.dump(results, fh, default=float)
    print(table(results))


if __name__ == "__main__":
    main()
