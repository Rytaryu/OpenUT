"""Prior of the scale centred on earlier nights' post-completion scales (findings-2026-12-14-night.md, chapter 4)

The product shrinks the acceleration-term estimate towards 1 (prior sd 5%).  Here the centre of the
prior is replaced by the median of the scales fitted on the post-completion intervals of other
nights: only earlier nights ("causal"), or every other night ("leave one night out").  Each transform
is scored on the post-completion interval of its own attempt (grip refit), as in exp9.py.

usage: exp11.py <attempt folder> [<shortest post-completion interval in seconds; default 8>]
needs: numpy, scipy, and ../calib-accel-2026-12-10 (calibx.py, exp1.py, exp2.py, exp3.py)
Prints tables only (no positions)."""
import os
import sys
import datetime
import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calib-accel-2026-12-10"))
from calibx import *  # noqa: E402,F401,F403
import exp1  # noqa: E402
import exp2  # noqa: E402
import exp3  # noqa: E402

MIN_INTERVAL = float(sys.argv[2]) if len(sys.argv) > 2 else 8.0


def night(att):
    return datetime.datetime.fromtimestamp(att.started / 1e3, datetime.timezone.utc).strftime("%m-%d")


def shrink_to(centre, s_hat, se_used, tau):
    w = tau ** 2 / (tau ** 2 + se_used ** 2)
    return centre + w * (s_hat - centre)


def main(dirpath):
    out = exp1.run(exp3.load(dirpath), verbose=False)
    rows = []
    for r in out:
        att = r["att"]
        if not att.after:
            continue
        iv = exp1.overlap_interval(att, r["recorded"])
        if iv[1] - iv[0] < MIN_INTERVAL:
            continue
        S = exp2.after_samples(att, iv, r["recorded"]["dp"])
        ref = exp2.free_fit(S, False)
        r.update(interval=iv, ref=ref["scale"], ref_hac=ref["hac"], night=night(att))
        rows.append(r)
    nights = sorted({r["night"] for r in rows})
    print("night: attempts, post-completion scale (static fit on the interval)")
    for n in nights:
        v = [r["ref"] for r in rows if r["night"] == n]
        print(f"  {n}: {len(v)}  " + " ".join(f"{x:.3f}" for x in v) + f"  median {np.median(v):.3f}")
    allref = np.array([r["ref"] for r in rows])
    print(f"all {len(rows)} attempts: mean {allref.mean():.3f}  sd {allref.std(ddof=1):.3f}  min {allref.min():.3f}  max {allref.max():.3f}")
    night_sd = np.std([np.median([r['ref'] for r in rows if r['night'] == n]) for n in nights], ddof=1)
    print(f"sd of the night medians {night_sd:.3f}")

    def centre(r, mode):
        if mode == "causal":
            v = [x["ref"] for x in rows if x["night"] < r["night"]]
        else:
            v = [x["ref"] for x in rows if x["night"] != r["night"]]
        return float(np.median(v)) if v else None

    def score(r, scale):
        T = exp1.final_static(r["att"], r["times"], r["st1"], scale)
        return exp1.evaluate(r["att"], T, r["interval"])["rms"] * 1e3

    methods = [("recorded (product)", lambda r: None),
               ("accel, centre 1, sd 5%", lambda r: shrink_to(1.0, r["accel"]["s_hat"], r["accel"]["se_used"], 0.05)),
               ("accel, no prior", lambda r: r["accel"]["s_hat"])]
    for mode in ("causal", "leave-night-out"):
        for tau in (0.02, 0.03, 0.05):
            def f(r, mode=mode, tau=tau):
                c = centre(r, mode)
                if c is None:
                    return shrink_to(1.0, r["accel"]["s_hat"], r["accel"]["se_used"], 0.05)
                return shrink_to(c, r["accel"]["s_hat"], r["accel"]["se_used"], tau)
            methods.append((f"accel, centre {mode}, sd {tau * 100:.0f}%", f))
        methods.append((f"centre {mode} only (fixed)", lambda r, mode=mode: centre(r, mode) or 1.0))
    print("\n== same-attempt RMS mm on the post-completion interval (grip refit)")
    print("columns: attempts in time order (" + " ".join(r["night"] for r in rows) + ")")
    for name, f in methods:
        v = []
        for r in rows:
            s = f(r)
            v.append(exp1.evaluate(r["att"], r["recorded"], r["interval"])["rms"] * 1e3 if s is None else score(r, s))
        v = np.array(v)
        later = np.array([x for x, r in zip(v, rows) if r["night"] != nights[0]])
        print(f"{name:40s} " + " ".join(f"{x:5.1f}" for x in v) + f" | mean {v.mean():5.1f} | mean without the first night {later.mean():5.1f}")


if __name__ == "__main__":
    main(sys.argv[1])
