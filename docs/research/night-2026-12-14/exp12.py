"""Prior of the scale centred on earlier nights' figure-eight estimates (findings-2026-12-14-night.md, 4.5)

exp11.py took the centre of the prior from the scales fitted on post-completion intervals, which exist
only when the user keeps the tracker and the controller together after completion.  Here the centre
comes from what every completed attempt already has: the acceleration-term estimate of the eight
seconds of the figure-eight itself (s_hat, before shrinking) and its standard error.  Only attempts of
earlier nights are used ("causal").  The post-completion intervals are used for scoring only.

usage: exp12.py <attempt folder> [<shortest post-completion interval in seconds; default 8>]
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
    out = [r for r in exp1.run(exp3.load(dirpath), verbose=False) if r["att"].raw.get("end") == "completed"]
    for r in out:
        r["night"] = night(r["att"])
        r["ref"] = None
        att = r["att"]
        if att.after:
            iv = exp1.overlap_interval(att, r["recorded"])
            if iv[1] - iv[0] >= MIN_INTERVAL:
                S = exp2.after_samples(att, iv, r["recorded"]["dp"])
                r["interval"] = iv
                r["ref"] = exp2.free_fit(S, False)["scale"]
    nights = sorted({r["night"] for r in out})
    print("night: completed attempts | figure-eight s_hat (accel, before shrinking) | median | post-completion scales (scoring only)")
    for n in nights:
        rows = [r for r in out if r["night"] == n]
        s = [r["accel"]["s_hat"] for r in rows]
        ref = [r["ref"] for r in rows if r["ref"] is not None]
        print(f"  {n}: {len(rows)} | " + " ".join(f"{x:.3f}" for x in s) + f" | {np.median(s):.3f} | " + " ".join(f"{x:.3f}" for x in ref))
    s_all = np.array([r["accel"]["s_hat"] for r in out])
    se_all = np.array([r["accel"]["se_used"] for r in out])
    print(f"all {len(out)} completed attempts: s_hat mean {s_all.mean():.3f} sd {s_all.std(ddof=1):.3f}; se_used median {np.median(se_all) * 100:.1f}%")

    def earlier(r, last=None):
        v = [x for x in out if x["night"] < r["night"]]
        return v[-last:] if last else v

    def centre_eight(r, how, last=None):
        v = earlier(r, last)
        if not v:
            return None
        s = np.array([x["accel"]["s_hat"] for x in v])
        if how == "median":
            return float(np.median(s))
        w = 1.0 / np.array([x["accel"]["se_used"] for x in v]) ** 2
        return float((w * s).sum() / w.sum())

    def centre_after(r):
        v = [x["ref"] for x in out if x["night"] < r["night"] and x["ref"] is not None]
        return float(np.median(v)) if v else None

    scored = [r for r in out if r["ref"] is not None]

    def score(r, scale):
        T = exp1.final_static(r["att"], r["times"], r["st1"], scale)
        return exp1.evaluate(r["att"], T, r["interval"])["rms"] * 1e3

    def with_centre(get, tau):
        def f(r):
            c = get(r)
            a = r["accel"]
            if c is None:
                return shrink_to(1.0, a["s_hat"], a["se_used"], 0.05)
            return shrink_to(c, a["s_hat"], a["se_used"], tau)
        return f

    methods = [("centre 1, sd 5% (product)", with_centre(lambda r: 1.0, 0.05)),
               ("no prior", lambda r: r["accel"]["s_hat"])]
    for tau in (0.02, 0.03, 0.05):
        methods.append((f"eight median, all earlier, sd {tau * 100:.0f}%", with_centre(lambda r: centre_eight(r, "median"), tau)))
    for tau in (0.02, 0.03, 0.05):
        methods.append((f"eight inv-var mean, all earlier, sd {tau * 100:.0f}%", with_centre(lambda r: centre_eight(r, "ivw"), tau)))
    for last in (5, 10):
        methods.append((f"eight median, last {last}, sd 3%", with_centre(lambda r, last=last: centre_eight(r, "median", last), 0.03)))
        methods.append((f"eight inv-var mean, last {last}, sd 3%", with_centre(lambda r, last=last: centre_eight(r, "ivw", last), 0.03)))
    methods.append(("post-completion median, sd 3% (exp11)", with_centre(centre_after, 0.03)))

    print("\ncentres seen by each scored attempt (" + " ".join(r["night"] for r in scored) + ")")
    for name, get in (("eight median", lambda r: centre_eight(r, "median")), ("eight inv-var mean", lambda r: centre_eight(r, "ivw")),
                      ("eight median, last 5", lambda r: centre_eight(r, "median", 5)), ("post-completion median", centre_after),
                      ("post-completion scale of the attempt", lambda r: r["ref"])):
        print(f"{name:38s} " + " ".join("  -  " if get(r) is None else f"{get(r):.3f}" for r in scored))

    print("\n== same-attempt RMS mm on the post-completion interval (grip refit)")
    first = nights[0]
    for name, f in methods:
        v = np.array([score(r, f(r)) for r in scored])
        later = np.array([x for x, r in zip(v, scored) if r["night"] != first])
        print(f"{name:40s} " + " ".join(f"{x:5.1f}" for x in v) + f" | mean {v.mean():5.1f} | without the first night {later.mean():5.1f}")


if __name__ == "__main__":
    main(sys.argv[1])
