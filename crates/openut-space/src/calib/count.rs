//! Identifies figure-eight samples and accumulates their coverage.

use std::collections::VecDeque;
use std::time::Duration;

use crate::Vec3;

/// Tunable figure-eight sample and coverage limits from the walkthrough.
#[derive(Clone, Debug, PartialEq)]
pub struct CountConfig {
    pub min_moving_speed_m_s: f64,
    pub paired_base_m_s: f64,
    pub paired_speed_fraction: f64,
    pub turn_window: Duration,
    pub min_turn_rad: f64,
    pub min_turn_second_std_m: f64,
    pub required_duration: Duration,
    pub required_horizontal_std_m: f64,
    pub required_second_std_m: f64,
    pub max_sample_interval: Duration,
    pub counting_hold: Duration,
}

impl Default for CountConfig {
    fn default() -> Self {
        Self {
            min_moving_speed_m_s: 0.10,
            paired_base_m_s: 0.05,
            paired_speed_fraction: 0.25,
            turn_window: Duration::from_secs(2),
            min_turn_rad: std::f64::consts::PI,
            min_turn_second_std_m: 0.02,
            required_duration: Duration::from_secs(8),
            required_horizontal_std_m: 0.10,
            required_second_std_m: 0.05,
            max_sample_interval: Duration::from_millis(100),
            counting_hold: Duration::from_millis(500),
        }
    }
}

impl CountConfig {
    pub(super) fn speeds_agree(&self, controller: f64, tracker: f64) -> bool {
        (controller - tracker).abs()
            <= self.paired_base_m_s + self.paired_speed_fraction * controller
    }
}

/// Evidence for one controller frame in the current pairing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SampleConditions {
    /// A paired tracker pose could be interpolated at the shifted timestamp.
    pub c1: bool,
    /// The controller moved fast enough.
    pub c2: bool,
    /// The tracker and controller moved at similar speeds.
    pub c3: bool,
    /// Recent controller positions had enough turning and spread.
    pub c4: bool,
    /// This sample raised the attempt's peak coverage before fitting.
    pub counted: bool,
}

impl SampleConditions {
    pub fn figure_eight(self) -> bool {
        self.c1 && self.c2 && self.c3 && self.c4
    }
}

/// Current pair coverage and the progress accumulated across pair changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CountProgress {
    pub duration: Duration,
    pub horizontal_std_m: f64,
    pub second_std_m: f64,
    pub current: f64,
    pub peak: f64,
    pub ready: bool,
    /// Collection displays 0–98. The locked fitting stage displays 99.
    pub progress: u8,
    pub counting: bool,
    pub counted_ms: u64,
    pub last_counted: Option<Duration>,
}

pub(super) struct CountSample {
    pub at: Duration,
    pub interval: Duration,
    pub position: Vec3,
    pub controller_speed: Option<f64>,
    pub tracker_speed: Option<f64>,
    pub paired: bool,
    pub c4: bool,
}

#[derive(Default)]
pub(super) struct CountState {
    covered: Coverage,
    peak: f64,
    counted_duration: Duration,
    last_counted: Option<Duration>,
    locked: bool,
}

impl CountState {
    pub(super) fn reset_pair(&mut self) {
        self.covered = Coverage::default();
    }

    pub(super) fn lock(&mut self) {
        self.locked = true;
    }

    pub(super) fn observe(
        &mut self,
        sample: CountSample,
        config: &CountConfig,
    ) -> SampleConditions {
        let mut conditions = SampleConditions {
            c1: sample.paired,
            c2: sample
                .controller_speed
                .is_some_and(|speed| speed >= config.min_moving_speed_m_s),
            c3: sample
                .controller_speed
                .zip(sample.tracker_speed)
                .is_some_and(|(controller, tracker)| config.speeds_agree(controller, tracker)),
            c4: sample.c4,
            counted: false,
        };
        if conditions.figure_eight() {
            let interval = sample.interval.min(config.max_sample_interval);
            self.covered.add(sample.position, interval, config);
            if self.covered.current > self.peak {
                self.peak = self.covered.current;
                if !self.locked {
                    self.counted_duration = self.counted_duration.saturating_add(interval);
                    self.last_counted = Some(sample.at);
                    conditions.counted = true;
                }
            }
        }
        conditions
    }

    pub(super) fn progress(&self, now: Duration, config: &CountConfig) -> CountProgress {
        CountProgress {
            duration: self.covered.duration,
            horizontal_std_m: self.covered.horizontal_std_m,
            second_std_m: self.covered.second_std_m,
            current: self.covered.current,
            peak: self.peak,
            ready: self.covered.duration >= config.required_duration
                && self.covered.horizontal_std_m >= config.required_horizontal_std_m
                && self.covered.second_std_m >= config.required_second_std_m,
            progress: if self.locked {
                99
            } else {
                ((100.0 * self.peak).floor() as u8).min(98)
            },
            counting: self
                .last_counted
                .and_then(|at| now.checked_sub(at))
                .is_some_and(|elapsed| elapsed < config.counting_hold),
            counted_ms: u64::try_from(self.counted_duration.as_millis()).unwrap_or(u64::MAX),
            last_counted: self.last_counted,
        }
    }
}

#[derive(Default)]
struct Coverage {
    positions: Covariance,
    duration: Duration,
    horizontal_std_m: f64,
    second_std_m: f64,
    current: f64,
}

impl Coverage {
    fn add(&mut self, position: Vec3, interval: Duration, config: &CountConfig) {
        self.duration = self.duration.saturating_add(interval);
        self.positions.add(position);
        let matrix = self.positions.matrix();
        self.horizontal_std_m = horizontal_std(matrix);
        self.second_std_m = second_std(matrix);
        self.current = 1.0_f64
            .min(coverage_fraction(
                self.duration.as_secs_f64(),
                config.required_duration.as_secs_f64(),
            ))
            .min(coverage_fraction(
                self.horizontal_std_m,
                config.required_horizontal_std_m,
            ))
            .min(coverage_fraction(
                self.second_std_m,
                config.required_second_std_m,
            ));
    }
}

fn coverage_fraction(value: f64, required: f64) -> f64 {
    if required > 0.0 {
        value / required
    } else {
        1.0
    }
}

#[derive(Clone, Copy)]
struct MotionSample {
    at: Duration,
    position: Vec3,
    direction: Option<Vec3>,
}

/// One controller's recent motion, independent of which tracker is paired to it.
#[derive(Default)]
pub(super) struct MotionWindow {
    samples: VecDeque<MotionSample>,
}

impl MotionWindow {
    /// Adds one controller frame in chronological order and returns its C4 condition.
    pub(super) fn observe(
        &mut self,
        at: Duration,
        position: Vec3,
        controller_velocity: Option<Vec3>,
        config: &CountConfig,
    ) -> bool {
        let oldest = at.saturating_sub(config.turn_window);
        while self
            .samples
            .front()
            .is_some_and(|sample| sample.at < oldest)
        {
            self.samples.pop_front();
        }
        let direction = controller_velocity.and_then(|velocity| {
            let speed = velocity.norm();
            (speed.is_finite() && speed > 0.0 && speed >= config.min_moving_speed_m_s)
                .then(|| velocity * speed.recip())
        });
        self.samples.push_back(MotionSample {
            at,
            position,
            direction,
        });

        let mut previous: Option<Vec3> = None;
        let mut turn = 0.0;
        for direction in self.samples.iter().filter_map(|sample| sample.direction) {
            if let Some(before) = previous.replace(direction) {
                turn += before.dot(direction).clamp(-1.0, 1.0).acos();
            }
        }
        if turn < config.min_turn_rad {
            return false;
        }
        let mut positions = Covariance::default();
        for sample in &self.samples {
            positions.add(sample.position);
        }
        second_std(positions.matrix()) >= config.min_turn_second_std_m
    }
}

#[derive(Default)]
struct Covariance {
    count: u32,
    mean: [f64; 3],
    sum: [[f64; 3]; 3],
}

impl Covariance {
    fn add(&mut self, position: Vec3) {
        let point = [position.x, position.y, position.z];
        self.count += 1;
        let n = f64::from(self.count);
        // Center each update. Subtracting sums of squares loses small spreads
        // when the calibration space is far from the origin.
        let delta = std::array::from_fn::<_, 3, _>(|i| point[i] - self.mean[i]);
        for (mean, d) in self.mean.iter_mut().zip(delta) {
            *mean += d / n;
        }
        for (i, row) in self.sum.iter_mut().enumerate() {
            for (j, sum) in row.iter_mut().enumerate().skip(i) {
                *sum += delta[i] * (point[j] - self.mean[j]);
            }
        }
    }

    fn matrix(&self) -> [[f64; 3]; 3] {
        let n = f64::from(self.count.max(1));
        std::array::from_fn(|i| std::array::from_fn(|j| self.sum[i.min(j)][i.max(j)] / n))
    }
}

fn horizontal_std(matrix: [[f64; 3]; 3]) -> f64 {
    let x = matrix[0][0];
    let z = matrix[2][2];
    let cross = matrix[0][2];
    // SteamVR uses +y up. Keep only the x and z components.
    ((x + z + (x - z).hypot(2.0 * cross)) / 2.0).max(0.0).sqrt()
}

fn second_std(matrix: [[f64; 3]; 3]) -> f64 {
    symmetric_eigen(matrix).0[1].max(0.0).sqrt()
}

/// Jacobi eigendecomposition of a real symmetric 3×3 matrix.
/// Eigenvalues are in descending order; each matching unit eigenvector is one row.
pub(super) fn symmetric_eigen(mut matrix: [[f64; 3]; 3]) -> ([f64; 3], [[f64; 3]; 3]) {
    let mut vectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale = matrix
        .iter()
        .flatten()
        .map(|v| v.abs())
        .fold(0.0_f64, f64::max);
    if !matrix.iter().flatten().all(|v| v.is_finite()) {
        return ([f64::NAN; 3], vectors);
    }
    if scale == 0.0 {
        return ([0.0; 3], vectors);
    }
    for entry in matrix.iter_mut().flatten() {
        *entry /= scale;
    }
    for _ in 0..32 {
        let off_diagonal = |i: usize, j: usize| matrix[i][j].abs();
        let mut pair = (0, 1);
        for other in [(0, 2), (1, 2)] {
            if off_diagonal(other.0, other.1) > off_diagonal(pair.0, pair.1) {
                pair = other;
            }
        }
        let (p, q) = pair;
        let cross = matrix[p][q];
        if cross.abs() <= f64::EPSILON {
            break;
        }
        let diagonals = [matrix[p][p], matrix[q][q]];
        let angle = 0.5 * (2.0 * cross).atan2(diagonals[1] - diagonals[0]);
        let (sin, cos) = angle.sin_cos();
        let rotate = |left, right| (cos * left - sin * right, sin * left + cos * right);
        let r = 3 - p - q;
        (matrix[r][p], matrix[r][q]) = rotate(matrix[r][p], matrix[r][q]);
        matrix[p][r] = matrix[r][p];
        matrix[q][r] = matrix[r][q];
        matrix[p][p] =
            cos * cos * diagonals[0] + sin * sin * diagonals[1] - 2.0 * sin * cos * cross;
        matrix[q][q] =
            sin * sin * diagonals[0] + cos * cos * diagonals[1] + 2.0 * sin * cos * cross;
        matrix[p][q] = 0.0;
        matrix[q][p] = 0.0;
        (vectors[p], vectors[q]) = (
            std::array::from_fn(|k| rotate(vectors[p][k], vectors[q][k]).0),
            std::array::from_fn(|k| rotate(vectors[p][k], vectors[q][k]).1),
        );
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| matrix[b][b].total_cmp(&matrix[a][a]));
    (
        order.map(|i| matrix[i][i] * scale),
        order.map(|i| vectors[i]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSITIONS: [Vec3; 4] = [
        Vec3::new(0.2, 0.0, 0.0),
        Vec3::new(-0.2, 0.0, 0.0),
        Vec3::new(0.0, 0.2, 0.0),
        Vec3::new(0.0, -0.2, 0.0),
    ];

    fn sample(index: u64, interval: Duration) -> CountSample {
        CountSample {
            at: interval * u32::try_from(index + 1).unwrap(),
            interval,
            position: POSITIONS[usize::try_from(index % 4).unwrap()],
            controller_speed: Some(0.2),
            tracker_speed: Some(0.2),
            paired: true,
            c4: true,
        }
    }

    #[test]
    fn eigenvectors_reconstruct_a_small_symmetric_matrix() {
        let matrix = [[2e-20, 1e-20, 0.0], [1e-20, 2e-20, 0.0], [0.0, 0.0, 0.0]];
        let (values, vectors) = symmetric_eigen(matrix);
        for (value, expected) in values.into_iter().zip([3e-20, 1e-20, 0.0]) {
            assert!((value - expected).abs() < 1e-33);
        }
        for (value, vector) in values.into_iter().zip(vectors) {
            for (row, direction) in matrix.iter().zip(vector) {
                let product: f64 = row.iter().zip(vector).map(|(a, b)| a * b).sum();
                assert!((product - value * direction).abs() < 1e-33);
            }
            let norm_square: f64 = vector.into_iter().map(|v| v * v).sum();
            assert!((norm_square - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn turning_without_spreading_and_lifting_do_not_satisfy_c4() {
        let config = CountConfig::default();
        let mut window = MotionWindow::default();
        for i in 0..150 {
            let at = Duration::from_millis(i * 33);
            let angle = at.as_secs_f64() * std::f64::consts::TAU;
            let position = Vec3::new(0.20 * angle.sin(), 0.0, 0.0);
            let velocity = Vec3::new(0.20 * std::f64::consts::TAU * angle.cos(), 0.0, 0.0);
            assert!(!window.observe(at, position, Some(velocity), &config));
        }
        let mut lift = MotionWindow::default();
        for i in 0..30 {
            let at = Duration::from_millis(i * 33);
            let position = Vec3::new(4.0, 0.3 * at.as_secs_f64(), 8.0);
            assert!(!lift.observe(at, position, Some(Vec3::new(0.0, 0.3, 0.0)), &config));
        }
    }

    #[test]
    fn a_wide_figure_eight_is_ready_without_counting_the_lift() {
        let config = CountConfig::default();
        let mut window = MotionWindow::default();
        let mut state = CountState::default();
        let mut previous = Duration::ZERO;
        let mut first_figure_eight = None;
        let mut accepted = 0;
        let mut total = 0;
        let mut ready_at = None;
        for frame in 0..=345 {
            let at = Duration::from_nanos(frame * 1_000_000_000 / 30);
            let seconds = at.as_secs_f64();
            let (position, velocity) = if seconds < 1.0 {
                (
                    Vec3::new(0.0, (seconds - 1.0) * 0.3, 0.0),
                    Vec3::new(0.0, 0.3, 0.0),
                )
            } else {
                let rate = std::f64::consts::TAU / 3.0;
                let angle = (seconds - 1.0) * rate;
                let position = Vec3::new(0.25 * angle.sin(), 0.15 * (2.0 * angle).sin(), 0.0);
                let velocity = Vec3::new(
                    0.25 * rate * angle.cos(),
                    0.30 * rate * (2.0 * angle).cos(),
                    0.0,
                );
                (position, velocity)
            };
            let c4 = window.observe(at, position, Some(velocity), &config);
            let speed = velocity.norm();
            let conditions = state.observe(
                CountSample {
                    at,
                    interval: at - previous,
                    position,
                    controller_speed: Some(speed),
                    tracker_speed: Some(speed),
                    paired: true,
                    c4,
                },
                &config,
            );
            previous = at;
            if seconds < 1.0 {
                assert!(!conditions.figure_eight());
                assert_eq!(state.progress(at, &config).peak, 0.0);
            }
            if conditions.figure_eight() {
                first_figure_eight.get_or_insert(at);
                accepted += 1;
            }
            total += usize::from(first_figure_eight.is_some());
            if state.progress(at, &config).ready {
                ready_at.get_or_insert(at);
            }
        }
        assert!(first_figure_eight.unwrap() <= Duration::from_millis(2500));
        assert!(accepted * 5 >= total * 4);
        assert!(ready_at.unwrap() <= Duration::from_millis(11500));
    }

    #[test]
    fn coverage_requires_all_three_limits_and_counts_each_interval_once() {
        let config = CountConfig::default();
        let interval = Duration::from_millis(10);
        let mut state = CountState::default();
        for index in 0..796 {
            let conditions = state.observe(sample(index, interval), &config);
            assert!(conditions.figure_eight());
        }
        let before = state.progress(Duration::from_millis(7960), &config);
        assert_eq!(before.duration, Duration::from_millis(7960));
        assert!(before.horizontal_std_m > 0.10 && before.second_std_m > 0.05);
        assert!(!before.ready);
        assert_eq!(before.progress, 98);
        for index in 796..800 {
            assert!(state.observe(sample(index, interval), &config).counted);
        }
        let ready = state.progress(Duration::from_secs(8), &config);
        assert!(ready.ready && ready.counting);
        assert_eq!(ready.last_counted, Some(Duration::from_secs(8)));
        assert_eq!(ready.progress, 98);
        state.lock();
        assert!(!state.observe(sample(800, interval), &config).counted);
        let locked = state.progress(Duration::from_millis(8500), &config);
        assert_eq!(locked.progress, 99);
        assert!(!locked.counting);
        assert_eq!(locked.counted_ms, ready.counted_ms);
    }

    #[test]
    fn a_new_pair_restarts_coverage_but_keeps_attempt_progress() {
        let config = CountConfig::default();
        let interval = Duration::from_millis(200);
        let now = Duration::from_secs(16);
        let mut state = CountState::default();
        for index in 0..72 {
            state.observe(sample(index, interval), &config);
        }
        let first = state.progress(now, &config);
        assert_eq!(first.duration, Duration::from_millis(7200));
        assert!((first.current - 0.9).abs() < 1e-12);
        assert!(first.counted_ms < 7200);
        state.reset_pair();
        let reset = state.progress(now, &config);
        assert_eq!(reset.current, 0.0);
        assert_eq!(reset.progress, first.progress);
        assert_eq!(reset.last_counted, first.last_counted);
        for index in 80..150 {
            assert!(!state.observe(sample(index, interval), &config).counted);
        }
        let second = state.progress(Duration::from_secs(30), &config);
        assert!(!second.ready);
        assert_eq!(second.counted_ms, first.counted_ms);
        assert_eq!(second.peak, first.peak);
        assert!(second.current < first.current);
    }
}
