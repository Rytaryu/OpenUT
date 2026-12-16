use std::fmt;

/// Provisional values from loss-estimation §11. Named fields match `--set`.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub sample_hz: f64,
    pub settle_s: f64,
    pub ref_max_age_ms: f64,
    pub fit_tau_s: f64,
    pub ridge: f64,
    pub horizon_s: [f64; 2],
    pub score_tau_s: f64,
    pub ready_samples: u64,
    pub ready_pairs: u64,
    pub use_max_m: f64,
    pub outlier_m: f64,
    pub outlier_sigma: f64,
    pub outlier_reset_s: f64,
    pub start_m: f64,
    pub start_sigma: f64,
    pub fix_speed_m_s: f64,
    pub offset_tau_s: f64,
    pub floor_margin_m: f64,
    pub ref_max_m: f64,
    pub max_speed_m_s: f64,
    pub blend_speed_m_s: f64,
    pub blend_min_s: f64,
    pub blend_max_s: f64,
    pub runaway_m: f64,
    pub runaway_sigma: f64,
    pub runaway_hold_s: f64,
    pub runaway_ref_speed_m_s: f64,
    pub runaway_end_s: f64,
    pub runaway_max_s: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            sample_hz: 10.0,
            settle_s: 1.0,
            ref_max_age_ms: 100.0,
            fit_tau_s: 600.0,
            ridge: 0.001,
            horizon_s: [3.0, 30.0],
            score_tau_s: 600.0,
            ready_samples: 600,
            ready_pairs: 300,
            use_max_m: 0.15,
            outlier_m: 0.5,
            outlier_sigma: 5.0,
            outlier_reset_s: 10.0,
            start_m: 0.4,
            start_sigma: 4.0,
            fix_speed_m_s: 1.0,
            offset_tau_s: 10.0,
            floor_margin_m: 0.05,
            ref_max_m: 2.0,
            max_speed_m_s: 4.0,
            blend_speed_m_s: 1.5,
            blend_min_s: 0.1,
            blend_max_s: 1.0,
            runaway_m: 0.5,
            runaway_sigma: 5.0,
            runaway_hold_s: 0.3,
            runaway_ref_speed_m_s: 0.5,
            runaway_end_s: 1.0,
            runaway_max_s: 10.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterError(pub String);
impl fmt::Display for ParameterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for ParameterError {}

impl Params {
    pub fn validate(&self) -> Result<(), ParameterError> {
        let positive = [
            self.sample_hz,
            self.ref_max_age_ms,
            self.fit_tau_s,
            self.score_tau_s,
            self.horizon_s[0],
            self.horizon_s[1],
            self.outlier_reset_s,
            self.fix_speed_m_s,
            self.ref_max_m,
            self.max_speed_m_s,
            self.blend_speed_m_s,
            self.blend_min_s,
            self.blend_max_s,
            self.runaway_hold_s,
            self.runaway_end_s,
            self.runaway_max_s,
        ];
        let nonnegative = [
            self.settle_s,
            self.ridge,
            self.use_max_m,
            self.outlier_m,
            self.outlier_sigma,
            self.start_m,
            self.start_sigma,
            self.floor_margin_m,
            self.runaway_m,
            self.runaway_sigma,
            self.runaway_ref_speed_m_s,
        ];
        if positive.into_iter().any(|v| !v.is_finite() || v <= 0.0)
            || nonnegative.into_iter().any(|v| !v.is_finite() || v < 0.0)
            || self.offset_tau_s.is_nan()
            || self.offset_tau_s < 0.0
            || self.blend_min_s > self.blend_max_s
            || self.horizon_s[0] > self.horizon_s[1]
            || self.ready_samples == 0
            || self.ready_pairs == 0
        {
            return Err(ParameterError("invalid estimation parameter".to_owned()));
        }
        Ok(())
    }

    /// Sets one documented parameter, rejecting unknown names and malformed
    /// values. `horizon_s` accepts the two comma-separated horizons.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), ParameterError> {
        let error = || ParameterError(format!("invalid estimation parameter: {name}"));
        let mut next = self.clone();
        if name == "horizon_s" {
            let Some((a, b)) = value.split_once(',') else {
                return Err(error());
            };
            next.horizon_s = [
                a.trim().parse().map_err(|_| error())?,
                b.trim().parse().map_err(|_| error())?,
            ];
        } else if name == "ready_samples" || name == "ready_pairs" {
            let v = value.parse().map_err(|_| error())?;
            if name == "ready_samples" {
                next.ready_samples = v;
            } else {
                next.ready_pairs = v;
            }
        } else {
            let v = value.parse().map_err(|_| error())?;
            match name {
                "sample_hz" => next.sample_hz = v,
                "settle_s" => next.settle_s = v,
                "ref_max_age_ms" => next.ref_max_age_ms = v,
                "fit_tau_s" => next.fit_tau_s = v,
                "ridge" => next.ridge = v,
                "score_tau_s" => next.score_tau_s = v,
                "use_max_m" => next.use_max_m = v,
                "outlier_m" => next.outlier_m = v,
                "outlier_sigma" => next.outlier_sigma = v,
                "outlier_reset_s" => next.outlier_reset_s = v,
                "start_m" => next.start_m = v,
                "start_sigma" => next.start_sigma = v,
                "fix_speed_m_s" => next.fix_speed_m_s = v,
                "offset_tau_s" => next.offset_tau_s = v,
                "floor_margin_m" => next.floor_margin_m = v,
                "ref_max_m" => next.ref_max_m = v,
                "max_speed_m_s" => next.max_speed_m_s = v,
                "blend_speed_m_s" => next.blend_speed_m_s = v,
                "blend_min_s" => next.blend_min_s = v,
                "blend_max_s" => next.blend_max_s = v,
                "runaway_m" => next.runaway_m = v,
                "runaway_sigma" => next.runaway_sigma = v,
                "runaway_hold_s" => next.runaway_hold_s = v,
                "runaway_ref_speed_m_s" => next.runaway_ref_speed_m_s = v,
                "runaway_end_s" => next.runaway_end_s = v,
                "runaway_max_s" => next.runaway_max_s = v,
                _ => return Err(error()),
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}
