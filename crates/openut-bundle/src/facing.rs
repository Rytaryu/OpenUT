//! Streaming camera-facing statistics for tracker bundle CSV records.

use crate::join::JoinedRow;
use crate::loss::{Kind, LossAnalyzer, LossConfig};
use crate::orient::{CameraAxis, EulerSpec, vector_angle_deg};
use crate::{Column, TimeBase};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

const SECOND_US: i64 = 1_000_000;
const DAY_US: i64 = 86_400 * SECOND_US;
const NOON_US: i64 = DAY_US / 2;
const MAX_INLIER: usize = 1000;

#[derive(Clone, Copy, Debug)]
pub struct FacingConfig {
    pub camera_axis: CameraAxis,
    pub euler: EulerSpec,
    pub heading_deg: f64,
    pub elev_deg: f64,
    pub height_m: f64,
    pub max_dt_s: f64,
    pub min_bin_s: f64,
    pub pre_s: f64,
    pub held_s: f64,
    pub stable_deg: f64,
    pub min_samples: usize,
    pub min_loss_s: f64,
}

impl Default for FacingConfig {
    fn default() -> Self {
        Self {
            camera_axis: CameraAxis::NegY,
            euler: EulerSpec::default(),
            heading_deg: 30.0,
            elev_deg: 15.0,
            height_m: 0.5,
            max_dt_s: 0.3,
            min_bin_s: 10.0,
            pre_s: 1.0,
            held_s: 10.0,
            stable_deg: 20.0,
            min_samples: 5,
            min_loss_s: 2.0,
        }
    }
}

impl FacingConfig {
    pub fn validate(self) -> Result<(), FacingError> {
        let durations = [
            self.max_dt_s,
            self.min_bin_s,
            self.pre_s,
            self.held_s,
            self.min_loss_s,
        ];
        if !(0.000_001..=360.0).contains(&self.heading_deg)
            || !(0.000_001..=180.0).contains(&self.elev_deg)
            || !self.height_m.is_finite()
            || self.height_m < 0.000_001
            || !(0.0..=180.0).contains(&self.stable_deg)
            || self.min_samples == 0
            || !durations
                .into_iter()
                .all(|s| (0.0..i64::MAX as f64 / SECOND_US as f64).contains(&s))
            || micros(self.max_dt_s) == 0
        {
            return Err(FacingError::InvalidConfig);
        }
        Ok(())
    }

    fn direction_bin(self, heading: f64, elev: f64) -> DirectionBin {
        let heading = rounded_millionths(heading.rem_euclid(360.0));
        let heading = if heading == 360.0 { 0.0 } else { heading };
        let elev = rounded_millionths(elev);
        let elev = if elev == 90.0 { 89.999_999 } else { elev };
        DirectionBin {
            heading: bin_start(heading, self.heading_deg, 0.0),
            elev: bin_start(elev, self.elev_deg, -90.0),
        }
    }

    fn height_bin(self, height: f64) -> Option<f64> {
        let height = rounded_millionths(height);
        let bin = bin_start(height, self.height_m, 0.0);
        bin.is_finite().then_some(bin)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SteamVr {
    pub yaw_deg: f64,
    pub y_m: f64,
    pub scale: f64,
}

impl SteamVr {
    fn valid(self) -> bool {
        self.yaw_deg.is_finite()
            && self.y_m.is_finite()
            && self.scale.is_finite()
            && self.scale > 0.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct InputRange {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

impl InputRange {
    fn contains(self, at: i64) -> bool {
        self.from.is_none_or(|from| from <= at) && self.to.is_none_or(|to| at < to)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FacingError {
    InvalidConfig,
    InvalidRange,
    InvalidTime,
    OutOfOrder,
    OverlappingInputs,
}

impl fmt::Display for FacingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid facing configuration",
            Self::InvalidRange => "input start must be earlier than its end",
            Self::InvalidTime => "facing requires valid absolute timestamps",
            Self::OutOfOrder => "facing input is not ordered",
            Self::OverlappingInputs => "facing input time ranges overlap",
        })
    }
}

impl std::error::Error for FacingError {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionBin {
    pub heading: f64,
    pub elev: f64,
}

#[derive(Debug)]
pub struct FacingBin {
    pub direction: DirectionBin,
    pub height_m: f64,
    pub tracking_s: f64,
    pub rows: u64,
    pub inlier_median: Option<f64>,
    pub inlier_p10: Option<u16>,
}

#[derive(Debug)]
pub struct FacingLoss {
    pub id: u64,
    pub start: i64,
    pub duration_s: f64,
    pub unfinished: bool,
    pub kind: Kind,
    pub counted: bool,
    pub pre: Option<DirectionBin>,
    pub held: Option<DirectionBin>,
    pub dir_from: Option<&'static str>,
    pub height_m: Option<f64>,
    pub turn_deg: Option<f64>,
}

#[derive(Debug)]
pub struct FacingNight {
    pub start: i64,
    pub tracking_s: f64,
    pub binned_s: f64,
    pub bins: Vec<FacingBin>,
    pub losses: Vec<FacingLoss>,
}

#[derive(Default)]
pub struct FacingInput {
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub no_rotation: u64,
    pub inlier_unusable: u64,
    nights: BTreeMap<i64, Night>,
}

// Internal keys use exact bits from the normalized lower bin edges, so histogram
// accumulation is independent of input order and never relies on float hashing.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct BinKey {
    heading: u64,
    elev: u64,
    height: u64,
}

impl BinKey {
    fn new(direction: DirectionBin, height: f64) -> Self {
        Self {
            heading: direction.heading.to_bits(),
            elev: direction.elev.to_bits(),
            height: height.to_bits(),
        }
    }
}

struct Histogram {
    time_us: i128,
    rows: u64,
    counts: Box<[u64; MAX_INLIER + 1]>,
}

impl Default for Histogram {
    fn default() -> Self {
        Self {
            time_us: 0,
            rows: 0,
            counts: Box::new([0; MAX_INLIER + 1]),
        }
    }
}

impl Histogram {
    fn value_at(&self, rank: u64) -> Option<u16> {
        let mut seen = 0;
        self.counts.iter().enumerate().find_map(|(value, count)| {
            seen += count;
            (seen > rank).then_some(value as u16)
        })
    }

    fn finish(self, key: BinKey, min_us: i64) -> FacingBin {
        let (mut median, mut p10) = (None, None);
        if self.time_us >= i128::from(min_us) && self.rows > 0 {
            let low = self.value_at((self.rows - 1) / 2);
            let high = self.value_at(self.rows / 2);
            median = low.zip(high).map(|(lo, hi)| f64::from(lo + hi) / 2.0);
            p10 = self.value_at((self.rows - 1) / 10);
        }
        FacingBin {
            direction: DirectionBin {
                heading: f64::from_bits(key.heading),
                elev: f64::from_bits(key.elev),
            },
            height_m: f64::from_bits(key.height),
            tracking_s: seconds(self.time_us),
            rows: self.rows,
            inlier_median: median,
            inlier_p10: p10,
        }
    }
}

#[derive(Default)]
struct Night {
    tracking_us: i128,
    binned_us: i128,
    bins: BTreeMap<BinKey, Histogram>,
    losses: Vec<FacingLoss>,
}

impl Night {
    fn merge(&mut self, other: Self) {
        self.tracking_us += other.tracking_us;
        self.binned_us += other.binned_us;
        self.losses.extend(other.losses);
        for (key, extra) in other.bins {
            let bin = self.bins.entry(key).or_default();
            bin.time_us += extra.time_us;
            bin.rows += extra.rows;
            for (count, more) in bin.counts.iter_mut().zip(extra.counts.iter()) {
                *count += more;
            }
        }
    }

    fn finish(mut self, start: i64, min_us: i64) -> FacingNight {
        let mut bins: Vec<_> = self
            .bins
            .into_iter()
            .map(|(key, histogram)| (histogram.time_us, histogram.finish(key, min_us)))
            .collect();
        bins.sort_by(|(left_us, a), (right_us, b)| {
            right_us
                .cmp(left_us)
                .then_with(|| a.direction.heading.total_cmp(&b.direction.heading))
                .then_with(|| a.direction.elev.total_cmp(&b.direction.elev))
                .then_with(|| a.height_m.total_cmp(&b.height_m))
        });
        self.losses.sort_by_key(|loss| (loss.start, loss.id));
        for (index, loss) in self.losses.iter_mut().enumerate() {
            loss.id = index as u64 + 1;
        }
        FacingNight {
            start,
            tracking_s: seconds(self.tracking_us),
            binned_s: seconds(self.binned_us),
            bins: bins.into_iter().map(|(_, bin)| bin).collect(),
            losses: self.losses,
        }
    }
}

pub fn merge_inputs(
    config: FacingConfig,
    inputs: Vec<FacingInput>,
) -> Result<Vec<FacingNight>, FacingError> {
    config.validate()?;
    let mut spans: Vec<_> = inputs
        .iter()
        .filter_map(|input| input.first.zip(input.last))
        .collect();
    spans.sort_unstable();
    if spans.windows(2).any(|pair| pair[0].1 >= pair[1].0) {
        return Err(FacingError::OverlappingInputs);
    }

    let mut nights = BTreeMap::<i64, Night>::new();
    for input in inputs {
        for (start, night) in input.nights {
            nights.entry(start).or_default().merge(night);
        }
    }
    Ok(nights
        .into_iter()
        .map(|(start, night)| night.finish(start, micros(config.min_bin_s)))
        .collect())
}

#[derive(Clone, Copy)]
struct TrackingRow {
    at: i64,
    bin: Option<BinKey>,
}

#[derive(Clone, Copy)]
struct DirectionSample {
    at: i64,
    vector: [f64; 3],
    height: Option<f64>,
}

struct OpenDirection {
    id: u64,
    at: i64,
    night: i64,
    pre: Option<[f64; 3]>,
    height: Option<f64>,
    held: Vec<[f64; 3]>,
}

struct LossDirections {
    at: i64,
    night: i64,
    pre: Option<DirectionBin>,
    held: Option<DirectionBin>,
    height: Option<f64>,
    turn_deg: Option<f64>,
}

/// Consumes joined rows in order, applying the same loss analysis as bundle losses.
pub struct FacingAnalyzer {
    config: FacingConfig,
    range: InputRange,
    clock_offset_us: i64,
    utc_offset_us: i64,
    steamvr: Option<SteamVr>,
    report: FacingInput,
    analyzer: LossAnalyzer<'static>,
    session: Option<u64>,
    previous: Option<TrackingRow>,
    recent: VecDeque<DirectionSample>,
    open: Option<OpenDirection>,
    loss_directions: BTreeMap<u64, LossDirections>,
}

impl FacingAnalyzer {
    pub fn new(
        config: FacingConfig,
        loss: LossConfig,
        range: InputRange,
        clock_offset_us: i64,
        utc_minutes: i16,
        steamvr: Option<SteamVr>,
    ) -> Result<Self, FacingError> {
        config.validate()?;
        if steamvr.is_some_and(|transform| !transform.valid()) {
            return Err(FacingError::InvalidConfig);
        }
        if range
            .from
            .zip(range.to)
            .is_some_and(|(from, to)| from >= to)
        {
            return Err(FacingError::InvalidRange);
        }
        Ok(Self {
            config,
            range,
            clock_offset_us,
            utc_offset_us: i64::from(utc_minutes) * 60 * SECOND_US,
            steamvr,
            report: FacingInput::default(),
            analyzer: LossAnalyzer::new(loss).map_err(|_| FacingError::InvalidConfig)?,
            session: None,
            previous: None,
            recent: VecDeque::new(),
            open: None,
            loss_directions: BTreeMap::new(),
        })
    }

    pub fn push(&mut self, input: JoinedRow) -> Result<(), FacingError> {
        let row = &input.row;
        let at = row
            .time
            .micros
            .checked_add(self.clock_offset_us)
            .filter(|_| row.time.base == TimeBase::Absolute)
            .ok_or(FacingError::InvalidTime)?;
        let night = self.night_at(at)?;
        let in_range = self.range.contains(at);
        let tracked = row.status() == 200;
        let vector = row
            .vector(Column::ImuRot)
            .and_then(|angles| self.config.euler.rotation(angles))
            .map(|rotation| rotation.camera_direction(self.config.camera_axis));
        let height = row.vector(Column::ImuPos).map(|position| position[1]);
        let inlier = row
            .number(Column::Inlier)
            .filter(|value| (0.0..=MAX_INLIER as f64).contains(value) && value.fract() == 0.0);
        let session = input.session;
        self.analyzer
            .push(input)
            .map_err(|_| FacingError::OutOfOrder)?;

        if self.session == Some(session) {
            if let Some(previous) = self.previous.take() {
                self.track_interval(previous, at);
            }
        } else {
            self.session = Some(session);
            self.previous = None;
            self.recent.clear();
        }

        if in_range {
            let report = &mut self.report;
            report.first = Some(report.first.map_or(at, |first| first.min(at)));
            report.last = Some(report.last.map_or(at, |last| last.max(at)));
            report.nights.entry(night).or_default();
        }

        while self
            .recent
            .front()
            .is_some_and(|row| row.at < at.saturating_sub(micros(self.config.pre_s)))
        {
            self.recent.pop_front();
        }
        self.observe_loss(at, night, in_range, vector);

        if tracked {
            if let Some(vector) = vector {
                self.recent
                    .push_back(DirectionSample { at, vector, height });
            }
            let bin = vector.zip(height).and_then(|(vector, height)| {
                let direction = self.bin_direction(vector);
                self.bin_height(height)
                    .map(|height| BinKey::new(direction, height))
            });
            if in_range {
                if bin.is_none() {
                    self.report.no_rotation += 1;
                }
                if inlier.is_none() {
                    self.report.inlier_unusable += 1;
                }
            }
            let usable = bin.zip(inlier);
            if in_range && let Some((key, value)) = usable {
                let bin = self
                    .report
                    .nights
                    .entry(night)
                    .or_default()
                    .bins
                    .entry(key)
                    .or_default();
                bin.rows += 1;
                bin.counts[value as usize] += 1;
            }
            self.previous = Some(TrackingRow {
                at,
                bin: usable.map(|(key, _)| key),
            });
        }
        Ok(())
    }

    fn night_at(&self, at: i64) -> Result<i64, FacingError> {
        let local_since_noon =
            (at.rem_euclid(DAY_US) + self.utc_offset_us - NOON_US).rem_euclid(DAY_US);
        at.checked_sub(local_since_noon)
            .ok_or(FacingError::InvalidTime)
    }

    fn track_interval(&mut self, row: TrackingRow, next: i64) {
        let mut at = self.range.from.map_or(row.at, |from| from.max(row.at));
        let cap = row.at.saturating_add(micros(self.config.max_dt_s));
        let end = next.min(cap).min(self.range.to.unwrap_or(i64::MAX));
        while at < end {
            // at is no earlier than row.at, whose local day was already validated.
            let Ok(night) = self.night_at(at) else {
                return;
            };
            let stop = end.min(night.saturating_add(DAY_US));
            let duration = i128::from(stop) - i128::from(at);
            let totals = self.report.nights.entry(night).or_default();
            totals.tracking_us += duration;
            if let Some(key) = row.bin {
                totals.binned_us += duration;
                totals.bins.entry(key).or_default().time_us += duration;
            }
            at = stop;
        }
    }

    fn bin_direction(&self, vector: [f64; 3]) -> DirectionBin {
        let (heading, elev) = direction_angles(vector);
        let heading = self
            .steamvr
            .map_or(heading, |transform| heading - transform.yaw_deg);
        self.config.direction_bin(heading, elev)
    }

    fn bin_height(&self, height: f64) -> Option<f64> {
        self.config.height_bin(
            self.steamvr
                .map_or(height, |transform| height * transform.scale + transform.y_m),
        )
    }

    fn observe_loss(&mut self, at: i64, night: i64, in_range: bool, vector: Option<[f64; 3]>) {
        let active = self.analyzer.open_loss();
        if self
            .open
            .as_ref()
            .is_some_and(|open| Some(open.id) != active.map(|(id, _)| id))
        {
            self.close_direction();
        }
        if let Some((id, true)) = active.filter(|_| in_range) {
            let pre = stable_direction(
                self.recent
                    .iter()
                    .filter(|row| row.at < at)
                    .map(|row| row.vector),
                self.config,
            );
            let mut height_count = 0;
            let mut height = 0.0;
            for value in self
                .recent
                .iter()
                .filter(|row| row.at < at)
                .filter_map(|row| row.height)
            {
                height_count += 1;
                height += value;
            }
            self.open = Some(OpenDirection {
                id,
                at,
                night,
                pre,
                height: (height_count >= self.config.min_samples)
                    .then(|| height / height_count as f64),
                held: Vec::new(),
            });
        }
        if let Some(open) = &mut self.open
            && let Some(vector) = vector
            && at.saturating_sub(open.at) <= micros(self.config.held_s)
        {
            open.held.push(vector);
        }
    }

    fn close_direction(&mut self) {
        if let Some(open) = self.open.take() {
            let held = stable_direction(open.held.iter().copied(), self.config);
            let directions = LossDirections {
                at: open.at,
                night: open.night,
                pre: open.pre.map(|pre| self.bin_direction(pre)),
                held: held.map(|held| self.bin_direction(held)),
                height: open.height.and_then(|height| self.bin_height(height)),
                turn_deg: open
                    .pre
                    .zip(held)
                    .map(|(pre, held)| vector_angle_deg(pre, held)),
            };
            self.loss_directions.insert(open.id, directions);
        }
    }

    pub fn finish(mut self) -> FacingInput {
        self.close_direction();
        for loss in self.analyzer.finish().losses {
            if let Some(direction) = self.loss_directions.remove(&loss.id) {
                let dir_from = direction
                    .pre
                    .map(|_| "pre")
                    .or_else(|| direction.held.map(|_| "held"));
                self.report
                    .nights
                    .entry(direction.night)
                    .or_default()
                    .losses
                    .push(FacingLoss {
                        id: loss.id,
                        start: direction.at,
                        duration_s: loss.duration_s,
                        unfinished: loss.unfinished,
                        kind: loss.kind,
                        counted: dir_from.is_some()
                            && loss.duration_s >= self.config.min_loss_s
                            && loss.kind != Kind::FrameGap,
                        pre: direction.pre,
                        held: direction.held,
                        dir_from,
                        height_m: direction.height,
                        turn_deg: direction.turn_deg,
                    });
            }
        }
        self.report
    }
}

fn direction_angles([x, y, z]: [f64; 3]) -> (f64, f64) {
    (
        x.atan2(-z).to_degrees(),
        y.clamp(-1.0, 1.0).asin().to_degrees(),
    )
}

fn stable_direction(
    mut samples: impl Iterator<Item = [f64; 3]> + Clone,
    config: FacingConfig,
) -> Option<[f64; 3]> {
    let mut count = 0;
    let sum = samples.clone().fold([0.0_f64; 3], |sum, next| {
        count += 1;
        std::array::from_fn(|index| sum[index] + next[index])
    });
    let length = sum[0].hypot(sum[1]).hypot(sum[2]);
    if count < config.min_samples || length <= f64::EPSILON {
        return None;
    }
    let mean = sum.map(|value| value / length);
    samples
        .all(|sample| vector_angle_deg(sample, mean) <= config.stable_deg)
        .then_some(mean)
}

fn micros(seconds: f64) -> i64 {
    (seconds * SECOND_US as f64).round() as i64
}

fn seconds(micros: i128) -> f64 {
    micros as f64 / SECOND_US as f64
}

fn rounded_millionths(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn bin_start(value: f64, width: f64, origin: f64) -> f64 {
    let index = (((value - origin) * 1_000_000.0).round() / (width * 1_000_000.0)).floor();
    let result = rounded_millionths(origin + index * width);
    if result == 0.0 { 0.0 } else { result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Row, Timestamp};

    const AT: i64 = 1_800_000_000 * SECOND_US;

    fn row(at: i64, session: u64, status: u32, yaw: f64, inlier: Option<f64>) -> JoinedRow {
        let mut values = BTreeMap::from([
            (
                Column::ImuRot,
                vec![yaw.to_radians(), 137.0_f64.to_radians(), 0.0],
            ),
            (Column::ImuPos, vec![0.0, 0.6, 0.0]),
        ]);
        if let Some(inlier) = inlier {
            values.insert(Column::Inlier, vec![inlier]);
        }
        JoinedRow {
            session,
            file: 0,
            row: Row {
                line: 0,
                time: Timestamp {
                    micros: AT + at,
                    base: TimeBase::Absolute,
                },
                status,
                values,
                map_state: None,
                raw_fields: BTreeMap::new(),
            },
        }
    }

    fn analyze(config: FacingConfig, rows: Vec<JoinedRow>) -> (FacingInput, Vec<FacingNight>) {
        let mut analyzer = FacingAnalyzer::new(
            config,
            LossConfig::default(),
            InputRange::default(),
            0,
            0,
            None,
        )
        .unwrap();
        for row in rows {
            analyzer.push(row).unwrap();
        }
        let report = analyzer.finish();
        let stats = FacingInput {
            first: report.first,
            last: report.last,
            no_rotation: report.no_rotation,
            inlier_unusable: report.inlier_unusable,
            ..FacingInput::default()
        };
        (stats, merge_inputs(config, vec![report]).unwrap())
    }

    #[test]
    fn euler_rotation_and_camera_axis_match_hand_calculated_directions() {
        let config = FacingConfig::default();
        let rotation = config
            .euler
            .rotation([-156.0_f64.to_radians(), 137.0_f64.to_radians(), 0.0])
            .unwrap();
        let (h, e) = direction_angles(rotation.camera_direction(config.camera_axis));
        assert_eq!((h * 10.0).round(), 1560.0);
        assert_eq!((e * 10.0).round(), 470.0);
        assert_eq!(
            config.direction_bin(h, e),
            DirectionBin {
                heading: 150.0,
                elev: 45.0
            }
        );

        let (h, e) = direction_angles(rotation.camera_direction(CameraAxis::PosZ));
        assert_eq!((h * 10.0).round(), 1560.0);
        assert_eq!((e * 10.0).round(), -430.0);
        assert_eq!(
            config.direction_bin(h, e),
            DirectionBin {
                heading: 150.0,
                elev: -45.0
            }
        );
    }

    #[test]
    fn includes_lower_edges_and_wraps_only_after_rounding() {
        let config = FacingConfig::default();
        for (h, e, heading, elev) in [
            (29.9, 14.9, 0.0, 0.0),
            (30.1, 15.1, 30.0, 15.0),
            (359.999_999_6, 90.0, 0.0, 75.0),
            (-0.000_000_4, -0.0, 0.0, 0.0),
            (359.999_999, -90.0, 330.0, -90.0),
        ] {
            let bin = config.direction_bin(h, e);
            assert_eq!(bin.heading.to_bits(), f64::to_bits(heading));
            assert_eq!(bin.elev.to_bits(), f64::to_bits(elev));
        }
        for (height, expected) in [(-0.01, -0.5), (0.49, 0.0), (0.51, 0.5)] {
            assert_eq!(
                config.height_bin(height).map(f64::to_bits),
                Some(f64::to_bits(expected))
            );
        }
    }

    #[test]
    fn tracks_only_until_the_next_row_even_when_it_begins_a_loss() {
        let mut rows = Vec::new();
        for cycle in 0..40 {
            let at = cycle * 3_040_000;
            rows.push(row(at, 1, 200, -156.0, Some(32.0)));
            rows.push(row(at + 40_000, 1, 301, -156.0, None));
        }
        rows.push(row(40 * 3_040_000, 1, 200, -156.0, Some(32.0)));
        let (_, nights) = analyze(FacingConfig::default(), rows);
        let night = &nights[0];
        assert_eq!(night.tracking_s, 1.6);
        assert_eq!(night.binned_s, 1.6);
        assert_eq!(night.bins[0].rows, 41);
        assert_eq!(night.bins[0].inlier_median, None);
        assert_eq!(night.bins[0].inlier_p10, None);
    }

    #[test]
    fn caps_row_time_excludes_invalid_bins_and_ends_each_session_on_its_last_row() {
        let config = FacingConfig {
            min_bin_s: 0.3,
            ..FacingConfig::default()
        };
        let mut bad_rotation = row(2_000_000, 1, 200, -156.0, Some(55.0));
        bad_rotation.row.values.remove(&Column::ImuRot);
        let (input, nights) = analyze(
            config,
            vec![
                row(0, 1, 200, -156.0, Some(2.0)),
                bad_rotation,
                row(2_100_000, 1, 200, -156.0, Some(1_001.0)),
                row(2_200_000, 1, 200, -156.0, Some(7.0)),
                row(2_300_000, 2, 200, -156.0, Some(1_000.0)),
                row(2_400_000, 2, 200, -156.0, Some(8.0)),
            ],
        );
        assert_eq!(input.no_rotation, 1);
        assert_eq!(input.inlier_unusable, 1);
        let night = &nights[0];
        assert_eq!(night.tracking_s, 0.6);
        assert_eq!(night.binned_s, 0.4);
        let bin = &night.bins[0];
        assert_eq!(bin.rows, 4);
        assert_eq!(bin.inlier_median, Some(7.5));
        assert_eq!(bin.inlier_p10, Some(2));
    }

    fn loss_rows(
        start: i64,
        session: u64,
        preceding_gap: i64,
        held_samples: i64,
        changing: bool,
    ) -> Vec<JoinedRow> {
        let tracked = (0..9).map(|i| {
            let yaw = if changing && i < 4 { -66.0 } else { -156.0 };
            row(start + i * 100_000, session, 200, yaw, Some(32.0))
        });
        let loss_start = start + 800_000 + preceding_gap;
        let lost =
            (0..held_samples).map(|i| row(loss_start + i * 100_000, session, 301, -156.0, None));
        let recovery = row(
            loss_start + held_samples * 100_000,
            session,
            200,
            -156.0,
            Some(32.0),
        );
        tracked.chain(lost).chain([recovery]).collect()
    }

    #[test]
    fn stationary_losses_use_pre_and_moving_losses_fall_back_to_held() {
        let mut rows = Vec::new();
        for trial in 0..3 {
            rows.extend(loss_rows(
                trial * 10 * SECOND_US,
                trial as u64 + 1,
                100_000,
                30,
                false,
            ));
        }
        rows.extend(loss_rows(30 * SECOND_US, 4, 100_000, 30, true));
        let (_, nights) = analyze(FacingConfig::default(), rows);
        let losses = &nights[0].losses;
        assert_eq!(losses.len(), 4);
        let expected = Some(DirectionBin {
            heading: 150.0,
            elev: 45.0,
        });
        for loss in &losses[..3] {
            assert!(loss.counted);
            assert_eq!(loss.dir_from, Some("pre"));
            assert_eq!(loss.pre, expected);
            assert_eq!(loss.held, expected);
            assert_eq!(loss.turn_deg, Some(0.0));
        }
        let moving = &losses[3];
        assert!(moving.counted);
        assert_eq!(moving.pre, None);
        assert_eq!(moving.held, expected);
        assert_eq!(moving.dir_from, Some("held"));
        assert_eq!(moving.height_m, Some(0.5));
        assert_eq!(moving.turn_deg, None);
    }

    #[test]
    fn short_losses_and_lk2_frame_gaps_are_excluded_even_with_stable_directions() {
        let mut rows = loss_rows(0, 1, 100_000, 15, false);
        let mut frame_gap = loss_rows(10 * SECOND_US, 2, 500_000, 30, false);
        for sample in &mut frame_gap[9..] {
            sample.file = 1;
        }
        rows.extend(frame_gap);
        let (_, nights) = analyze(FacingConfig::default(), rows);
        let losses = &nights[0].losses;
        assert_eq!(losses.len(), 2);
        assert_eq!(losses[0].duration_s, 1.5);
        assert!(losses[0].dir_from.is_some());
        assert!(!losses[0].counted);
        assert_eq!(losses[1].kind, Kind::FrameGap);
        assert_eq!(losses[1].duration_s, 3.0);
        assert!(losses[1].dir_from.is_some());
        assert!(!losses[1].counted);
    }
}
