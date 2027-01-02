use std::fmt;

/// Provisional values from loss-estimation §11 and loss-estimation-multi §9.
/// Named fields match `--set`.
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
    pub runaway_rule: f64,
    pub runaway_far_move_m: f64,
    pub runaway_far_window_s: f64,
    pub runaway_return: f64,
    pub runaway_back_s: f64,
    pub runaway_resid_move_m: f64,
    pub guard_start: f64,
    pub ridge_slots: usize,
    pub ridge_refs: f64,
    pub ridge_hip: f64,
    pub ridge_mu: f64,
    pub ridge_tau_s: f64,
    pub ridge_solve_s: f64,
    pub ridge_ready_samples: u64,
    pub ridge_offset_tau_s: f64,
    pub ridge_range_margin: f64,
    pub turn_torso_deg: f64,
    pub turn_foot_deg: f64,
    pub turn_undecided_deg: f64,
    pub turn_select: f64,
    pub turn_ood: f64,
    pub ood_mix: f64,
    pub mix_gain: f64,
    pub mix_range: f64,
    pub mix_offset_tau_s: f64,
    pub mix_joint: f64,
    /// Allow the last tracked position to join the variance-based mixture (0 or 1).
    pub mix_hold: f64,
    /// Use the last sent torso only as an uncertain prediction input.
    pub torso_est: f64,
    /// Fit and blend the session-local leg model (0 or 1).
    pub leg: f64,
    pub resume_fix: f64,
    pub ref_guard_hmd_m: f64,
    pub ref_guard_jump_m: f64,
    pub ref_guard_s: f64,
    pub learn_guard: f64,
    /// 1 keeps the models through a long run of outliers and learns the poses
    /// after `outlier_reset_s`. 0 discards the models at that time.
    pub outlier_keep: f64,
    /// 1 solves the usable subsets again at the start of a loss.
    pub loss_solve: f64,
    /// 1 leaves out the time which the HMD spends away from the torso.
    pub torso_far: f64,
    pub torso_far_m: f64,
    /// 1 takes the floor from the learned poses of the trackers themselves.
    pub floor_self: f64,
    /// 1 leaves out a tracker which seems to resume at a wrong position.
    pub resume_guard: f64,
    pub resume_jump_m: f64,
    pub resume_side_m: f64,
    pub resume_hold_s: f64,
    /// 0 discards the learning in every state 3, as before.
    pub role_restart_s: f64,
    pub fit_watch: f64,
    pub fit_height_m: f64,
    pub fit_tilt_deg: f64,
    pub fit_yaw_deg: f64,
    pub fit_votes: u64,
    pub fit_stand_deg: f64,
    pub fit_gap_s: f64,
    pub fit_keep_samples: f64,
    pub part_torso_gap_m: f64,
    pub part_torso_below_m: f64,
    pub part_foot_max_m: f64,
    pub part_side_hmd_m: f64,
    pub part_side_gap_m: f64,
    pub part_side_level_m: f64,
    pub part_votes: u64,
    pub part_agree: f64,
    pub part_window: usize,
    pub prior: f64,
    pub prior_weight: f64,
    pub prior_check_samples: u64,
    pub prior_check_m: f64,
    /// 1 uses a prior before it is checked, and removes it if it does not fit.
    pub prior_early: f64,
    pub prior_watch_samples: u64,
    pub prior_watch_m: f64,
    pub prior_min_samples: u64,
    /// 1 replaces each part's record; 2 accumulates height bins by fit.
    pub prior_form: u64,
    pub prior_bin_cap: u64,
    pub prior_save_s: f64,
    pub prior_max_age_days: f64,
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
            runaway_rule: 1.0,
            runaway_far_move_m: 0.5,
            runaway_far_window_s: 2.0,
            runaway_return: 1.0,
            runaway_back_s: 4.0,
            runaway_resid_move_m: 0.5,
            guard_start: 1.0,
            ridge_slots: 4,
            ridge_refs: 0.0,
            ridge_hip: 1.0,
            ridge_mu: 0.0001,
            ridge_tau_s: 1800.0,
            ridge_solve_s: 10.0,
            ridge_ready_samples: 600,
            ridge_offset_tau_s: 3.0,
            ridge_range_margin: 0.1,
            turn_torso_deg: 5.0,
            turn_foot_deg: 10.0,
            turn_undecided_deg: 10.0,
            turn_select: 0.0,
            turn_ood: 2.0,
            ood_mix: 0.0,
            mix_gain: 0.3,
            mix_range: 0.1,
            mix_offset_tau_s: 1.0,
            mix_joint: 0.0,
            mix_hold: 1.0,
            torso_est: 0.0,
            leg: 0.0,
            resume_fix: 0.0,
            ref_guard_hmd_m: 2.5,
            ref_guard_jump_m: 0.2,
            ref_guard_s: 5.0,
            learn_guard: 1.0,
            outlier_keep: 0.0,
            loss_solve: 0.0,
            torso_far: 0.0,
            torso_far_m: 0.15,
            floor_self: 0.0,
            resume_guard: 0.0,
            resume_jump_m: 0.2,
            resume_side_m: 0.15,
            resume_hold_s: 1800.0,
            role_restart_s: 20.0,
            fit_watch: 0.0,
            fit_height_m: 0.03,
            fit_tilt_deg: 15.0,
            fit_yaw_deg: 30.0,
            fit_votes: 5,
            fit_stand_deg: 12.0,
            fit_gap_s: 5.0,
            fit_keep_samples: 600.0,
            part_torso_gap_m: 0.25,
            part_torso_below_m: 0.10,
            part_foot_max_m: 0.45,
            part_side_hmd_m: 1.0,
            part_side_gap_m: 0.10,
            part_side_level_m: 0.06,
            part_votes: 10,
            part_agree: 0.9,
            part_window: 60,
            prior: 1.0,
            prior_weight: 600.0,
            prior_check_samples: 100,
            prior_check_m: 0.10,
            prior_early: 0.0,
            prior_watch_samples: 300,
            prior_watch_m: 0.20,
            prior_min_samples: 18_000,
            prior_form: 1,
            prior_bin_cap: 3_000,
            prior_save_s: 600.0,
            prior_max_age_days: 30.0,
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
    /// Defaults for live and replayed tracking. Fixed evaluation classifiers
    /// keep using `Default` so their reference labels stay comparable.
    pub fn tracking_defaults() -> Self {
        Self {
            outlier_keep: 1.0,
            loss_solve: 1.0,
            prior_early: 1.0,
            torso_far: 1.0,
            floor_self: 1.0,
            resume_guard: 1.0,
            ..Self::default()
        }
    }

    pub(super) fn uses_loss_variance(&self) -> bool {
        self.ood_mix != 0.0 || self.leg == 1.0 || self.torso_est == 1.0
    }

    /// Whether any learning rule of unlearned-posture §3 is on.
    pub fn uses_learning_rules(&self) -> bool {
        [
            self.outlier_keep,
            self.loss_solve,
            self.prior_early,
            self.torso_far,
            self.floor_self,
            self.resume_guard,
        ]
        .contains(&1.0)
    }

    pub fn validate(&self) -> Result<(), ParameterError> {
        let positive = [
            self.mix_range,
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
            self.runaway_far_window_s,
            self.ridge_tau_s,
            self.ridge_solve_s,
            self.ref_guard_s,
            self.resume_hold_s,
            self.prior_weight,
            self.prior_check_m,
            self.prior_watch_m,
            self.prior_save_s,
            self.prior_max_age_days,
            self.fit_height_m,
            self.fit_tilt_deg,
            self.fit_yaw_deg,
        ];
        let nonnegative = [
            self.mix_gain,
            self.mix_offset_tau_s,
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
            self.runaway_far_move_m,
            self.runaway_back_s,
            self.runaway_resid_move_m,
            self.ridge_mu,
            self.ridge_range_margin,
            self.turn_torso_deg,
            self.turn_foot_deg,
            self.turn_undecided_deg,
            self.ref_guard_hmd_m,
            self.ref_guard_jump_m,
            self.role_restart_s,
            self.part_torso_gap_m,
            self.part_torso_below_m,
            self.part_foot_max_m,
            self.part_side_hmd_m,
            self.part_side_gap_m,
            self.part_side_level_m,
        ];
        if positive.into_iter().any(|v| !v.is_finite() || v <= 0.0)
            || nonnegative.into_iter().any(|v| !v.is_finite() || v < 0.0)
            || self.offset_tau_s.is_nan()
            || self.offset_tau_s < 0.0
            || self.ridge_offset_tau_s.is_nan()
            || self.ridge_offset_tau_s < 0.0
            || !(1..=4).contains(&self.ridge_slots)
            || self.ridge_ready_samples == 0
            || [
                self.mix_joint,
                self.mix_hold,
                self.torso_est,
                self.leg,
                self.turn_select,
                self.resume_fix,
                self.learn_guard,
                self.outlier_keep,
                self.loss_solve,
                self.prior_early,
                self.torso_far,
                self.floor_self,
                self.resume_guard,
                self.guard_start,
                self.runaway_return,
                self.ridge_refs,
                self.ridge_hip,
                self.prior,
                self.fit_watch,
            ]
            .into_iter()
            .any(|value| value != 0.0 && value != 1.0)
            || ![0.0, 1.0, 2.0].contains(&self.ood_mix)
            || self.mix_gain > 100.0
            || (self.mix_joint == 1.0 && self.ood_mix != 2.0)
            || (self.mix_hold == 0.0 && (self.ood_mix != 2.0 || self.mix_joint != 1.0))
            || (self.leg == 1.0 && self.fit_watch != 1.0)
            || ![0.0, 1.0, 2.0].contains(&self.turn_ood)
            || ![1.0, 2.0, 3.0].contains(&self.runaway_rule)
            || self.fit_votes == 0
            || !self.fit_gap_s.is_finite()
            || self.fit_gap_s < 1.0
            || !self.fit_stand_deg.is_finite()
            || !(0.0..=45.0).contains(&self.fit_stand_deg)
            || !self.fit_keep_samples.is_finite()
            || !(0.0..=18_000.0).contains(&self.fit_keep_samples)
            || self.part_votes == 0
            || !(0.0..=1.0).contains(&self.torso_far_m)
            || !(0.0..=2.0).contains(&self.resume_jump_m)
            || !(0.0..=2.0).contains(&self.resume_side_m)
            || self.prior_check_samples == 0
            || self.prior_watch_samples == 0
            || self.prior_min_samples == 0
            || ![1, 2].contains(&self.prior_form)
            || !(600..=18_000).contains(&self.prior_bin_cap)
            || (self.prior_form == 2 && self.fit_watch != 1.0)
            || self.part_window == 0
            || !self.part_agree.is_finite()
            || self.part_agree <= 0.0
            || self.part_agree > 1.0
            || [
                self.turn_torso_deg,
                self.turn_foot_deg,
                self.turn_undecided_deg,
            ]
            .into_iter()
            .any(|value| value > 180.0)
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
        } else if matches!(name, "ridge_slots" | "part_window") {
            let v = value.parse().map_err(|_| error())?;
            match name {
                "ridge_slots" => next.ridge_slots = v,
                _ => next.part_window = v,
            }
        } else if matches!(
            name,
            "ready_samples"
                | "ready_pairs"
                | "ridge_ready_samples"
                | "part_votes"
                | "fit_votes"
                | "prior_check_samples"
                | "prior_watch_samples"
                | "prior_min_samples"
                | "prior_form"
                | "prior_bin_cap"
        ) {
            let v = value.parse().map_err(|_| error())?;
            match name {
                "fit_votes" => next.fit_votes = v,
                "ready_samples" => next.ready_samples = v,
                "ready_pairs" => next.ready_pairs = v,
                "ridge_ready_samples" => next.ridge_ready_samples = v,
                "prior_check_samples" => next.prior_check_samples = v,
                "prior_watch_samples" => next.prior_watch_samples = v,
                "prior_min_samples" => next.prior_min_samples = v,
                "prior_form" => next.prior_form = v,
                "prior_bin_cap" => next.prior_bin_cap = v,
                _ => next.part_votes = v,
            }
        } else {
            let v = value.parse().map_err(|_| error())?;
            match name {
                "fit_watch" => next.fit_watch = v,
                "fit_height_m" => next.fit_height_m = v,
                "fit_tilt_deg" => next.fit_tilt_deg = v,
                "fit_yaw_deg" => next.fit_yaw_deg = v,
                "fit_stand_deg" => next.fit_stand_deg = v,
                "fit_gap_s" => next.fit_gap_s = v,
                "fit_keep_samples" => next.fit_keep_samples = v,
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
                "runaway_rule" => next.runaway_rule = v,
                "runaway_far_move_m" => next.runaway_far_move_m = v,
                "runaway_far_window_s" => next.runaway_far_window_s = v,
                "runaway_return" => next.runaway_return = v,
                "runaway_back_s" => next.runaway_back_s = v,
                "runaway_resid_move_m" => next.runaway_resid_move_m = v,
                "guard_start" => next.guard_start = v,
                "ridge_mu" => next.ridge_mu = v,
                "ridge_refs" => next.ridge_refs = v,
                "ridge_hip" => next.ridge_hip = v,
                "ridge_tau_s" => next.ridge_tau_s = v,
                "ridge_solve_s" => next.ridge_solve_s = v,
                "ridge_offset_tau_s" => next.ridge_offset_tau_s = v,
                "ridge_range_margin" => next.ridge_range_margin = v,
                "turn_deg" => {
                    next.turn_torso_deg = v;
                    next.turn_foot_deg = v;
                    next.turn_undecided_deg = v;
                }
                "turn_torso_deg" => next.turn_torso_deg = v,
                "turn_foot_deg" => next.turn_foot_deg = v,
                "turn_undecided_deg" => next.turn_undecided_deg = v,
                "turn_select" => next.turn_select = v,
                "turn_ood" => next.turn_ood = v,
                "ood_mix" => next.ood_mix = v,
                "mix_gain" => next.mix_gain = v,
                "mix_range" => next.mix_range = v,
                "mix_offset_tau_s" => next.mix_offset_tau_s = v,
                "mix_joint" => next.mix_joint = v,
                "mix_hold" => next.mix_hold = v,
                "torso_est" => next.torso_est = v,
                "leg" => next.leg = v,
                "resume_fix" => next.resume_fix = v,
                "ref_guard_hmd_m" => next.ref_guard_hmd_m = v,
                "ref_guard_jump_m" => next.ref_guard_jump_m = v,
                "ref_guard_s" => next.ref_guard_s = v,
                "learn_guard" => next.learn_guard = v,
                "outlier_keep" => next.outlier_keep = v,
                "loss_solve" => next.loss_solve = v,
                "torso_far" => next.torso_far = v,
                "torso_far_m" => next.torso_far_m = v,
                "floor_self" => next.floor_self = v,
                "resume_guard" => next.resume_guard = v,
                "resume_jump_m" => next.resume_jump_m = v,
                "resume_side_m" => next.resume_side_m = v,
                "resume_hold_s" => next.resume_hold_s = v,
                "role_restart_s" => next.role_restart_s = v,
                "part_torso_gap_m" => next.part_torso_gap_m = v,
                "part_torso_below_m" => next.part_torso_below_m = v,
                "part_foot_max_m" => next.part_foot_max_m = v,
                "part_side_hmd_m" => next.part_side_hmd_m = v,
                "part_side_gap_m" => next.part_side_gap_m = v,
                "part_side_level_m" => next.part_side_level_m = v,
                "part_agree" => next.part_agree = v,
                "prior" => next.prior = v,
                "prior_weight" => next.prior_weight = v,
                "prior_check_m" => next.prior_check_m = v,
                "prior_early" => next.prior_early = v,
                "prior_watch_m" => next.prior_watch_m = v,
                "prior_save_s" => next.prior_save_s = v,
                "prior_max_age_days" => next.prior_max_age_days = v,
                _ => return Err(error()),
            }
        }
        // Combination validity belongs to the completed option list, so
        // coupled options can be given in either order.
        let mut scalar_check = next.clone();
        scalar_check.mix_joint = 0.0;
        scalar_check.mix_hold = 1.0;
        scalar_check.torso_est = 0.0;
        scalar_check.leg = 0.0;
        if scalar_check.prior_form == 2 {
            scalar_check.fit_watch = 1.0;
        }
        scalar_check.validate()?;
        if [next.mix_joint, next.mix_hold, next.torso_est, next.leg]
            .into_iter()
            .any(|value| value != 0.0 && value != 1.0)
        {
            return Err(error());
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Params;

    #[test]
    fn prior_form_defaults_to_one_and_two_requires_fit_watch() {
        let mut params = Params::default();
        assert_eq!((params.prior_form, params.prior_bin_cap), (1, 3_000));
        params.set("prior_form", "2").unwrap();
        assert!(params.validate().is_err());
        params.set("fit_watch", "1").unwrap();
        assert!(params.validate().is_ok());
        for (name, value) in [
            ("prior_form", "3"),
            ("prior_bin_cap", "599"),
            ("prior_bin_cap", "18001"),
        ] {
            assert!(params.set(name, value).is_err());
        }
        assert_eq!((params.prior_form, params.prior_bin_cap), (2, 3_000));
    }

    #[test]
    fn experimental_defaults_match_the_design() {
        let params = Params::default();
        assert_eq!(params.ridge_slots, 4);
        assert_eq!(params.ridge_ready_samples, 600);
        assert_eq!(params.ridge_mu, 0.0001);
        assert_eq!(params.ridge_tau_s, 1800.0);
        assert_eq!(params.ridge_solve_s, 10.0);
        assert_eq!(params.ridge_offset_tau_s, 3.0);
        assert_eq!(params.ridge_range_margin, 0.1);
        assert_eq!(
            (
                params.turn_torso_deg,
                params.turn_foot_deg,
                params.turn_undecided_deg
            ),
            (5.0, 10.0, 10.0)
        );
        assert_eq!(params.turn_select, 0.0);
        assert_eq!(params.turn_ood, 2.0);
        assert_eq!(params.resume_fix, 0.0);
        assert_eq!(params.ref_guard_hmd_m, 2.5);
        assert_eq!(params.ref_guard_jump_m, 0.2);
        assert_eq!(params.ref_guard_s, 5.0);
        assert_eq!(params.learn_guard, 1.0);
        assert!(params.validate().is_ok());
    }

    #[test]
    fn experimental_parameter_setters_accept_evaluation_values() {
        let mut params = Params::default();
        for (name, value) in [
            ("ridge_slots", "3"),
            ("ridge_ready_samples", "300"),
            ("ridge_mu", "0.0001"),
            ("ridge_tau_s", "3600"),
            ("ridge_solve_s", "5"),
            ("ridge_offset_tau_s", "0"),
            ("ridge_range_margin", "0.2"),
            ("turn_deg", "20"),
            ("ref_guard_hmd_m", "2.4"),
            ("ref_guard_jump_m", "0.4"),
            ("ref_guard_s", "2"),
        ] {
            assert!(params.set(name, value).is_ok(), "{name}");
        }
        assert_eq!(params.ridge_slots, 3);
        assert_eq!(params.ridge_ready_samples, 300);
        assert_eq!(params.ridge_mu, 0.0001);
        assert_eq!(params.ridge_tau_s, 3600.0);
        assert_eq!(params.ridge_solve_s, 5.0);
        assert_eq!(params.ridge_offset_tau_s, 0.0);
        assert_eq!(params.ridge_range_margin, 0.2);
        assert_eq!(
            (
                params.turn_torso_deg,
                params.turn_foot_deg,
                params.turn_undecided_deg
            ),
            (20.0, 20.0, 20.0)
        );
        assert_eq!(params.ref_guard_hmd_m, 2.4);
        assert_eq!(params.ref_guard_jump_m, 0.4);
        assert_eq!(params.ref_guard_s, 2.0);
    }

    #[test]
    fn invalid_experimental_updates_leave_every_parameter_unchanged() {
        let mut params = Params::default();
        for (name, value) in [
            ("ridge_slots", "0"),
            ("ridge_slots", "5"),
            ("ridge_slots", "2.5"),
            ("ridge_ready_samples", "0"),
            ("ridge_ready_samples", "-1"),
            ("ridge_mu", "-0.1"),
            ("ridge_mu", "NaN"),
            ("ridge_tau_s", "0"),
            ("ridge_tau_s", "inf"),
            ("ridge_solve_s", "-1"),
            ("ridge_offset_tau_s", "NaN"),
            ("ridge_offset_tau_s", "-inf"),
            ("ridge_range_margin", "-0.1"),
            ("turn_deg", "180.1"),
            ("turn_deg", "NaN"),
            ("ref_guard_hmd_m", "inf"),
            ("ref_guard_jump_m", "-1"),
            ("ref_guard_s", "0"),
            ("unknown_ridge_parameter", "1"),
        ] {
            let before = params.clone();
            assert!(params.set(name, value).is_err(), "{name}={value}");
            assert_eq!(params, before, "{name}={value}");
        }
    }

    #[test]
    fn turn_experiment_switches_accept_only_binary_values_atomically() {
        for name in [
            "turn_select",
            "resume_fix",
            "learn_guard",
            "ridge_refs",
            "ridge_hip",
        ] {
            let mut params = Params::default();
            for value in ["1", "0", "1.0", "0.0"] {
                params.set(name, value).unwrap();
            }
            for value in ["2", "0.5", "-1", "-0.5", "NaN", "inf", "-inf"] {
                let before = params.clone();
                assert!(params.set(name, value).is_err(), "{name}={value}");
                assert_eq!(params, before, "{name}={value}");
            }
            for invalid in [2.0, 0.5, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                let mut direct = Params::default();
                match name {
                    "turn_select" => direct.turn_select = invalid,
                    "ridge_refs" => direct.ridge_refs = invalid,
                    "ridge_hip" => direct.ridge_hip = invalid,
                    "resume_fix" => direct.resume_fix = invalid,
                    _ => direct.learn_guard = invalid,
                }
                assert!(direct.validate().is_err(), "{name}={invalid}");
            }
        }
    }

    #[test]
    fn learning_rules_default_to_the_earlier_behaviour_and_reject_other_values() {
        let defaults = Params::default();
        let switches = |p: &Params| {
            [
                p.outlier_keep,
                p.loss_solve,
                p.prior_early,
                p.torso_far,
                p.floor_self,
                p.resume_guard,
            ]
        };
        assert_eq!(switches(&defaults), [0.0; 6]);
        assert_eq!(
            (
                defaults.prior_watch_samples,
                defaults.prior_watch_m,
                defaults.torso_far_m,
                defaults.resume_jump_m
            ),
            (300, 0.20, 0.15, 0.20)
        );
        assert_eq!(
            (defaults.resume_side_m, defaults.resume_hold_s),
            (0.15, 1800.0)
        );
        let mut p = defaults.clone();
        for name in [
            "outlier_keep",
            "loss_solve",
            "prior_early",
            "torso_far",
            "floor_self",
            "resume_guard",
        ] {
            for value in ["0", "1"] {
                p.set(name, value).unwrap();
            }
            for value in ["2", "0.5", "-1", "NaN", "inf", "on"] {
                let before = p.clone();
                assert!(p.set(name, value).is_err(), "{name}={value}");
                assert_eq!(p, before);
            }
        }
        assert_eq!(switches(&p), [1.0; 6]);
        assert!(!defaults.uses_learning_rules());
        for name in ["outlier_keep", "resume_guard"] {
            let mut p = defaults.clone();
            p.set(name, "1").unwrap();
            assert!(p.uses_learning_rules());
        }
        for (name, accepted, rejected) in [
            (
                "prior_watch_samples",
                ["1", "300"],
                ["0", "-1", "0.5", "NaN"],
            ),
            (
                "prior_watch_m",
                ["0.001", "0.35"],
                ["0", "-0.1", "NaN", "inf"],
            ),
            ("torso_far_m", ["0", "1"], ["-0.01", "1.01", "NaN", "inf"]),
            ("resume_jump_m", ["0", "2"], ["-0.01", "2.01", "NaN", "inf"]),
            (
                "resume_side_m",
                ["0.10", "0.20"],
                ["-0.01", "2.01", "NaN", "inf"],
            ),
            ("resume_hold_s", ["60", "1800"], ["0", "-1", "NaN", "inf"]),
        ] {
            for value in accepted {
                p.set(name, value).unwrap();
            }
            for value in rejected {
                let before = p.clone();
                assert!(p.set(name, value).is_err(), "{name}={value}");
                assert_eq!(p, before);
            }
        }
        assert_eq!(
            (
                p.prior_watch_samples,
                p.prior_watch_m,
                p.torso_far_m,
                p.resume_jump_m
            ),
            (300, 0.35, 1.0, 2.0)
        );
    }

    #[test]
    fn the_role_restart_window_accepts_zero_and_rejects_invalid_values() {
        let mut params = Params::default();
        assert_eq!(params.role_restart_s, 20.0);
        for (value, seconds) in [("0", 0.0), ("7.5", 7.5), ("20", 20.0)] {
            params.set("role_restart_s", value).unwrap();
            assert_eq!(params.role_restart_s, seconds);
        }
        for value in ["-1", "NaN", "inf", "-inf", "soon"] {
            let before = params.clone();
            assert!(params.set("role_restart_s", value).is_err(), "{value}");
            assert_eq!(params, before, "{value}");
        }
    }

    #[test]
    fn offset_infinity_remains_supported_for_deterministic_comparisons() {
        let mut params = Params::default();
        assert!(params.set("offset_tau_s", "inf").is_ok());
        assert!(params.set("ridge_offset_tau_s", "inf").is_ok());
        assert_eq!(params.offset_tau_s, f64::INFINITY);
        assert_eq!(params.ridge_offset_tau_s, f64::INFINITY);
    }

    #[test]
    fn parts_defaults_and_named_values_are_validated_atomically() {
        let p = Params::default();
        assert_eq!(
            (p.ridge_refs, p.ridge_hip, p.ridge_mu, p.turn_ood),
            (0.0, 1.0, 0.0001, 2.0)
        );
        assert_eq!((p.part_votes, p.part_agree, p.part_window), (10, 0.9, 60));
        for name in [
            "part_torso_gap_m",
            "part_torso_below_m",
            "part_foot_max_m",
            "part_side_hmd_m",
            "part_side_gap_m",
            "part_side_level_m",
        ] {
            let mut p = p.clone();
            p.set(name, "0.25").unwrap();
            for value in ["-1", "NaN", "inf", "-inf"] {
                let before = p.clone();
                assert!(p.set(name, value).is_err());
                assert_eq!(p, before);
            }
        }
        for (name, values) in [
            ("part_votes", ["0", "-1", "0.5", "NaN"]),
            ("part_window", ["0", "-1", "0.5", "NaN"]),
            ("part_agree", ["0", "1.1", "-0.5", "NaN"]),
        ] {
            let mut p = p.clone();
            for value in values {
                let before = p.clone();
                assert!(p.set(name, value).is_err());
                assert_eq!(p, before);
            }
        }
        let mut p = p;
        for (name, value) in [
            ("part_votes", "12"),
            ("part_window", "70"),
            ("part_agree", "0.95"),
        ] {
            p.set(name, value).unwrap();
        }
        assert_eq!((p.part_votes, p.part_window, p.part_agree), (12, 70, 0.95));
    }

    #[test]
    fn turn_ood_accepts_exactly_three_values() {
        let mut p = Params::default();
        for value in ["0", "1", "2", "2.0"] {
            p.set("turn_ood", value).unwrap();
        }
        for value in ["3", "0.5", "1.5", "-1", "NaN", "inf", "-inf"] {
            let before = p.clone();
            assert!(p.set("turn_ood", value).is_err());
            assert_eq!(p, before);
        }
    }

    #[test]
    fn prior_defaults_and_named_updates_match_the_design() {
        let mut p = Params::default();
        assert_eq!(p.prior, 1.0);
        assert_eq!(p.prior_weight, 600.0);
        assert_eq!(p.prior_check_samples, 100);
        assert_eq!(p.prior_check_m, 0.10);
        assert_eq!(p.prior_min_samples, 18_000);
        assert_eq!(p.prior_save_s, 600.0);
        assert_eq!(p.prior_max_age_days, 30.0);
        for (name, value) in [
            ("prior", "0"),
            ("prior_weight", "300"),
            ("prior_check_samples", "200"),
            ("prior_check_m", "0.15"),
            ("prior_min_samples", "600"),
            ("prior_save_s", "300"),
            ("prior_max_age_days", "10"),
        ] {
            p.set(name, value).unwrap();
        }
        assert_eq!(p.prior, 0.0);
        assert_eq!(p.prior_weight, 300.0);
        assert_eq!(p.prior_check_samples, 200);
        assert_eq!(p.prior_check_m, 0.15);
        assert_eq!(p.prior_min_samples, 600);
        assert_eq!(p.prior_save_s, 300.0);
        assert_eq!(p.prior_max_age_days, 10.0);
    }

    #[test]
    fn invalid_prior_updates_are_atomic() {
        let mut p = Params::default();
        for value in ["0", "1", "0.0", "1.0"] {
            p.set("prior", value).unwrap();
        }
        for value in ["2", "0.5", "-1", "NaN", "inf", "-inf"] {
            let before = p.clone();
            assert!(p.set("prior", value).is_err());
            assert_eq!(p, before);
        }
        for name in [
            "prior_weight",
            "prior_check_m",
            "prior_save_s",
            "prior_max_age_days",
        ] {
            for value in ["0", "-1", "NaN", "inf", "-inf"] {
                let before = p.clone();
                assert!(p.set(name, value).is_err(), "{name}={value}");
                assert_eq!(p, before);
            }
        }
        for name in ["prior_check_samples", "prior_min_samples"] {
            for value in ["0", "-1", "0.5", "NaN", "inf"] {
                let before = p.clone();
                assert!(p.set(name, value).is_err(), "{name}={value}");
                assert_eq!(p, before);
            }
        }
    }
}

#[cfg(test)]
mod mix_tests {
    use super::*;
    #[test]
    fn mix_parameters_validate_finite_ranges_and_final_combinations() {
        let p = Params::default();
        assert_eq!(
            [
                p.ood_mix,
                p.mix_gain,
                p.mix_range,
                p.mix_offset_tau_s,
                p.mix_joint,
                p.mix_hold,
            ],
            [0.0, 0.3, 0.1, 1.0, 0.0, 1.0]
        );
        for (name, value) in [
            ("ood_mix", "3"),
            ("mix_gain", "100.1"),
            ("mix_gain", "NaN"),
            ("mix_range", "0"),
            ("mix_offset_tau_s", "inf"),
            ("mix_joint", "2"),
            ("mix_hold", "2"),
        ] {
            assert!(Params::default().set(name, value).is_err(), "{name}");
        }
        for order in [false, true] {
            let mut p = Params::default();
            if order {
                p.set("ood_mix", "2").unwrap();
            }
            p.set("mix_joint", "1").unwrap();
            if !order {
                assert!(p.validate().is_err());
                p.set("ood_mix", "2").unwrap();
            }
            p.validate().unwrap();
            p.set("ood_mix", "1").unwrap();
            assert!(p.validate().is_err());
        }
    }

    #[test]
    fn disabling_hold_requires_the_joint_precision_mix_in_either_order() {
        for order in [false, true] {
            let mut p = Params::default();
            if order {
                p.set("ood_mix", "2").unwrap();
                p.set("mix_joint", "1").unwrap();
            }
            p.set("mix_hold", "0").unwrap();
            if !order {
                assert!(p.validate().is_err());
                p.set("ood_mix", "2").unwrap();
                assert!(p.validate().is_err());
                p.set("mix_joint", "1").unwrap();
            }
            assert!(p.validate().is_ok());
            p.set("ood_mix", "1").unwrap();
            assert!(p.validate().is_err());
        }
    }
}

#[cfg(test)]
mod torso_est_tests {
    use super::*;
    #[test]
    fn torso_est_defaults_off_validates_boolean_and_checks_the_final_combination() {
        assert_eq!(Params::default().torso_est, 0.0);
        for mode in [0.0, 1.0, 2.0] {
            let p = Params {
                torso_est: 1.0,
                ood_mix: mode,
                ..Params::default()
            };
            assert!(p.validate().is_ok());
        }
        for value in ["-1", "2", "NaN", "inf"] {
            assert!(Params::default().set("torso_est", value).is_err());
        }
        for first in [true, false] {
            let mut p = Params::default();
            if first {
                p.set("torso_est", "1").unwrap();
            }
            p.set("ood_mix", "2").unwrap();
            if !first {
                p.set("torso_est", "1").unwrap();
            }
            assert!(p.validate().is_ok());
        }
    }
}
