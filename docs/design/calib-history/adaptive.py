"""Scale history with an adaptive prior width (calib-history.md 3, the #1130 revision).

The centre is a Huber M-estimate of the history's s_hat values, each weighted by
1 / (se^2 + sigma_n^2).  The prior width is tau = max(tau_min, sqrt(sigma_n^2 + V_c)),
where V_c = 1 / sum(1 / (se^2 + sigma_n^2)) is the variance of the centre.  A new value
deviates when |s_hat - c| / sqrt(se^2 + tau^2) exceeds 2 (suspend once, reset after two in
the same direction).  A map change cue clears the history (the caller decides the cue).

This is a design reference in Python (numpy only), not a copy of the product code.  The
values below were fixed in calib-history.md before history_synth.py was run with them.
"""
import numpy as np

NIGHT_SD = 0.005      # 3.3: sigma_n, night-to-night sd of the true scale
MIN_SD = 0.01         # 3.3: tau_min, the lower bound of the width
LIMIT = 16            # 3.1: the newest 16 entries
MIN_ENTRIES = 3       # 3.3: at least 3 entries
HUBER_K = 1.5         # 3.3: Huber constant on (s_hat - c) / sqrt(se^2 + sigma_n^2)
DEV_Z = 2.0           # 3.4: |z| above 2 is a deviation
SCALE_RANGE = (0.85, 1.15)
MAX_SE_USED = 0.08


def huber_centre(values, ses, k=HUBER_K, night_sd=NIGHT_SD):
    """Weighted Huber M-estimate, started from the median (3.3 step 2)."""
    s = np.asarray(values, float)
    var = np.asarray(ses, float) ** 2 + night_sd ** 2
    c = float(np.median(s))
    for _ in range(100):
        r = np.abs(s - c) / np.sqrt(var)
        u = np.where(r <= k, 1.0, k / np.maximum(r, 1e-300))
        c_new = float((u * s / var).sum() / (u / var).sum())
        done = abs(c_new - c) <= 1e-12
        c = c_new
        if done:
            break
    return c


def prior_of(entries, night_sd=NIGHT_SD, min_sd=MIN_SD, limit=LIMIT, k=HUBER_K):
    """(centre, tau) of the newest `limit` entries, or None with fewer than 3."""
    recent = entries[-limit:]
    if len(recent) < MIN_ENTRIES:
        return None
    s = [e[0] for e in recent]
    se = [e[1] for e in recent]
    var = np.asarray(se, float) ** 2 + night_sd ** 2
    v_c = 1.0 / float((1.0 / var).sum())
    tau = max(min_sd, float(np.sqrt(night_sd ** 2 + v_c)))
    return huber_centre(s, se, k, night_sd), tau


class AdaptiveHistory:
    """3.3 and 3.4 of the #1130 revision: entries (s_hat, se_used, deviation sign)."""

    def __init__(self, night_sd=NIGHT_SD, min_sd=MIN_SD, limit=LIMIT, k=HUBER_K):
        self.night_sd, self.min_sd, self.limit, self.k = night_sd, min_sd, limit, k
        self.entries = []
        self.suspended = False
        self.resets = self.suspends = self.clears = 0

    def raw_prior(self):
        return prior_of(self.entries, self.night_sd, self.min_sd, self.limit, self.k)

    def prior(self):
        """(centre, tau) to use, or None for the default prior (too few, suspended)."""
        if self.suspended:
            return None
        return self.raw_prior()

    def clear(self):
        self.entries = []
        self.suspended = False
        self.clears += 1

    def add(self, s_hat, se_used):
        """Returns (z or None, deviation sign, reset)."""
        raw = self.raw_prior()
        z, sign = None, 0
        if raw is not None:
            c, tau = raw
            z = (s_hat - c) / float(np.hypot(se_used, tau))
            if abs(z) > DEV_Z:
                sign = 1 if z > 0 else -1
        reset = bool(sign and self.entries and self.entries[-1][2] == sign)
        if reset:
            self.entries = [self.entries[-1], (s_hat, se_used, sign)]
            self.suspended = False
            self.resets += 1
        else:
            self.entries.append((s_hat, se_used, sign))
            self.suspended = bool(sign)
            self.suspends += bool(sign)
        self.entries = self.entries[-self.limit:]
        return z, sign, reset


def shrink_to(centre, s_hat, se_used, tau):
    w = tau ** 2 / (tau ** 2 + se_used ** 2)
    return centre + w * (s_hat - centre)
