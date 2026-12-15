"""Synthetic check of the scale prior built from post-completion scales (calib-history.md 6).

A sequence is a number of nights with two calibrations each.  Every calibration is a
synthetic attempt of ../calib-accel/synth.py whose true scale is the night's scale.  The
methods differ only in the prior of the acceleration-term estimate (calib-staged.md 10.3):

- accel-5:      centre 1, tau 5% (the default since v0.1.3)
- hist-T:       centre from the history of post-completion scales of the earlier attempts
                of the sequence, with the update rules of calib-history.md 3 and tau = T
- hist-3-plain: the median of the last entries only (no spread check, no deviation rule)
- oracle:       the true scale of the night (a lower bound)

The rule values below were fixed in calib-history.md before this script was run; they
were not chosen from its output.  Every attempt is scored on its own post-completion
interval (walkthrough.md 4.3.9, synth.overlap_rms), which the history of that attempt
never contains.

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
MIN_INTERVAL_S = 8.0
MAX_SE = 0.015
MIN_OFF_PIVOT_M = 0.05
MAX_RMS_M = 0.020
SCALE_RANGE = (0.85, 1.15)
HISTORY_LEN = 8
MIN_ENTRIES = 2
MAX_SPREAD = 0.03
DEVIATION = 0.03
TAU_DEFAULT = 0.05

NIGHTS = 5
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


def after_scale(smp, dp):
    """Free fit (theta, s, t, e) on the post-completion samples (calib-history.md 2)."""
    ct, pc, Rc, track = smp["after"]
    S = cr.pair(ct, pc, Rc, track, dp)
    if len(S) < 20:
        return None
    pm = cr.PosModel(S, scale=None)
    th = cr.argmin_angle(pm.cost, valid=lambda x: pm.free_scale(x) > 0)
    if th is None:
        return None
    sol = pm.solution(th)
    return {"scale": sol["scale"], "se": pm.hac(th) / sol["scale"], "rms": sol["rms"],
            "duration": float(S.t[-1] - S.t[0]), "off_pivot": synth.off_pivot(S.pt, S.Rt)}


def eligible(a):
    return (a is not None and a["duration"] >= MIN_INTERVAL_S and a["se"] <= MAX_SE
            and a["off_pivot"] >= MIN_OFF_PIVOT_M and a["rms"] <= MAX_RMS_M
            and SCALE_RANGE[0] <= a["scale"] <= SCALE_RANGE[1])


class History:
    """calib-history.md 3: entries, spread check, deviation (suspend, then reset)."""

    def __init__(self, rules=True):
        self.rules = rules
        self.entries = []           # (scale, deviation sign)
        self.suspended = False
        self.resets = self.suspends = 0

    def centre(self):
        v = [s for s, _ in self.entries]
        if len(v) < MIN_ENTRIES:
            return None
        if not self.rules:
            return float(np.median(v))
        if self.suspended:
            return None
        med = float(np.median(v))
        if 1.4826 * np.median(np.abs(np.array(v) / med - 1.0)) > MAX_SPREAD:
            return None
        return med

    def add(self, x):
        v = [s for s, _ in self.entries]
        sign = 0
        if self.rules and len(v) >= MIN_ENTRIES:
            c = float(np.median(v))
            if abs(x / c - 1.0) > DEVIATION:
                sign = 1 if x > c else -1
        if sign and self.entries and self.entries[-1][1] == sign:
            self.entries = [self.entries[-1], (x, sign)]
            self.suspended = False
            self.resets += 1
        else:
            self.entries.append((x, sign))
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
            a = after_scale(smp, st1["dp"])
            ok = eligible(a)
            if ok:
                for h in hist.values():
                    h.add(a["scale"])
            rows.append({"night": night, "k": k, "s_true": s_true, "s_hat": s_hat, "se_used": se_used,
                         "centre": c_rules, "centre_plain": c_plain, "after": a, "eligible": ok,
                         "methods": res})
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
        after = [row["after"] for row in rows_all if row["after"] is not None]
        out.append(f"\n## {name}: {len(seqs)} sequences, {len(rows_all)} attempts")
        out.append(f"post-completion scale / truth - 1: mean {np.mean([a['scale'] for a, r in zip(after, rows_all)]) :.4f} "
                   f"(rel err mean {np.mean([r['after']['scale'] / r['s_true'] - 1 for r in rows_all if r['after']]) * 100:+.2f}%, "
                   f"sd {np.std([r['after']['scale'] / r['s_true'] - 1 for r in rows_all if r['after']]) * 100:.2f}%), "
                   f"HAC se median {np.median([a['se'] for a in after]) * 100:.2f}%, "
                   f"eligible {sum(r['eligible'] for r in rows_all)}/{len(rows_all)}")
        out.append(f"resets {sum(s['resets'] for s in seqs)}, suspensions {sum(s['suspends'] for s in seqs)}")
        groups = [("nights 2-5", lambda r: r["night"] >= 1)]
        if name.startswith("stable"):
            groups.append(("nights 3-5", lambda r: r["night"] >= 2))
        else:
            groups += [("night 2-3 (before)", lambda r: r["night"] in (1, 2)),
                       ("change: 1st attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 0),
                       ("change: 2nd attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 1),
                       ("night 5", lambda r: r["night"] == CHANGE_NIGHT + 1)]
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
