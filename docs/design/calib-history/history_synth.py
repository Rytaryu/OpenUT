"""Synthetic check of the scale prior built from figure-eight estimates (calib-history.md 5.2).

A sequence is a number of nights with two calibrations each.  Every calibration is a
synthetic attempt of ../calib-accel/synth.py whose true scale is the night's scale.  The
methods differ only in the prior of the acceleration-term estimate (calib-staged.md 10.3):

- accel-5:      centre 1, tau 5% (the default since v0.1.3)
- hist-T:       centre from the history of figure-eight estimates (s_hat before shrinking,
                with scale_se_used) of the earlier attempts of the sequence, with the
                rules of calib-history.md 3 and tau = T
- hist-3-plain: the median of the last entries only (no deviation rule)
- hist:         the #1130 revision (adaptive.py): a Huber centre weighted by the standard
                errors, the width from the night-to-night sd and the error of the centre,
                and a map change cue that clears the history (the "map" scenarios)
- hist-carry:   #1326 (3.9): as hist, but the clear at the cue keeps the centre of the
                cleared history as one wide value (sd between maps 3%)
- carry-fixed:  #1326 (3.9), not adopted: as hist, but the clear keeps the centre with a
                fixed width of 3% until the new map has 3 entries
- oracle:       the true scale of the night (a lower bound)

The history never uses the post-completion interval (D-325).  The post-completion interval
of every attempt is used for scoring only (walkthrough.md 4.3.9, synth.overlap_rms).

The rule values below were fixed in calib-history.md before this script was run; they
were not chosen from its output.  The same holds for the values of adaptive.py (#1130, #1326).

Usage: python3 -I history_synth.py [--sequences N] [--workers W] [--json FILE] [--scenarios I,J]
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

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import adaptive as ad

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
CHANGE_NIGHT = 3            # 0-based: the environment changes before the 4th night

SCENARIOS = [
    # name, scale before, scale after the change, acceleration coefficient c [s^2],
    # night-to-night sd of the true scale, map change cue at the first attempt after the change
    # 12/15 (5.2): night sd 1.7% (findings-2026-12-14-night 4.3); the change has no cue
    ("stable 1.07", 1.07, 1.07, 0.0025, 0.017, False),
    ("stable 1.00", 1.00, 1.00, 0.0, 0.017, False),
    ("1.07 -> 1.00", 1.07, 1.00, 0.0025, 0.017, False),
    ("1.00 -> 1.07", 1.00, 1.07, 0.0025, 0.017, False),
    # #1130 (5.2): night sd 0.5% (#1130 body); a change with the cue (map rebuilt) or without
    ("stable 1.07 n0.5", 1.07, 1.07, 0.0025, 0.005, False),
    ("stable 1.00 n0.5", 1.00, 1.00, 0.0, 0.005, False),
    ("1.07 -> 1.00 map n0.5", 1.07, 1.00, 0.0025, 0.005, True),
    ("1.07 -> 1.00 scale n0.5", 1.07, 1.00, 0.0025, 0.005, False),
    ("1.00 -> 1.07 map n0.5", 1.00, 1.07, 0.0025, 0.005, True),
    ("1.00 -> 1.07 scale n0.5", 1.00, 1.07, 0.0025, 0.005, False),
    # #1326 (5.5): the map is rebuilt; the scale after it is the scale before times
    # (1 + sd * normal), drawn per sequence ("random", sd)
    ("1.045 -> random 2% map n0.5", 1.045, ("random", 0.02), 0.0025, 0.005, True),
    ("1.045 -> random 4% map n0.5", 1.045, ("random", 0.04), 0.0025, 0.005, True),
    ("1.00 -> random 2% map n0.5", 1.00, ("random", 0.02), 0.0025, 0.005, True),
]
METHODS = ["accel-5", "hist-2", "hist-3", "hist-5", "hist-3-plain", "hist", "hist-carry",
           "carry-fixed", "oracle"]
CARRY_FIXED_SD = 0.03       # 3.9: the width of the form that was not adopted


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
    name, s_before, s_after, coef, night_sd, cue = SCENARIOS[si]
    rng_night = np.random.RandomState(20261215 + 100000 * si + 1000 * q)
    if isinstance(s_after, tuple):
        # a stream of its own, so that the earlier scenarios keep their numbers
        rng_map = np.random.RandomState(20261229 + 100000 * si + 1000 * q)
        s_after = s_before * (1.0 + s_after[1] * rng_map.normal())
    hist = {"rules": History(True), "plain": History(False)}
    adaptive = ad.AdaptiveHistory()
    carrying = ad.AdaptiveHistory()
    fixed = None                # carry-fixed: the centre kept at the clear
    rows = []
    for night in range(NIGHTS):
        base = s_after if night >= CHANGE_NIGHT else s_before
        s_true = base * (1.0 + night_sd * rng_night.normal())
        for k in range(PER_NIGHT):
            map_changed = cue and night == CHANGE_NIGHT and k == 0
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
            p_adaptive = None if map_changed else adaptive.prior()
            scales["hist"] = (shrink_to(p_adaptive[0], s_hat, se_used, p_adaptive[1]) if p_adaptive is not None
                              else shrink_to(1.0, s_hat, se_used, TAU_DEFAULT))
            if map_changed:
                # 3.9: the first attempt on the new map already uses the carried centre
                raw = adaptive.raw_prior()
                fixed = raw[0] if raw is not None else None
                carrying.clear(carry=True)
            p_carry = carrying.prior()
            scales["hist-carry"] = (shrink_to(p_carry[0], s_hat, se_used, p_carry[1]) if p_carry is not None
                                    else shrink_to(1.0, s_hat, se_used, TAU_DEFAULT))
            scales["carry-fixed"] = (shrink_to(fixed, s_hat, se_used, CARRY_FIXED_SD)
                                     if fixed is not None and (map_changed or len(adaptive.entries) < 3)
                                     else scales["hist"])
            res = {}
            for m in METHODS:
                T = cr.final_transform(att, st1, scales[m])
                hand, below = synth.truth_errors(smp, T)
                res[m] = {"scale_err": scales[m] / s_true - 1.0, "overlap": synth.overlap_rms(smp, T),
                          "hand": hand, "below": below}
            ok = eligible(s_hat, se_used)
            if map_changed:
                adaptive.clear()
            if ok:
                for h in hist.values():
                    h.add(s_hat, se_used)
                adaptive.add(s_hat, se_used)
                carrying.add(s_hat, se_used)
            rows.append({"night": night, "k": k, "s_true": s_true, "s_hat": s_hat, "se_used": se_used,
                         "centre": c_rules, "centre_plain": c_plain, "eligible": ok, "methods": res,
                         "adaptive_prior": p_adaptive})
    return {"scenario": si, "sequence": q, "rows": rows,
            "resets": hist["rules"].resets, "suspends": hist["rules"].suspends,
            "adaptive_resets": adaptive.resets, "adaptive_suspends": adaptive.suspends}


def stability(seqs, m):
    """Mean over sequences: sd of the used scale, mean |successive difference| (nights 2-7)."""
    sds, diffs = [], []
    for s in seqs:
        v = np.array([r["methods"][m]["scale_err"] + 1.0 for r in s["rows"] if r["night"] >= 1])
        v = v * np.array([r["s_true"] for r in s["rows"] if r["night"] >= 1])
        sds.append(v.std(ddof=1))
        diffs.append(np.abs(np.diff(v)).mean())
    return f"{np.mean(sds) * 100:4.2f}% {np.mean(diffs) * 100:4.2f}%"


def step_after_map(seqs, m):
    """Mean |difference| of the used scale between the first two attempts on the new map."""
    pick = [[r["methods"][m]["scale_err"] * r["s_true"] + r["s_true"] for r in s["rows"]
             if r["night"] == CHANGE_NIGHT] for s in seqs]
    return f"{np.mean([abs(b - a) for a, b in pick]) * 100:4.2f}%"


def table(results, scenarios):
    out = []

    def agg(rows, m):
        se = np.array([r["methods"][m]["scale_err"] for r in rows])
        ov = np.array([r["methods"][m]["overlap"] for r in rows]) * 1e3
        bl = np.array([r["methods"][m]["below"] for r in rows]) * 1e3
        return f"{np.sqrt((se ** 2).mean()) * 100:5.2f}% {ov.mean():5.1f} {bl.mean():5.1f}"

    for si in scenarios:
        name = SCENARIOS[si][0]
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
        out.append(f"resets {sum(s['resets'] for s in seqs)}, suspensions {sum(s['suspends'] for s in seqs)}; "
                   f"hist: resets {sum(s['adaptive_resets'] for s in seqs)}, suspensions "
                   f"{sum(s['adaptive_suspends'] for s in seqs)}, nights 2-{NIGHTS} with a centre "
                   f"{sum(r['adaptive_prior'] is not None for r in used)}/{len(used)}")
        groups = [(f"nights 2-{NIGHTS}", lambda r: r["night"] >= 1)]
        if name.startswith("stable"):
            out.append("used scale, nights 2-7 (sd within a sequence, mean |successive difference|): "
                       + ", ".join(f"{m} {stability(seqs, m)}" for m in METHODS if m != "oracle"))
        else:
            groups += [("nights 2-3 (before)", lambda r: r["night"] in (1, 2)),
                       ("change: 1st attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 0),
                       ("change: 2nd attempt", lambda r: r["night"] == CHANGE_NIGHT and r["k"] == 1),
                       ("night 5", lambda r: r["night"] == CHANGE_NIGHT + 1),
                       ("nights 6-7", lambda r: r["night"] >= CHANGE_NIGHT + 2)]
            out.append("used scale, mean |difference| of the first two attempts after the change: "
                       + ", ".join(f"{m} {step_after_map(seqs, m)}" for m in METHODS if m != "oracle"))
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
    ap.add_argument("--scenarios", help="comma-separated scenario indices (default: all)")
    a = ap.parse_args()
    scenarios = ([int(x) for x in a.scenarios.split(",")] if a.scenarios
                 else list(range(len(SCENARIOS))))
    jobs = [(si, q) for si in scenarios for q in range(a.sequences)]
    with mp.Pool(a.workers) as pool:
        results = pool.map(sequence, jobs, chunksize=1)
    if a.json:
        with open(a.json, "w", encoding="utf-8") as fh:
            json.dump(results, fh, default=float)
    print(table(results, scenarios))


if __name__ == "__main__":
    main()
