"""Synthetic comparison of the scale estimators (calib-staged.md 10.9).

Usage: python3 -I compare_synth.py [--trials N] [--workers W] [--json FILE]
       [--motions hand,wide] [--scales 0.95,1.00,1.07] [--coefs 0,0.0025]
       [--start-method spawn|fork|forkserver]

Each trial is seeded by (condition, trial number), so the table does not depend on the
number of workers.  The default (100 trials per condition, 12 conditions) takes about
4 minutes on 4 cores.
"""
import argparse
import json
import multiprocessing as mp

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np

import calibref as cr
import synth

TAUS = (("3%", 0.03), ("5%", 0.05), ("10%", 0.10), ("none", None))


def trial(args):
    # The condition travels with the job, not through a module global: with the "spawn"
    # start method (the Windows default) a worker re-imports this module, so a list that
    # main() changed would not reach it.
    ci, k, (s0, c, motion) = args
    rng = np.random.RandomState(1000 * ci + k + 20261210)
    smp = synth.make_attempt(rng, s0, c, motion)
    att = smp["attempt"]
    st1 = cr.stage1(att)
    est = cr.stage2_both(att, st1)
    rows = {}

    def record(name, T, extra=None):
        hand, below = synth.truth_errors(smp, T)
        rows[name] = {"scale_err": T["scale"] - s0, "hand": hand, "below": below,
                      "overlap": synth.overlap_rms(smp, T), **(extra or {})}

    record("scale 1", cr.final_transform(att, st1, 1.0))
    j = cr.joint(att, 0.03)
    record("joint 3%", j, {"w": j["w"]})
    for kind in ("static", "accel"):
        e = est[kind]
        for label, tau in TAUS:
            if e["jk"] is None or not (e["s_hat"] > 0):
                s_post, w, se = 1.0, 0.0, None
            else:
                s_post, w, se = cr.shrink(e["s_hat"], e["jk"], e["hac"], tau)
            record(f"{kind} {label}", cr.final_transform(att, st1, s_post), {"w": w, "se_used": se})
            if kind == "accel" and label == "5%":
                record("accel 5% grip", cr.final_transform_grip(att, st1, s_post))
    return {
        "condition": ci, "trial": k, "off_pivot": smp["off_pivot"], "accel_rms": smp["accel_rms"],
        "dp1": st1["dp"], "delay_ms": smp["delay"] * 1e3, "rms1": st1["rms"],
        "rms_free": est["static"]["rms"],
        "theta1_err_deg": float(np.degrees(np.angle(np.exp(1j * (st1["theta"] - smp["truth"].theta))))),
        "estimators": {k_: {kk: (None if v is None else float(v)) for kk, v in e.items()}
                       for k_, e in est.items()},
        "methods": {name: {kk: (None if v is None else float(v)) for kk, v in r.items()}
                    for name, r in rows.items()},
    }


def summary(results, conditions):
    names = list(results[0]["methods"].keys())

    def agg(rs, name):
        m = [r["methods"][name] for r in rs]
        se = np.array([x["scale_err"] for x in m])
        return (np.sqrt((se ** 2).mean()) * 100, se.mean() * 100, np.mean([x["hand"] for x in m]) * 1e3,
                np.mean([x["below"] for x in m]) * 1e3, np.mean([x["overlap"] for x in m]) * 1e3)

    for ci, (s0, c, motion) in enumerate(conditions):
        rs = [r for r in results if r["condition"] == ci]
        if not rs:
            continue
        op = np.median([r["off_pivot"] for r in rs]) * 100
        ar = np.median([r["accel_rms"] for r in rs])
        st = [r["estimators"]["static"]["s_hat"] for r in rs]
        ac = [r["estimators"]["accel"]["s_hat"] for r in rs]
        be = np.array([r["estimators"]["accel"]["beta"] for r in rs]) * 1e3
        print(f"\n## motion {motion}, true scale {s0:.2f}, c {c * 1e3:.1f}e-3 s^2  "
              f"(trials {len(rs)}, off_pivot median {op:.1f} cm, accel rms median {ar:.2f} m/s^2)")
        print(f"s_hat mean: static {np.mean(st):.4f}, accel {np.mean(ac):.4f};  beta [1e-3 s^2] "
              f"mean {be.mean():.2f} sd {be.std():.2f} min {be.min():.2f} max {be.max():.2f}")
        print("| method | scale RMSE % | bias % | hand mm | 1 m below mm | after RMS mm |")
        print("|---|---|---|---|---|---|")
        for name in names:
            a = agg(rs, name)
            print(f"| {name} | {a[0]:.2f} | {a[1]:+.2f} | {a[2]:.1f} | {a[3]:.1f} | {a[4]:.1f} |")
    for title, pick in (("all conditions", lambda c: True),
                        ("c = 0", lambda c: c[1] == 0.0),
                        ("c = 2.5e-3", lambda c: c[1] > 0)):
        rs = [r for r in results if pick(conditions[r["condition"]])]
        if not rs:
            continue
        print(f"\n## pooled: {title} (trials {len(rs)})")
        print("| method | scale RMSE % | bias % | hand mm | 1 m below mm | after RMS mm |")
        print("|---|---|---|---|---|---|")
        for name in names:
            a = agg(rs, name)
            print(f"| {name} | {a[0]:.2f} | {a[1]:+.2f} | {a[2]:.1f} | {a[3]:.1f} | {a[4]:.1f} |")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--trials", type=int, default=100)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--json")
    ap.add_argument("--motions", default="hand,wide")
    ap.add_argument("--scales", default="0.95,1.00,1.07")
    ap.add_argument("--coefs", default="0,0.0025")
    ap.add_argument("--start-method", choices=("spawn", "fork", "forkserver"), default=None,
                    help="multiprocessing start method (default: the platform default)")
    args = ap.parse_args()
    conditions = [(float(s0), float(c), m) for m in args.motions.split(",")
                  for c in args.coefs.split(",") for s0 in args.scales.split(",")]
    jobs = [(ci, k, conditions[ci]) for ci in range(len(conditions)) for k in range(args.trials)]
    with mp.get_context(args.start_method).Pool(args.workers) as pool:
        results = pool.map(trial, jobs, chunksize=4)
    for r in results:
        s0, c, motion = conditions[r["condition"]]
        r["true_scale"], r["coef"], r["motion"] = s0, c, motion
    if args.json:
        with open(args.json, "w", encoding="utf-8") as fh:
            json.dump(results, fh)
    summary(results, conditions)


if __name__ == "__main__":
    main()
