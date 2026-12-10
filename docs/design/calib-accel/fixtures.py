"""The two real attempt records in tests/fixtures/calib-attempts/ through calibref.py.

Usage (from the repository root): python3 -I docs/design/calib-accel/fixtures.py

The pair, the coarse offset and the counted controller samples are taken from the
record (diagnostics.pair and diagnostics.samples); the tracker samples are cut at
diagnostics.fit_started_at, as the product does.
"""
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import calibref as cr  # noqa: E402

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..")
FILES = ["2026-12-01-scale-out-of-range.json", "2026-12-01-grip-slipped.json"]


def counted_times(d):
    return np.array(sorted({cr._secs(s["at"]) for s in d["diagnostics"]["samples"]
                            if s["conditions"]["counted"]}))


def main():
    for name in FILES:
        d = cr.load_record(os.path.join(ROOT, "tests", "fixtures", "calib-attempts", name))
        pair = d["diagnostics"]["pair"]
        att = cr.record_attempt(d, pair["tracker"], pair["controller"], pair["offset_ms"],
                                counted_times(d), until=cr._secs(d["diagnostics"]["fit_started_at"]))
        st1 = cr.stage1(att)
        est = cr.stage2_both(att, st1)
        print(f"## {name}")
        print(f"samples {len(att.ct)}; stage 1: delta_p1 {st1['dp']} ms, delta_o1 {st1['do']} ms, "
              f"theta1 {np.degrees(st1['theta']):.3f} deg, position RMS {st1['rms'] * 1e3:.2f} mm")
        for kind in ("static", "accel"):
            e = est[kind]
            print(f"  {kind}: s_hat {e['s_hat']:.4f}, beta {e['beta'] * 1e3:.2f}e-3 s^2, n {e['n']}, "
                  f"RMS {e['rms'] * 1e3:.2f} mm, jackknife {e['jk'] * 100:.2f}% "
                  f"(theta and delta_p fixed {e['jk_fixed'] * 100:.2f}%), HAC {e['hac'] * 100:.2f}%")
            for label, tau in (("3%", 0.03), ("5%", 0.05), ("10%", 0.10)):
                s_post, w, se = cr.shrink(e["s_hat"], e["jk"], e["hac"], tau)
                T = cr.final_transform(att, st1, s_post)
                print(f"    tau {label}: se_used {se * 100:.2f}%, w {w:.3f}, s_post {s_post:.4f}, "
                      f"t {np.round(T['t'], 4).tolist()}")
        j = cr.joint(att, 0.03)
        print(f"  joint (tau 3%): s_hat {j['s_hat']:.4f}, s_post {j['scale']:.4f}, "
              f"theta {np.degrees(j['theta']):.3f} deg, delta_p {j['dp']} ms")


if __name__ == "__main__":
    main()
