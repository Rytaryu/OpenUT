//! Estimate yaw from positions, then refine it with rigid orientation evidence.

use std::f64::consts::{PI, TAU};

use crate::linalg::NormalEquations;
use crate::{AxisMap, Calibration, Mat3, Pose, Quat, Vec3};

use super::count::symmetric_eigen;
use super::legacy_solve::{map_samples, orientation_spread};
use super::{FigureEightConfig, SamplePair, ScaleMode};

mod accel;
pub(super) use accel::{AccelEstimate, fixed_yaw_accel};

#[derive(Clone, Copy, Debug)]
pub(super) enum CandidateError {
    Unsolved,
    NonPositiveScale,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    pub calibration: Calibration,
    pub position_rms_m: f64,
    pub orientation_spread_rad: f64,
    pub lever_arm_m: Vec3,
    pub lever_se_m: f64,
}

pub(super) fn solve(
    samples: &[SamplePair],
    axis: AxisMap,
    mode: ScaleMode,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    solve_at_scale(samples, axis, mode, 1.0, config)
}

pub(super) fn solve_at_scale(
    samples: &[SamplePair],
    axis: AxisMap,
    mode: ScaleMode,
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    if samples.len() < 3 {
        return Err(CandidateError::Unsolved);
    }
    let samples = map_samples(samples, axis).ok_or(CandidateError::Unsolved)?;
    match mode {
        ScaleMode::Estimated => fit::<7>(&samples, 1.0, config),
        ScaleMode::FixedUnobservable
        | ScaleMode::FixedByConfig
        | ScaleMode::FixedImprecise
        | ScaleMode::Shrunk => fit::<6>(&samples, fixed_scale, config),
    }
}

const TRANSLATION: std::ops::Range<usize> = 0..3;
const LEVER: std::ops::Range<usize> = 3..6;
const SCALE: usize = 6;

fn fit<const N: usize>(
    samples: &[SamplePair],
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    fit_with_orientations::<N>(samples, samples, 0.0, fixed_scale, config)
}

/// Refits only an already selected group using separately aligned orientation samples.
pub(super) fn refine(
    positions: &[SamplePair],
    orientations: &[SamplePair],
    axis: AxisMap,
    mode: ScaleMode,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    refine_at_scale(positions, orientations, axis, mode, 1.0, config)
}

pub(super) fn refine_at_scale(
    positions: &[SamplePair],
    orientations: &[SamplePair],
    axis: AxisMap,
    mode: ScaleMode,
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    let positions = map_samples(positions, axis).ok_or(CandidateError::Unsolved)?;
    let orientations = map_samples(orientations, axis).ok_or(CandidateError::Unsolved)?;
    match mode {
        ScaleMode::Estimated => fit_with_orientations::<7>(
            &positions,
            &orientations,
            config.theta_orientation_weight,
            1.0,
            config,
        ),
        ScaleMode::FixedUnobservable
        | ScaleMode::FixedByConfig
        | ScaleMode::FixedImprecise
        | ScaleMode::Shrunk => fit_with_orientations::<6>(
            &positions,
            &orientations,
            config.theta_orientation_weight,
            fixed_scale,
            config,
        ),
    }
}

fn fit_with_orientations<const N: usize>(
    samples: &[SamplePair],
    orientations: &[SamplePair],
    weight: f64,
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    if samples.len() < 3
        || orientations.len() < 3
        || !(fixed_scale.is_finite() && fixed_scale > 0.0)
    {
        return Err(CandidateError::Unsolved);
    }
    let n = samples.len() as f64;
    let mean = |position: fn(&SamplePair) -> Vec3| {
        samples.iter().map(position).fold(Vec3::ZERO, |a, b| a + b) * n.recip()
    };
    let tracker_mean = mean(|sample| sample.tracker.position);
    let controller_mean = mean(|sample| sample.controller.position);
    let positions =
        PositionFit::<N>::prepare(samples, tracker_mean, controller_mean, fixed_scale, config)
            .ok_or(CandidateError::Unsolved)?;
    let angle = if weight == 0.0 {
        positions.best_angle()
    } else {
        let orientation = OrientationFit::prepare(orientations).ok_or(CandidateError::Unsolved)?;
        best_angle(|theta| {
            positions.cost(theta) / (n * config.axis_position_unit_m.powi(2))
                + weight * orientation.cost(theta) / config.axis_orientation_unit_rad.powi(2)
        })
    }
    .ok_or(CandidateError::NonPositiveScale)?;
    let solved = positions.solution(angle);
    candidate_from_solution(
        samples,
        orientations,
        angle,
        fixed_scale,
        PositionFrame {
            tracker_mean,
            controller_mean,
            count: n,
        },
        solved,
        positions.lever_variance,
    )
}

struct PositionFrame {
    tracker_mean: Vec3,
    controller_mean: Vec3,
    count: f64,
}

fn candidate_from_solution<const N: usize>(
    samples: &[SamplePair],
    orientations: &[SamplePair],
    angle: f64,
    fixed_scale: f64,
    frame: PositionFrame,
    solved: [f64; N],
    lever_variance: f64,
) -> Result<Candidate, CandidateError> {
    let PositionFrame {
        tracker_mean,
        controller_mean,
        count: n,
    } = frame;
    let yaw = Quat::yaw(angle);
    let scale = solved.get(SCALE).copied().unwrap_or(fixed_scale);
    if !(scale.is_finite() && scale > 0.0) {
        return Err(CandidateError::NonPositiveScale);
    }
    let translation = vector(&solved[TRANSLATION]);
    let lever = vector(&solved[LEVER]);
    let position_rms_m = (samples
        .iter()
        .map(|sample| {
            let tracker = sample.tracker.position - tracker_mean;
            let controller = sample.controller.position - controller_mean;
            let rotated = tracker * scale + sample.tracker.rotation.rotate(lever) + translation;
            let error = controller - yaw.rotate(rotated);
            error.dot(error)
        })
        .sum::<f64>()
        / n)
        .sqrt();
    let orientation_spread_rad =
        orientation_spread(orientations, yaw).ok_or(CandidateError::Unsolved)?;
    let world_translation = controller_mean + yaw.rotate(translation - tracker_mean * scale);
    let lever_arm_m = lever * scale.recip();
    let lever_se_m = lever_variance.sqrt() * position_rms_m / scale;
    if ![
        position_rms_m,
        orientation_spread_rad,
        world_translation.x,
        world_translation.y,
        world_translation.z,
        lever_arm_m.norm(),
        lever_se_m,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        return Err(CandidateError::Unsolved);
    }
    Ok(Candidate {
        calibration: Calibration::new(angle, world_translation, scale),
        position_rms_m,
        orientation_spread_rad,
        lever_arm_m,
        lever_se_m,
    })
}

/// Solves translation, lever, and optionally scale while preserving the selected yaw.
pub(super) fn fixed_yaw(
    positions: &[SamplePair],
    orientations: &[SamplePair],
    axis: AxisMap,
    theta: f64,
    mode: ScaleMode,
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    let positions = map_samples(positions, axis).ok_or(CandidateError::Unsolved)?;
    let orientations = map_samples(orientations, axis).ok_or(CandidateError::Unsolved)?;
    match mode {
        ScaleMode::Estimated => {
            fixed_yaw_mapped::<7>(&positions, &orientations, theta, 1.0, config)
        }
        ScaleMode::FixedUnobservable
        | ScaleMode::FixedByConfig
        | ScaleMode::FixedImprecise
        | ScaleMode::Shrunk => {
            fixed_yaw_mapped::<6>(&positions, &orientations, theta, fixed_scale, config)
        }
    }
}

fn fixed_yaw_mapped<const N: usize>(
    samples: &[SamplePair],
    orientations: &[SamplePair],
    theta: f64,
    fixed_scale: f64,
    config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    if samples.len() < 3
        || orientations.len() < 3
        || !theta.is_finite()
        || !(fixed_scale.is_finite() && fixed_scale > 0.0)
    {
        return Err(CandidateError::Unsolved);
    }
    let n = samples.len() as f64;
    let mean = |position: fn(&SamplePair) -> Vec3| {
        samples.iter().map(position).fold(Vec3::ZERO, |a, b| a + b) * n.recip()
    };
    let tracker_mean = mean(|sample| sample.tracker.position);
    let controller_mean = mean(|sample| sample.controller.position);
    let positions =
        PositionFit::<N>::prepare(samples, tracker_mean, controller_mean, fixed_scale, config)
            .ok_or(CandidateError::Unsolved)?;
    candidate_from_solution(
        samples,
        orientations,
        theta,
        fixed_scale,
        PositionFrame {
            tracker_mean,
            controller_mean,
            count: n,
        },
        positions.solution(theta),
        positions.lever_variance,
    )
}

/// Keeps e = scale * lever_arm fixed and solves only the world translation.
pub(super) fn fixed_yaw_grip(
    positions: &[SamplePair],
    orientations: &[SamplePair],
    axis: AxisMap,
    theta: f64,
    scale: f64,
    grip_e: Vec3,
    _config: &FigureEightConfig,
) -> Result<Candidate, CandidateError> {
    let positions = map_samples(positions, axis).ok_or(CandidateError::Unsolved)?;
    let orientations = map_samples(orientations, axis).ok_or(CandidateError::Unsolved)?;
    if positions.len() < 3
        || orientations.len() < 3
        || !theta.is_finite()
        || !(scale.is_finite() && scale > 0.0)
        || ![grip_e.x, grip_e.y, grip_e.z]
            .into_iter()
            .all(f64::is_finite)
    {
        return Err(CandidateError::Unsolved);
    }
    let n = positions.len() as f64;
    let mean = |position: fn(&SamplePair) -> Vec3| {
        positions
            .iter()
            .map(position)
            .fold(Vec3::ZERO, |a, b| a + b)
            * n.recip()
    };
    let translation = positions
        .iter()
        .map(|sample| sample.tracker.rotation.rotate(grip_e))
        .fold(Vec3::ZERO, |a, b| a - b)
        * n.recip();
    // The lever is specified, so it has no conditional estimation variance.
    candidate_from_solution(
        &positions,
        &orientations,
        theta,
        scale,
        PositionFrame {
            tracker_mean: mean(|sample| sample.tracker.position),
            controller_mean: mean(|sample| sample.controller.position),
            count: n,
        },
        [
            translation.x,
            translation.y,
            translation.z,
            grip_e.x,
            grip_e.y,
            grip_e.z,
        ],
        0.0,
    )
}

/// Scale influence at the completed free fit, with the same centered equations
/// and lever ridge used by the position solver. Ridge rows are not observations.
pub(super) fn scale_se_hac(
    samples: &[SamplePair],
    axis: AxisMap,
    theta: f64,
    config: &FigureEightConfig,
) -> Option<f64> {
    let samples = map_samples(samples, axis)?;
    if samples.len() < 3 || !theta.is_finite() {
        return None;
    }
    let n = samples.len() as f64;
    let tracker_mean = samples
        .iter()
        .map(|sample| sample.tracker.position)
        .fold(Vec3::ZERO, |a, b| a + b)
        * n.recip();
    let controller_mean = samples
        .iter()
        .map(|sample| sample.controller.position)
        .fold(Vec3::ZERO, |a, b| a + b)
        * n.recip();
    let (sin, cos) = theta.sin_cos();
    let target_at_theta = |targets: [f64; 3]| targets[0] + cos * targets[1] + sin * targets[2];
    let mut equations = NormalEquations::<7>::new();
    visit_rows(
        &samples,
        tracker_mean,
        controller_mean,
        1.0,
        |row, targets| {
            equations.add_row(row, target_at_theta(targets));
        },
    );
    let ridge = config.lever_regularization.sqrt();
    for axis in LEVER {
        let mut row = [0.0; 7];
        row[axis] = ridge;
        equations.add_row(row, 0.0);
    }
    let solved = equations.solve(config.min_pivot_ratio)?;
    let mut basis = [0.0; 7];
    basis[SCALE] = 1.0;
    let scale_column = equations.solve_with_rhs(basis, config.min_pivot_ratio)?;
    let mut influences = Vec::with_capacity(samples.len());
    for sample in &samples {
        let mut influence = 0.0;
        visit_rows(
            std::slice::from_ref(sample),
            tracker_mean,
            controller_mean,
            1.0,
            |row, targets| {
                let residual = target_at_theta(targets) - dot(row, solved);
                influence += dot(row, scale_column) * residual;
            },
        );
        influences.push((sample.controller_at, influence));
    }
    hac_error(&mut influences, config.scale_hac_lag)
}

fn hac_error(influences: &mut [(std::time::Duration, f64)], lag: usize) -> Option<f64> {
    if influences.is_empty() || !influences.iter().all(|(_, value)| value.is_finite()) {
        return None;
    }
    influences.sort_by_key(|(at, _)| *at);
    let mut variance = influences
        .iter()
        .map(|(_, value)| value * value)
        .sum::<f64>();
    for offset in 1..=lag.min(influences.len() - 1) {
        let covariance = influences
            .iter()
            .zip(&influences[offset..])
            .map(|((_, a), (_, b))| a * b)
            .sum::<f64>();
        variance += 2.0 * (1.0 - offset as f64 / (lag as f64 + 1.0)) * covariance;
    }
    nonnegative_root(variance)
}

fn nonnegative_root(variance: f64) -> Option<f64> {
    variance.is_finite().then(|| variance.max(0.0).sqrt())
}

/// Three accumulated matrices make each orientation-cost evaluation independent
/// of the sample count. The determinant correction constrains Q to SO(3).
struct OrientationFit {
    matrices: [Mat3; 3],
    count: f64,
}

impl OrientationFit {
    fn prepare(samples: &[SamplePair]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        let bases = [
            Mat3::new([[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]]),
            Mat3::new([[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]]),
            Mat3::new([[0.0, 0.0, -1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
        ];
        let mut matrices = [Mat3::new([[0.0; 3]; 3]); 3];
        for sample in samples {
            let tracker = sample
                .tracker
                .rotation
                .normalized()?
                .to_matrix()
                .transpose();
            let controller = sample.controller.rotation.normalized()?.to_matrix();
            for (sum, basis) in matrices.iter_mut().zip(bases) {
                let term = tracker * basis * controller;
                for (row, values) in sum.rows.iter_mut().zip(term.rows) {
                    for (entry, value) in row.iter_mut().zip(values) {
                        *entry += value;
                    }
                }
            }
        }
        Some(Self {
            matrices,
            count: samples.len() as f64,
        })
    }

    fn matrix(&self, theta: f64) -> Mat3 {
        let (sin, cos) = theta.sin_cos();
        let [a, b, c] = self.matrices;
        Mat3::new(std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                (a.rows[row][column] + cos * b.rows[row][column] + sin * c.rows[row][column])
                    / self.count
            })
        }))
    }

    fn cost(&self, theta: f64) -> f64 {
        let matrix = self.matrix(theta);
        let gram = matrix.transpose() * matrix;
        let singular = symmetric_eigen(gram.rows)
            .0
            .map(|value| value.max(0.0).sqrt());
        if !singular.into_iter().all(f64::is_finite) {
            return f64::INFINITY;
        }
        let sign = if matrix.determinant() < 0.0 {
            -1.0
        } else {
            1.0
        };
        let residual = 3.0 - (singular[0] + singular[1] + sign * singular[2]);
        // Suppress roundoff on constant orientations: their zero cost must not
        // introduce an artificial preference for a yaw or an offset.
        if residual.abs() <= 64.0 * f64::EPSILON {
            0.0
        } else {
            residual.clamp(0.0, 3.0)
        }
    }
}

pub(super) fn orientation_minimum(samples: &[SamplePair], axis: AxisMap) -> Option<f64> {
    let samples = map_samples(samples, axis)?;
    if samples.len() < 3 {
        return None;
    }
    let fit = OrientationFit::prepare(&samples)?;
    let theta = best_angle(|theta| fit.cost(theta))?;
    Some(fit.cost(theta))
}

fn vector(values: &[f64]) -> Vec3 {
    Vec3::new(values[0], values[1], values[2])
}

struct PositionFit<const N: usize> {
    // Each solution is a linear combination of the constant, cosine and sine solutions.
    coefficients: [[f64; N]; 3],
    // Squared residual with the ridge term, as a quadratic form in the same basis.
    residuals: [[f64; 3]; 3],
    lever_variance: f64,
}

impl<const N: usize> PositionFit<N> {
    fn prepare(
        samples: &[SamplePair],
        tracker_mean: Vec3,
        controller_mean: Vec3,
        fixed_scale: f64,
        config: &FigureEightConfig,
    ) -> Option<Self> {
        let mut equations = [NormalEquations::<N>::new(); 3];
        let rhs = |row, targets: [f64; 3]| {
            for (equation, target) in equations.iter_mut().zip(targets) {
                equation.add_row(row, target);
            }
        };
        visit_rows(samples, tracker_mean, controller_mean, fixed_scale, rhs);

        let ridge = config.lever_regularization.sqrt();
        for axis in LEVER {
            let mut row = [0.0; N];
            row[axis] = ridge;
            for equation in &mut equations {
                equation.add_row(row, 0.0);
            }
        }
        let [fixed, cosine, sine] = equations;
        let pivots = config.min_pivot_ratio;
        let coefficients = [
            fixed.solve(pivots)?,
            cosine.solve(pivots)?,
            sine.solve(pivots)?,
        ];

        let mut lever_variance = 0.0;
        for axis in LEVER {
            let mut basis = [0.0; N];
            basis[axis] = 1.0;
            lever_variance += fixed.solve_with_rhs(basis, pivots)?[axis];
        }

        let mut residuals = [[0.0; 3]; 3];
        visit_rows(
            samples,
            tracker_mean,
            controller_mean,
            fixed_scale,
            |row, targets| {
                let error =
                    std::array::from_fn(|part| targets[part] - dot(row, coefficients[part]));
                add_outer_product(&mut residuals, error);
            },
        );
        for axis in LEVER {
            add_outer_product(&mut residuals, coefficients.map(|part| ridge * part[axis]));
        }
        let finite = residuals.iter().flatten().all(|value| value.is_finite());
        (finite && lever_variance.is_finite() && lever_variance >= 0.0).then_some(Self {
            coefficients,
            residuals,
            lever_variance,
        })
    }

    fn solution(&self, theta: f64) -> [f64; N] {
        let (sin, cos) = theta.sin_cos();
        std::array::from_fn(|index| {
            self.coefficients[0][index]
                + cos * self.coefficients[1][index]
                + sin * self.coefficients[2][index]
        })
    }

    fn cost(&self, theta: f64) -> f64 {
        let (sin, cos) = theta.sin_cos();
        if N > SCALE {
            let scale = self.coefficients[0][SCALE]
                + cos * self.coefficients[1][SCALE]
                + sin * self.coefficients[2][SCALE];
            if !(scale.is_finite() && scale > 0.0) {
                return f64::INFINITY;
            }
        }
        let basis = [1.0, cos, sin];
        dot(basis, self.residuals.map(|row| dot(row, basis)))
    }

    fn best_angle(&self) -> Option<f64> {
        best_angle(|theta| self.cost(theta))
    }
}

pub(super) fn best_angle(mut cost: impl FnMut(f64) -> f64) -> Option<f64> {
    let mut best = (f64::INFINITY, 0.0);
    let mut probe = |theta: f64| {
        let theta = wrap_yaw(theta);
        let cost = cost(theta);
        if cost.is_finite() && (cost, theta) < best {
            best = (cost, theta);
        }
        cost
    };
    let coarse = (-179..=180)
        .map(|degrees| f64::from(degrees).to_radians())
        .map(|theta| (probe(theta), theta))
        .filter(|(cost, _)| cost.is_finite())
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))?
        .1;

    // Refine one degree on both sides of the coarse point, including across ±π.
    const GOLDEN: f64 = 0.618_033_988_749_894_9;
    let (mut left, mut right) = (coarse - 1.0_f64.to_radians(), coarse + 1.0_f64.to_radians());
    let (mut low, mut high) = (
        right - GOLDEN * (right - left),
        left + GOLDEN * (right - left),
    );
    let (mut low_cost, mut high_cost) = (probe(low), probe(high));
    while right - left >= 1e-8 {
        if !low_cost.is_finite() && !high_cost.is_finite() {
            (left, right) = (low, high);
            (low, high) = (
                right - GOLDEN * (right - left),
                left + GOLDEN * (right - left),
            );
            (low_cost, high_cost) = (probe(low), probe(high));
        } else if low_cost <= high_cost {
            (right, high, high_cost) = (high, low, low_cost);
            low = right - GOLDEN * (right - left);
            low_cost = probe(low);
        } else {
            (left, low, low_cost) = (low, high, high_cost);
            high = left + GOLDEN * (right - left);
            high_cost = probe(high);
        }
    }
    probe((left + right) * 0.5);
    Some(best.1)
}

fn wrap_yaw(theta: f64) -> f64 {
    if theta > PI {
        theta - TAU
    } else if theta <= -PI {
        theta + TAU
    } else {
        theta
    }
}

fn visit_rows<const N: usize>(
    samples: &[SamplePair],
    tracker_mean: Vec3,
    controller_mean: Vec3,
    fixed_scale: f64,
    mut visit: impl FnMut([f64; N], [f64; 3]),
) {
    for sample in samples {
        let p = sample.tracker.position - tracker_mean;
        let c = sample.controller.position - controller_mean;
        let positions = [p.x, p.y, p.z];
        let rotated_target = [[0.0, c.x, -c.z], [c.y, 0.0, 0.0], [0.0, c.z, c.x]];
        // Rotate the controller target by Ry(-θ); predictor rows then do not depend on θ.
        for (axis, rotation) in sample
            .tracker
            .rotation
            .to_matrix()
            .rows
            .into_iter()
            .enumerate()
        {
            let row = std::array::from_fn(|column| match column {
                0..=2 => f64::from(u8::from(column == axis)),
                3..=5 => rotation[column - 3],
                _ => positions[axis],
            });
            let mut target = rotated_target[axis];
            if N == SCALE {
                target[0] -= fixed_scale * positions[axis];
            }
            visit(row, target);
        }
    }
}

fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn add_outer_product(matrix: &mut [[f64; 3]; 3], values: [f64; 3]) {
    for (row, value) in matrix.iter_mut().zip(values) {
        for (cell, other) in row.iter_mut().zip(values) {
            *cell += value * other;
        }
    }
}

/// RMS motion left after fitting a single stationary pivot to the tracker poses.
pub fn off_pivot_rms_m(trackers: &[Pose]) -> Option<f64> {
    if trackers.is_empty() {
        return None;
    }
    let samples: Vec<_> = trackers
        .iter()
        .map(|sample| {
            let p = sample.position;
            if ![p.x, p.y, p.z].into_iter().all(f64::is_finite) {
                return None;
            }
            Some((p, sample.rotation.normalized()?.to_matrix().rows))
        })
        .collect::<Option<_>>()?;
    let n = samples.len() as f64;
    let mean_position = samples
        .iter()
        .map(|sample| sample.0)
        .fold(Vec3::ZERO, |a, b| a + b)
        * n.recip();
    let mean_rotation: [[f64; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            samples
                .iter()
                .map(|sample| sample.1[row][column])
                .sum::<f64>()
                / n
        })
    });
    let centered = |(position, rotation): &(Vec3, [[f64; 3]; 3])| {
        let rotation = Mat3::new(std::array::from_fn(|row| {
            std::array::from_fn(|column| rotation[row][column] - mean_rotation[row][column])
        }));
        (rotation, *position - mean_position)
    };

    let mut gram = [[0.0; 3]; 3];
    let mut rhs = Vec3::ZERO;
    for (rotation, position) in samples.iter().map(centered) {
        for row in rotation.rows {
            add_outer_product(&mut gram, row);
        }
        rhs = rhs + rotation.transpose() * position;
    }
    if !gram
        .iter()
        .flatten()
        .chain([&rhs.x, &rhs.y, &rhs.z])
        .all(|value| value.is_finite())
    {
        return None;
    }
    let (values, directions) = symmetric_eigen(gram);
    let mut center = Vec3::ZERO;
    if values[0] > 1e-12 * n {
        for (value, direction) in values.into_iter().zip(directions) {
            if value > values[0] * 1e-9 {
                let direction = vector(&direction);
                center = center + direction * (direction.dot(rhs) / value);
            }
        }
    }
    let residual = (samples
        .iter()
        .map(centered)
        .map(|(rotation, position)| {
            let error = position - rotation * center;
            error.dot(error)
        })
        .sum::<f64>()
        / n)
        .sqrt();
    residual.is_finite().then_some(residual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn influences(values: &[f64]) -> Vec<(std::time::Duration, f64)> {
        values
            .iter()
            .enumerate()
            .map(|(index, &value)| (std::time::Duration::from_secs(index as u64), value))
            .collect()
    }

    #[test]
    fn bartlett_hac_matches_independent_errors_and_detects_serial_sign() {
        let mut paired = influences(&[0.1, 0.1, -0.2, -0.2]);
        let independent = hac_error(&mut paired, 0).unwrap();
        assert!((independent - 0.1_f64.sqrt()).abs() < 1e-15);
        assert!(hac_error(&mut paired, 1).unwrap() > independent);
        let mut alternating = influences(&[0.1, -0.1, 0.1, -0.1]);
        assert!(hac_error(&mut alternating, 1).unwrap() < hac_error(&mut alternating, 0).unwrap());
    }

    #[test]
    fn hac_is_chronological_and_does_not_count_missing_time_slots() {
        let mut ordered = influences(&[0.1, 0.1, -0.2, -0.2]);
        ordered[2].0 = std::time::Duration::from_secs(1_000);
        ordered[3].0 = std::time::Duration::from_secs(9_000);
        let expected = hac_error(&mut ordered, 1).unwrap();
        ordered.swap(0, 3);
        ordered.swap(1, 2);
        assert_eq!(hac_error(&mut ordered, 1), Some(expected));
        assert_eq!(
            hac_error(&mut influences(&[0.1, 0.1, -0.2, -0.2]), 1),
            Some(expected)
        );
    }

    #[test]
    fn hac_clamps_negative_variance_and_bounds_lag_work_without_changing_weights() {
        assert_eq!(nonnegative_root(-1e-20), Some(0.0));
        assert_eq!(nonnegative_root(f64::NAN), None);
        assert_eq!(nonnegative_root(f64::INFINITY), None);
        assert_eq!(hac_error(&mut [], 1), None);
        assert_eq!(hac_error(&mut influences(&[f64::NAN]), 0), None);
        assert_eq!(hac_error(&mut influences(&[f64::MAX]), 0), None);
        assert!((hac_error(&mut influences(&[1.0, 2.0]), usize::MAX).unwrap() - 3.0).abs() < 1e-15);
        assert!(
            (hac_error(&mut influences(&[1.0, 2.0]), 1).unwrap() - 7.0_f64.sqrt()).abs() < 1e-15
        );
    }

    fn rotation(axis: Vec3, angle: f64) -> Quat {
        let (sin, cos) = (angle * 0.5).sin_cos();
        let v = axis * (sin / axis.norm());
        Quat::new(cos, v.x, v.y, v.z)
    }

    #[test]
    fn finds_position_fit_on_both_sides_of_the_yaw_seam() {
        let axis: AxisMap = "+y+x+z".parse().unwrap();
        let inverse = axis.inverse();
        let translation = Vec3::new(0.4, 0.1, -0.7);
        let scale = 0.98;
        let lever = Vec3::new(0.04, 0.05, -0.02);
        let rigid_rotation = rotation(Vec3::new(0.3, 1.0, 1.5), 0.48);
        let config = FigureEightConfig {
            lever_regularization: 0.0,
            ..FigureEightConfig::default()
        };

        for angle in [-179.5_f64, 37.0, 179.5] {
            let yaw = Quat::yaw(angle.to_radians());
            let samples: Vec<_> = (0..270)
                .map(|index| {
                    let t = f64::from(index) * 0.04;
                    let mapped = Pose {
                        position: Vec3::new(
                            t.sin() * 0.25,
                            (2.0 * t).sin() * 0.15,
                            0.04 * (1.3 * t).cos(),
                        ),
                        rotation: rotation(Vec3::new(1.0, 0.0, 0.0), t.sin() * 0.2)
                            * rotation(Vec3::new(0.0, 0.0, 1.0), (2.0 * t).sin() * 0.3),
                    };
                    SamplePair {
                        controller_at: std::time::Duration::from_millis(index as u64),
                        tracker: Pose {
                            position: inverse.apply_position(mapped.position),
                            rotation: inverse.apply_rotation(mapped.rotation),
                        },
                        controller: Pose {
                            position: yaw.rotate(mapped.position + mapped.rotation.rotate(lever))
                                * scale
                                + translation,
                            rotation: yaw * mapped.rotation * rigid_rotation,
                        },
                    }
                })
                .collect();
            for fitted in [
                solve(&samples, axis, ScaleMode::Estimated, &config).unwrap(),
                solve_at_scale(&samples, axis, ScaleMode::Shrunk, scale, &config).unwrap(),
            ] {
                let yaw_difference = wrap_yaw(fitted.calibration.yaw_rad - angle.to_radians());
                assert!(yaw_difference.abs() < 0.001_f64.to_radians(), "{fitted:?}");
                assert!(
                    (fitted.calibration.scale - scale).abs() < 1e-6,
                    "{fitted:?}"
                );
                assert!(
                    (fitted.calibration.translation - translation).norm() < 0.00001,
                    "{fitted:?}"
                );
                assert!(
                    ((fitted.lever_arm_m - lever) * scale).norm() < 0.00001,
                    "{fitted:?}"
                );
                assert!(fitted.lever_se_m.is_finite());
            }
        }
    }

    #[test]
    fn pivot_residual_respects_rank_and_all_axis_maps() {
        let pivot = Vec3::new(0.35, 0.9, -1.3);
        let lever = Vec3::new(0.0, 0.0, -0.55);
        let one_axis: Vec<_> = (0..36)
            .map(|index| {
                let rotation = Quat::yaw(f64::from(index) * 0.17);
                Pose {
                    position: pivot + rotation.rotate(lever),
                    rotation,
                }
            })
            .collect();
        assert!(off_pivot_rms_m(&one_axis).unwrap() < 1e-9);

        let samples: Vec<_> = one_axis
            .iter()
            .enumerate()
            .map(|(index, sample)| Pose {
                position: sample.position + Vec3::new(0.0, (index as f64 * 0.4).cos() * 0.03, 0.0),
                rotation: sample.rotation,
            })
            .collect();
        let reference = off_pivot_rms_m(&samples).unwrap();
        assert!(reference > 0.01);
        for axis in AxisMap::all() {
            let mapped: Vec<_> = samples
                .iter()
                .map(|sample| Pose {
                    position: axis.apply_position(sample.position),
                    rotation: axis.apply_rotation(sample.rotation),
                })
                .collect();
            assert!((off_pivot_rms_m(&mapped).unwrap() - reference).abs() < 1e-9);
        }

        let fixed_orientation = [
            Pose {
                position: pivot + lever,
                rotation: Quat::IDENTITY,
            },
            Pose {
                position: pivot - lever,
                rotation: Quat::IDENTITY,
            },
        ];
        assert!((off_pivot_rms_m(&fixed_orientation).unwrap() - lever.norm()).abs() < 1e-9);
        assert!(off_pivot_rms_m(&[fixed_orientation[0]; 3]).unwrap() < 1e-9);
        assert_eq!(off_pivot_rms_m(&[]), None);
    }
}

#[cfg(test)]
#[path = "solve/orientation_tests.rs"]
mod orientation_tests;

#[cfg(test)]
#[path = "solve/staged_tests.rs"]
mod staged_tests;
