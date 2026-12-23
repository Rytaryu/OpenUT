//! Select a representative from each axis group and check its fit.

use std::time::Duration;

use crate::{AxisGroup, AxisMap, Vec3};

use super::solve::{self, Candidate, CandidateError};
use super::{
    AxisChoice, AxisScore, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, FitError,
    RefinementDiagnostics, SamplePair, ScaleMode,
};

mod staged;

/// A fit that is complete now, or a scale-one fit awaiting its second tick.
#[derive(Debug)]
pub enum FigureEightFitStep {
    Complete(FigureEightFit),
    Pending(Box<PendingFigureEightFit>),
}

/// A second-stage solve with frozen samples and settings from the first stage.
#[derive(Debug)]
pub struct PendingFigureEightFit {
    pending: staged::StageTwoFit,
    config: FigureEightConfig,
    diagnostics: FigureEightDiagnostics,
}

impl PendingFigureEightFit {
    pub fn first_fit(&self) -> FigureEightFit {
        self.pending.first_fit()
    }

    /// The aligned, remapped mean from the frozen T1 samples, not a live collector.
    pub fn first_tracker_mean(&self) -> Option<Vec3> {
        self.pending.tracker_mean()
    }

    pub fn diagnostics(&self) -> &FigureEightDiagnostics {
        &self.diagnostics
    }

    /// The one permitted change at the T1/T2 boundary: replace only the scale
    /// prior and recompute its posterior from the already measured evidence.
    pub fn replace_scale_prior(&mut self, center: f64, sd: f64) -> Result<(), FitError> {
        if !center.is_finite() || !(0.85..=1.15).contains(&center) || !sd.is_finite() || sd < 0.0 {
            return Err(FitError::Unsolved);
        }
        let mut config = self.config.clone();
        config.scale_prior_center = center;
        config.scale_prior_sd = sd;
        self.pending
            .replace_scale_prior(&config, &mut self.diagnostics);
        self.config = config;
        Ok(())
    }

    /// Computes T2 from exactly the samples and settings that produced T1.
    pub fn finish(self) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
        let Self {
            pending,
            config,
            mut diagnostics,
        } = self;
        match staged::finish(pending, &config, &mut diagnostics) {
            Ok(refined) => finish_refined(refined, &config, diagnostics),
            Err(error) => (Err(error), diagnostics),
        }
    }
}

/// Selects an axis group from normalized, unclipped residuals and fitted scales.
pub fn choose_axis(scores: &[AxisScore], config: &FigureEightConfig) -> AxisChoice {
    let floor = config.axis_residual_floor;
    let threshold = config.min_axis_residual_ratio;
    if !(floor.is_finite() && floor > 0.0 && threshold.is_finite() && threshold >= 1.0) {
        return AxisChoice {
            decision: Err(FitError::Unsolved),
            residual_ratio: None,
            known_axis_mismatch: false,
        };
    }
    let known = config.known_axis_group;
    let preferred = best_score(scores, |group| known.is_none_or(|want| group == want));
    let Some(preferred) = preferred else {
        return AxisChoice {
            decision: Err(if known.is_some() {
                FitError::AxisConflict
            } else {
                FitError::AxisMismatch
            }),
            residual_ratio: None,
            known_axis_mismatch: known.is_some(),
        };
    };
    let winner = preferred.axis_map.group();
    let preferred_residual = preferred.residual.max(floor);
    let alternative =
        best_score(scores, |group| group != winner).map(|score| score.residual.max(floor));
    let residual_ratio =
        alternative.map(|other| (other / preferred_residual).clamp(f64::MIN_POSITIVE, f64::MAX));
    let mismatch = alternative.is_some_and(|other| {
        if known.is_some() {
            preferred_residual >= threshold * other
        } else {
            other < threshold * preferred_residual
        }
    });
    AxisChoice {
        decision: if mismatch {
            Err(if known.is_some() {
                FitError::AxisConflict
            } else {
                FitError::AxisMismatch
            })
        } else {
            Ok(winner.representative())
        },
        residual_ratio,
        known_axis_mismatch: mismatch && known.is_some(),
    }
}

fn best_score(scores: &[AxisScore], include: impl Fn(AxisGroup) -> bool) -> Option<AxisScore> {
    scores
        .iter()
        .copied()
        .filter(|score| {
            score.scale.is_finite()
                && score.scale > 0.0
                && score.residual.is_finite()
                && score.residual >= 0.0
                && include(score.axis_map.group())
        })
        .min_by(|a, b| {
            a.residual
                .total_cmp(&b.residual)
                .then(a.axis_map.group().cmp(&b.axis_map.group()))
        })
}

pub(super) fn figure_eight(
    center_samples: &[SamplePair],
    offsets: impl IntoIterator<Item = (i32, Vec<SamplePair>)>,
    config: &FigureEightConfig,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    let trackers: Vec<_> = center_samples.iter().map(|sample| sample.tracker).collect();
    let Some(off_pivot_rms_m) = solve::off_pivot_rms_m(&trackers) else {
        return (Err(FitError::Unsolved), FigureEightDiagnostics::default());
    };
    let scale_mode = if config.fix_scale {
        ScaleMode::FixedByConfig
    } else if off_pivot_rms_m < config.scale_observability_min_m {
        ScaleMode::FixedUnobservable
    } else {
        ScaleMode::Estimated
    };
    let mut diagnostics = FigureEightDiagnostics {
        scale_mode: Some(scale_mode),
        off_pivot_rms_m: Some(off_pivot_rms_m),
        ..FigureEightDiagnostics::default()
    };

    let mut has_non_positive = false;
    let mut best = None::<OffsetCandidate>;
    for (offset_ms, samples) in offsets {
        let mut axes = Vec::new();
        let mut known_unsolved = false;
        for axis in AxisMap::all().filter(|axis| *axis == axis.group().representative()) {
            match solve::solve(&samples, axis, scale_mode, config) {
                Ok(fit) => {
                    let j = (fit.position_rms_m / config.axis_position_unit_m)
                        .hypot(fit.orientation_spread_rad / config.axis_orientation_unit_rad);
                    if j.is_finite() {
                        axes.push((
                            AxisScore {
                                axis_map: axis,
                                residual: j,
                                scale: fit.calibration.scale,
                            },
                            fit,
                        ));
                    }
                }
                Err(CandidateError::Unsolved) => {
                    known_unsolved |= config.known_axis_group == Some(axis.group());
                }
                Err(CandidateError::NonPositiveScale) => {
                    has_non_positive |= config
                        .known_axis_group
                        .is_none_or(|group| axis.group() == group);
                }
            }
        }

        if let Some(candidate) =
            OffsetCandidate::new(offset_ms, samples.len(), axes, known_unsolved, config)
            && best
                .as_ref()
                .is_none_or(|best| candidate.rank() < best.rank())
        {
            best = Some(candidate);
        }
    }

    if let Some(best) = best {
        let fit = best.fit(scale_mode, off_pivot_rms_m);
        diagnostics.axis_scores = best.scores;
        diagnostics.fit = Some(fit);
        diagnostics.residual_ratio = best.choice.residual_ratio;
        diagnostics.known_axis_mismatch = best.choice.known_axis_mismatch;
        let outcome = best
            .choice
            .decision
            .and_then(|_| check_quality(fit, config));
        return (outcome, diagnostics);
    }

    diagnostics.known_axis_mismatch = has_non_positive && config.known_axis_group.is_some();
    let error = if has_non_positive {
        if config.known_axis_group.is_some() {
            FitError::AxisConflict
        } else {
            FitError::AxisMismatch
        }
    } else {
        FitError::Unsolved
    };
    (Err(error), diagnostics)
}

/// Refines only after the original coarse search has selected an axis group.
/// Its candidate scores, residual ratio, and axis rejection remain unchanged.
#[cfg(test)]
pub(super) fn figure_eight_refined(
    center_samples: &[SamplePair],
    offsets: impl IntoIterator<Item = (i32, Vec<SamplePair>)>,
    aligned: impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    figure_eight_refined_with_accel(center_samples, offsets, aligned, |_, _| None, config)
}

pub(super) fn figure_eight_refined_with_accel(
    center_samples: &[SamplePair],
    offsets: impl IntoIterator<Item = (i32, Vec<SamplePair>)>,
    aligned: impl Fn(i32) -> Vec<SamplePair>,
    acceleration: impl Fn(Duration, AxisMap) -> Option<Vec3>,
    config: &FigureEightConfig,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    let (step, diagnostics) =
        figure_eight_stage_one_with_accel(center_samples, offsets, aligned, acceleration, config);
    match step {
        Ok(FigureEightFitStep::Complete(fit)) => (Ok(fit), diagnostics),
        Ok(FigureEightFitStep::Pending(pending)) => pending.finish(),
        Err(error) => (Err(error), diagnostics),
    }
}

#[cfg(test)]
pub(super) fn figure_eight_stage_one(
    center_samples: &[SamplePair],
    offsets: impl IntoIterator<Item = (i32, Vec<SamplePair>)>,
    aligned: impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> (Result<FigureEightFitStep, FitError>, FigureEightDiagnostics) {
    figure_eight_stage_one_with_accel(center_samples, offsets, aligned, |_, _| None, config)
}

pub(super) fn figure_eight_stage_one_with_accel(
    center_samples: &[SamplePair],
    offsets: impl IntoIterator<Item = (i32, Vec<SamplePair>)>,
    aligned: impl Fn(i32) -> Vec<SamplePair>,
    acceleration: impl Fn(Duration, AxisMap) -> Option<Vec3>,
    config: &FigureEightConfig,
) -> (Result<FigureEightFitStep, FitError>, FigureEightDiagnostics) {
    let (outcome, mut diagnostics) = figure_eight(center_samples, offsets, config);
    diagnostics.scale_method = Some(config.scale_method);
    diagnostics.stage2_reference = Some(config.stage2_reference);
    if matches!(
        outcome,
        Err(FitError::AxisConflict | FitError::AxisMismatch | FitError::Unsolved)
    ) {
        return (outcome.map(FigureEightFitStep::Complete), diagnostics);
    }
    let Some(coarse) = diagnostics.fit else {
        return (outcome.map(FigureEightFitStep::Complete), diagnostics);
    };
    if !(config.theta_orientation_weight.is_finite()
        && config.theta_orientation_weight >= 0.0
        && config.axis_position_unit_m.is_finite()
        && config.axis_position_unit_m > 0.0
        && config.axis_orientation_unit_rad.is_finite()
        && config.axis_orientation_unit_rad > 0.0
        && config.fine_offset_ms >= 0
        && config.orientation_offset_ms >= 0
        && config.scale_se_max.is_finite()
        && config.scale_se_max >= 0.0
        && config.scale_jackknife_blocks >= 2
        && config.scale_prior_center.is_finite()
        && (0.85..=1.15).contains(&config.scale_prior_center)
        && config.scale_prior_sd.is_finite()
        && config.scale_prior_sd >= 0.0
        && config.scale_se_inflation.is_finite()
        && config.scale_se_inflation >= 1.0
        && config.scale_se_floor.is_finite()
        && config.scale_se_floor >= 0.0)
    {
        return (Err(FitError::Unsolved), diagnostics);
    }
    if config.scale_method == super::ScaleMethod::Staged {
        if !config.valid_acceleration_settings() {
            return (Err(FitError::Unsolved), diagnostics);
        }
        let first = match staged::begin(coarse, &aligned, &acceleration, config, &mut diagnostics) {
            Ok(first) => first,
            Err(error) => return (Err(error), diagnostics),
        };
        return match first {
            staged::StageOneFit::Complete(refined) => {
                let (outcome, diagnostics) = finish_refined(refined, config, diagnostics);
                (outcome.map(FigureEightFitStep::Complete), diagnostics)
            }
            staged::StageOneFit::Pending(pending) => (
                Ok(FigureEightFitStep::Pending(Box::new(
                    PendingFigureEightFit {
                        pending,
                        config: config.clone(),
                        diagnostics: diagnostics.clone(),
                    },
                ))),
                diagnostics,
            ),
        };
    }
    let Some(mut refined) = refine_selected(coarse, &aligned, config) else {
        return (Err(FitError::Unsolved), diagnostics);
    };
    if coarse.scale_mode == ScaleMode::Estimated {
        let scale_se = jackknife_scale_se(&refined, &aligned, config);
        diagnostics.scale_se = scale_se;
        let redo = if config.scale_prior_sd == 0.0 {
            imprecise_scale(scale_se, config.scale_se_max)
                .then_some((ScaleMode::FixedImprecise, 1.0))
        } else {
            diagnostics.scale_se_hac = solve::scale_se_hac(
                &refined.positions,
                refined.fit.axis_map,
                refined.fit.calibration.yaw_rad,
                config,
            );
            let posterior = scale_se
                .zip(diagnostics.scale_se_hac)
                .and_then(|(jackknife, hac)| {
                    shrink_scale(refined.fit.calibration.scale, jackknife, hac, config)
                });
            if let Some(posterior) = posterior {
                diagnostics.scale_se_used = Some(posterior.error);
                diagnostics.scale_weight = Some(posterior.weight);
                diagnostics.scale_post_sd = Some(posterior.sd);
                Some((ScaleMode::Shrunk, posterior.scale))
            } else {
                Some((ScaleMode::FixedImprecise, 1.0))
            }
        };
        if let Some((scale_mode, scale)) = redo {
            diagnostics.estimated_scale = Some(refined.fit.calibration.scale);
            // The posterior is determined once from the free fit. Refinement
            // changes offsets/yaw using this fixed value, never its evidence.
            let mut fixed = coarse;
            fixed.scale_mode = scale_mode;
            fixed.calibration.scale = scale;
            let Some(fixed) = refine_selected(fixed, &aligned, config) else {
                return (Err(FitError::Unsolved), diagnostics);
            };
            refined = fixed;
        }
    }
    let (outcome, diagnostics) = finish_refined(refined, config, diagnostics);
    (outcome.map(FigureEightFitStep::Complete), diagnostics)
}

fn finish_refined(
    refined: RefinedFit,
    config: &FigureEightConfig,
    mut diagnostics: FigureEightDiagnostics,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    diagnostics.fit = Some(refined.fit);
    diagnostics.scale_mode = Some(refined.fit.scale_mode);
    diagnostics.refinement = Some(refined.evidence);
    if let Some(tilt) = super::tilt::estimate(
        &refined.positions,
        &refined.orientations,
        refined.fit.axis_map,
        refined.fit.calibration.yaw_rad,
        config,
    ) {
        diagnostics.tilt_deg = Some(tilt.tilt_deg);
        diagnostics.tilt_up_x = Some(tilt.tilt_up_x);
        diagnostics.tilt_up_z = Some(tilt.tilt_up_z);
        diagnostics.tilt_orientation_spread_rad = Some(tilt.tilt_orientation_spread_rad);
        diagnostics.scale_tilt_removed = tilt.scale_tilt_removed;
    }
    let outcome = if config.scale_method == super::ScaleMethod::Staged {
        // Staged grip quality was decided at stage one, before the scale change.
        check_scale(refined.fit, config)
    } else {
        check_quality(refined.fit, config)
    };
    (outcome, diagnostics)
}

#[derive(Debug)]
struct RefinedFit {
    fit: FigureEightFit,
    evidence: RefinementDiagnostics,
    positions: Vec<SamplePair>,
    orientations: Vec<SamplePair>,
}

struct ScalePosterior {
    scale: f64,
    error: f64,
    weight: f64,
    sd: f64,
}

fn shrink_scale(
    estimated: f64,
    jackknife: f64,
    hac: f64,
    config: &FigureEightConfig,
) -> Option<ScalePosterior> {
    if !(estimated.is_finite()
        && estimated > 0.0
        && jackknife.is_finite()
        && jackknife >= 0.0
        && hac.is_finite()
        && hac >= 0.0)
    {
        return None;
    }
    let tau = config.scale_prior_sd;
    let error = (config.scale_se_inflation * jackknife.max(hac)).hypot(config.scale_se_floor);
    let magnitude = tau.max(error);
    if !error.is_finite() || magnitude <= 0.0 {
        return None;
    }
    let prior = tau / magnitude;
    let total = prior.hypot(error / magnitude);
    let weight = (prior / total).powi(2);
    let scale = config.scale_prior_center + weight * (estimated - config.scale_prior_center);
    let sd = tau.min(error) / total;
    [error, weight, scale, sd]
        .into_iter()
        .all(f64::is_finite)
        .then_some(ScalePosterior {
            scale,
            error,
            weight,
            sd,
        })
}

fn refine_selected(
    coarse: FigureEightFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> Option<RefinedFit> {
    let fixed_scale = if coarse.scale_mode == ScaleMode::Shrunk {
        coarse.calibration.scale
    } else {
        1.0
    };
    let (position_offset, positions, position_candidate) = best_position(
        coarse.axis_map,
        coarse.scale_mode,
        fixed_scale,
        coarse.offset_ms,
        config.fine_offset_ms,
        aligned,
        config,
    )?;
    let mut orientation_best = None;
    for offset in neighborhood(position_offset, config.orientation_offset_ms) {
        let samples = aligned(offset);
        let Some(cost) = solve::orientation_minimum(&samples, coarse.axis_map) else {
            continue;
        };
        let rank = (cost, offset.abs_diff(position_offset), offset);
        if orientation_best
            .as_ref()
            .is_none_or(|(best, _)| rank < *best)
        {
            orientation_best = Some((rank, samples));
        }
    }
    let ((.., orientation_offset), orientations) = orientation_best?;
    let candidate = solve::refine_at_scale(
        &positions,
        &orientations,
        coarse.axis_map,
        coarse.scale_mode,
        fixed_scale,
        config,
    )
    .ok()?;
    Some(RefinedFit {
        fit: fitted_candidate(coarse, candidate, position_offset, positions.len()),
        evidence: RefinementDiagnostics {
            position_offset_ms: position_offset,
            orientation_offset_ms: orientation_offset,
            theta_orientation_weight: config.theta_orientation_weight,
            position_only_yaw_rad: position_candidate.calibration.yaw_rad,
        },
        positions,
        orientations,
    })
}

fn best_position(
    axis: AxisMap,
    mode: ScaleMode,
    fixed_scale: f64,
    center: i32,
    width: i32,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> Option<(i32, Vec<SamplePair>, Candidate)> {
    let mut best = None;
    for offset in neighborhood(center, width) {
        let samples = aligned(offset);
        let Ok(candidate) = solve::solve_at_scale(&samples, axis, mode, fixed_scale, config) else {
            continue;
        };
        let rank = (candidate.position_rms_m, offset.abs_diff(center), offset);
        if best
            .as_ref()
            .is_none_or(|(previous, _, _)| rank < *previous)
        {
            best = Some((rank, samples, candidate));
        }
    }
    let ((.., offset), samples, candidate) = best?;
    Some((offset, samples, candidate))
}

fn fitted_candidate(
    mut fit: FigureEightFit,
    candidate: Candidate,
    position_offset: i32,
    samples: usize,
) -> FigureEightFit {
    fit.calibration = candidate.calibration;
    fit.offset_ms = position_offset;
    fit.sample_count = samples;
    fit.position_rms_m = candidate.position_rms_m;
    fit.orientation_spread_rad = candidate.orientation_spread_rad;
    fit.lever_arm_m = candidate.lever_arm_m;
    fit.lever_m = candidate.lever_arm_m.norm();
    fit.lever_se_m = candidate.lever_se_m;
    fit
}

fn jackknife_scale_se(
    full: &RefinedFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> Option<f64> {
    let blocks = config.scale_jackknife_blocks;
    let n = full.positions.len();
    if blocks < 2 || n < blocks {
        return None;
    }
    let block_size = n / blocks;
    let mut ids: Vec<_> = full
        .positions
        .iter()
        .map(|sample| sample.controller_at)
        .collect();
    ids.sort_unstable();
    // A repeated controller time cannot identify a leave-one-out block safely.
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return None;
    }
    let mut scales = Vec::with_capacity(blocks);
    for block in 0..blocks {
        let start = block * block_size;
        let end = if block + 1 == blocks {
            n
        } else {
            start + block_size
        };
        let retained = |sample: &SamplePair| {
            ids.binary_search(&sample.controller_at)
                .is_ok_and(|index| !(start..end).contains(&index))
        };
        let positions_at = |offset| aligned(offset).into_iter().filter(retained).collect();
        let (.., positions, _) = best_position(
            full.fit.axis_map,
            ScaleMode::Estimated,
            1.0,
            full.fit.offset_ms,
            2,
            &positions_at,
            config,
        )?;
        let orientations: Vec<_> = full.orientations.iter().copied().filter(retained).collect();
        let fit = solve::refine(
            &positions,
            &orientations,
            full.fit.axis_map,
            ScaleMode::Estimated,
            config,
        )
        .ok()?;
        scales.push(fit.calibration.scale);
    }
    jackknife_error(&scales)
}

fn jackknife_error(scales: &[f64]) -> Option<f64> {
    if scales.len() < 2 || !scales.iter().all(|scale| scale.is_finite() && *scale > 0.0) {
        return None;
    }
    // Center before summation to keep large common offsets out of the mean.
    let origin = scales[0];
    let mean =
        origin + scales.iter().map(|scale| scale - origin).sum::<f64>() / scales.len() as f64;
    let variance = scales
        .iter()
        .map(|scale| (scale - mean).powi(2))
        .sum::<f64>();
    let error = ((scales.len() - 1) as f64 / scales.len() as f64 * variance).sqrt();
    error.is_finite().then_some(error)
}

fn imprecise_scale(error: Option<f64>, maximum: f64) -> bool {
    error.is_none_or(|error| !error.is_finite() || error > maximum)
}

fn neighborhood(center: i32, width: i32) -> std::ops::RangeInclusive<i32> {
    center.saturating_sub(width)..=center.saturating_add(width)
}

struct OffsetCandidate {
    anchor: AxisScore,
    offset_ms: i32,
    sample_count: usize,
    choice: AxisChoice,
    scores: Vec<AxisScore>,
    candidate: Candidate,
}

impl OffsetCandidate {
    fn new(
        offset_ms: i32,
        sample_count: usize,
        mut axes: Vec<(AxisScore, Candidate)>,
        known_unsolved: bool,
        config: &FigureEightConfig,
    ) -> Option<Self> {
        axes.sort_by_key(|(score, _)| score.axis_map.group());
        let scores: Vec<_> = axes.iter().map(|(score, _)| *score).collect();
        let choice = if known_unsolved {
            AxisChoice {
                decision: Err(FitError::Unsolved),
                residual_ratio: None,
                known_axis_mismatch: false,
            }
        } else {
            choose_axis(&scores, config)
        };
        let preferred_group = choice
            .decision
            .ok()
            .map(AxisMap::group)
            .or(config.known_axis_group);
        let anchor = best_score(&scores, |group| preferred_group == Some(group))
            .or_else(|| best_score(&scores, |_| true))?;
        let (_, candidate) = axes.into_iter().find(|(score, _)| *score == anchor)?;
        Some(Self {
            anchor,
            offset_ms,
            sample_count,
            choice,
            scores,
            candidate,
        })
    }

    fn rank(&self) -> (u8, f64, i32) {
        // A smaller residual cannot make a rejected axis into an offset candidate.
        // Keep the best rejected evidence when no offset selects an axis.
        let eligibility = match self.choice.decision {
            Ok(_) => 0,
            Err(FitError::AxisMismatch | FitError::AxisConflict) => 1,
            Err(_) => 2,
        };
        (eligibility, self.anchor.residual, self.offset_ms)
    }

    fn fit(&self, scale_mode: ScaleMode, off_pivot_rms_m: f64) -> FigureEightFit {
        let candidate = self.candidate;
        FigureEightFit {
            axis_map: self.anchor.axis_map,
            calibration: candidate.calibration,
            offset_ms: self.offset_ms,
            sample_count: self.sample_count,
            position_rms_m: candidate.position_rms_m,
            orientation_spread_rad: candidate.orientation_spread_rad,
            lever_arm_m: candidate.lever_arm_m,
            lever_m: candidate.lever_arm_m.norm(),
            lever_se_m: candidate.lever_se_m,
            axis_residual_ratio: self.choice.residual_ratio,
            scale_mode,
            off_pivot_rms_m,
        }
    }
}

fn check_quality(
    fit: FigureEightFit,
    config: &FigureEightConfig,
) -> Result<FigureEightFit, FitError> {
    if fit.position_rms_m > config.max_position_rms_m
        || fit.orientation_spread_rad > config.max_orientation_spread_rad
    {
        return Err(FitError::GripSlipped);
    }
    check_scale(fit, config)
}

fn check_scale(
    fit: FigureEightFit,
    config: &FigureEightConfig,
) -> Result<FigureEightFit, FitError> {
    if matches!(fit.scale_mode, ScaleMode::Estimated | ScaleMode::Shrunk)
        && !(config.min_scale..=config.max_scale).contains(&fit.calibration.scale)
    {
        return Err(FitError::ScaleOutOfRange);
    }
    Ok(fit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Calibration, Vec3};

    fn synthetic_offset(
        offset_ms: i32,
        scores: &[(AxisMap, f64)],
        known_unsolved: bool,
        config: &FigureEightConfig,
    ) -> OffsetCandidate {
        let axes = scores
            .iter()
            .map(|&(axis_map, residual)| {
                (
                    AxisScore {
                        axis_map,
                        residual,
                        scale: 1.0,
                    },
                    Candidate {
                        calibration: Calibration::new(0.0, Vec3::ZERO, 1.0),
                        position_rms_m: residual * config.axis_position_unit_m,
                        orientation_spread_rad: 0.0,
                        lever_arm_m: Vec3::ZERO,
                        lever_se_m: 0.0,
                    },
                )
            })
            .collect();
        OffsetCandidate::new(offset_ms, 100, axes, known_unsolved, config).unwrap()
    }

    #[test]
    fn a_smaller_residual_cannot_select_an_offset_with_an_ambiguous_axis() {
        let a = AxisMap::IDENTITY;
        let b: AxisMap = "+x+y-z".parse().unwrap();
        let config = FigureEightConfig {
            known_axis_group: None,
            ..FigureEightConfig::default()
        };
        let valid = synthetic_offset(-35, &[(a, 0.08), (b, 0.16)], false, &config);
        let ambiguous = synthetic_offset(-40, &[(a, 0.06), (b, 0.07)], false, &config);
        assert_eq!(valid.choice.decision, Ok(a));
        assert_eq!(ambiguous.choice.decision, Err(FitError::AxisMismatch));
        assert!(ambiguous.anchor.residual < valid.anchor.residual);
        assert!(valid.rank() < ambiguous.rank());

        let tied = synthetic_offset(-30, &[(a, 0.08), (b, 0.16)], false, &config);
        assert!(valid.rank() < tied.rank());
    }

    #[test]
    fn a_known_axis_distinguishes_disagreement_from_a_solver_failure() {
        let a = AxisMap::IDENTITY;
        let b: AxisMap = "+x+y-z".parse().unwrap();
        let config = FigureEightConfig {
            known_axis_group: Some(b.group()),
            ..FigureEightConfig::default()
        };
        let valid = synthetic_offset(-30, &[(a, 0.12), (b, 0.16)], false, &config);
        let mismatch = synthetic_offset(-35, &[(a, 0.06), (b, 0.12)], false, &config);
        let unsolved = synthetic_offset(-40, &[(a, 0.05)], true, &config);
        assert_eq!(valid.choice.decision, Ok(b));
        assert_eq!(valid.anchor.axis_map, b);
        assert_eq!(mismatch.choice.decision, Err(FitError::AxisConflict));
        assert!(mismatch.choice.known_axis_mismatch);
        assert_eq!(unsolved.choice.decision, Err(FitError::Unsolved));
        assert!(!unsolved.choice.known_axis_mismatch);
        assert!(valid.rank() < mismatch.rank() && mismatch.rank() < unsolved.rank());
    }

    #[test]
    fn known_group_and_ratio_floor_set_axis_ambiguity() {
        let a = AxisMap::IDENTITY;
        let b: AxisMap = "+x+y-z".parse().unwrap();
        let scores = |a_residual, b_residual| {
            [
                AxisScore {
                    axis_map: a,
                    residual: a_residual,
                    scale: 1.0,
                },
                AxisScore {
                    axis_map: b,
                    residual: b_residual,
                    scale: 1.0,
                },
            ]
        };
        let mut config = FigureEightConfig {
            known_axis_group: None,
            ..FigureEightConfig::default()
        };
        for sample in [scores(0.0, 0.0), scores(1e-12, 3e-12)] {
            let ambiguous = choose_axis(&sample, &config);
            assert_eq!(ambiguous.decision, Err(FitError::AxisMismatch));
            assert_eq!(ambiguous.residual_ratio, Some(1.0));
            assert!(!ambiguous.known_axis_mismatch);

            config.known_axis_group = Some(b.group());
            let known = choose_axis(&sample, &config);
            assert_eq!(known.decision, Ok(b));
            assert_eq!(known.residual_ratio, Some(1.0));
            config.known_axis_group = None;
        }
        let single = choose_axis(&scores(0.0, 0.0)[..1], &config);
        assert_eq!(single.decision, Ok(a));
        assert_eq!(single.residual_ratio, None);
        let empty = choose_axis(&[], &config);
        assert_eq!(empty.decision, Err(FitError::AxisMismatch));
        assert_eq!(empty.residual_ratio, None);

        config.known_axis_group = Some(b.group());
        let retained = choose_axis(&scores(0.05, 0.07), &config);
        assert_eq!(retained.decision, Ok(b));
        let mismatch = choose_axis(&scores(0.05, 0.10), &config);
        assert_eq!(mismatch.decision, Err(FitError::AxisConflict));
        assert_eq!(mismatch.residual_ratio, Some(0.5));
        assert!(mismatch.known_axis_mismatch);
        config.known_axis_group = None;

        let huge = choose_axis(&scores(0.0, f64::MAX), &config);
        assert_eq!(huge.decision, Ok(a));
        assert_eq!(huge.residual_ratio, Some(f64::MAX));
    }

    #[test]
    fn known_group_conflicts_at_the_ratio_boundary_or_without_a_positive_scale() {
        let known = AxisMap::IDENTITY;
        let other: AxisMap = "+x+y-z".parse().unwrap();
        let config = FigureEightConfig::default();
        for (residual, expected) in [
            (1.499_999, Ok(known)),
            (1.5, Err(FitError::AxisConflict)),
            (1.6, Err(FitError::AxisConflict)),
        ] {
            let choice = choose_axis(
                &[
                    AxisScore {
                        axis_map: known,
                        residual,
                        scale: 1.0,
                    },
                    AxisScore {
                        axis_map: other,
                        residual: 1.0,
                        scale: 1.0,
                    },
                ],
                &config,
            );
            assert_eq!(choice.decision, expected);
        }
        for scale in [0.0, -1.0] {
            let choice = choose_axis(
                &[
                    AxisScore {
                        axis_map: known,
                        residual: 0.01,
                        scale,
                    },
                    AxisScore {
                        axis_map: other,
                        residual: 0.1,
                        scale: 1.0,
                    },
                ],
                &config,
            );
            assert_eq!(choice.decision, Err(FitError::AxisConflict));
            assert!(choice.known_axis_mismatch);
        }
        let equivalent: AxisMap = "+z+y-x".parse().unwrap();
        assert_eq!(equivalent.group(), known.group());
        let choice = choose_axis(
            &[AxisScore {
                axis_map: equivalent,
                residual: 0.1,
                scale: 1.0,
            }],
            &config,
        );
        assert_eq!(choice.decision, Ok(known));
    }

    #[test]
    fn posterior_uses_both_standard_errors_inflation_and_floor_once() {
        let config = FigureEightConfig::default();
        let posterior = shrink_scale(0.939735, 0.045509, 0.03071, &config).unwrap();
        let error = (1.25_f64 * 0.045509).hypot(0.01);
        let prior = config.scale_prior_sd;
        let weight = prior.powi(2) / (prior.powi(2) + error.powi(2));
        assert!((posterior.error - error).abs() < 1e-15);
        assert!((posterior.weight - weight).abs() < 1e-15);
        assert_eq!(posterior.scale, 1.0 + posterior.weight * (0.939735 - 1.0));
        assert!((posterior.sd - prior * error / prior.hypot(error)).abs() < 1e-15);
        let swapped = shrink_scale(0.939735, 0.03071, 0.045509, &config).unwrap();
        assert_eq!(posterior.scale, swapped.scale);
        let above = shrink_scale(1.060265, 0.045509, 0.03071, &config).unwrap();
        assert!((above.scale + posterior.scale - 2.0).abs() < 1e-15);
    }

    #[test]
    fn posterior_handles_zero_error_and_large_finite_prior_without_overflow() {
        let exact = FigureEightConfig {
            scale_se_floor: 0.0,
            ..FigureEightConfig::default()
        };
        let posterior = shrink_scale(0.95, 0.0, 0.0, &exact).unwrap();
        assert_eq!(
            (posterior.scale, posterior.weight, posterior.sd),
            (0.95, 1.0, 0.0)
        );
        let huge = FigureEightConfig {
            scale_prior_sd: 1.7e308,
            scale_se_floor: 1.7e308,
            ..exact
        };
        let posterior = shrink_scale(0.95, 0.04, 0.03, &huge).unwrap();
        assert!((posterior.weight - 0.5).abs() < 1e-15);
        assert!((posterior.scale - 0.975).abs() < 1e-15);
        assert!((posterior.sd / 1.7e308 - 2.0_f64.sqrt().recip()).abs() < 1e-15);
        for invalid in [f64::NAN, f64::INFINITY, -0.01] {
            assert!(shrink_scale(0.95, invalid, 0.01, &huge).is_none());
        }
    }
}

#[cfg(test)]
#[path = "axis_search/precision_tests.rs"]
mod precision_tests;
