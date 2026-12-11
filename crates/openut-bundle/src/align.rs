//! I/O-free alignment and numeric summaries of tracker bundle/recording samples.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::loss::LossReport;
use crate::{TimeBase, Timestamp};

const SECOND: i64 = 1_000_000;

#[derive(Clone, Copy, PartialEq)]
pub struct BundleSample {
    pub at: Timestamp,
    pub session: u64,
    pub status: u32,
    pub imu_position: Option<[f64; 3]>,
    pub inlier: Option<f64>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct PoseSample {
    pub at: i64,
    pub position: Option<[f64; 3]>,
    pub rotation_wxyz: Option<[f64; 4]>,
    pub angular_velocity_rad_s: Option<[f64; 3]>,
    pub state: Option<i8>,
    pub high_flags: u8,
    /// Classified at the recording/export boundary using the export's checks.
    pub rotation_invalid: bool,
    pub other_invalid: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OmittedSample {
    /// Only the selected tracker, report 0x28 and reason check_failed reach here.
    pub at: i64,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ByteSource {
    Pose,
    Report29,
}

impl ByteSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pose => "pose",
            Self::Report29 => "report29",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct ByteSample {
    pub at: i64,
    pub source: ByteSource,
    /// Zero-based payload offset, including the pose tail's 37.. offsets.
    pub offset: usize,
    pub value: u8,
}

impl fmt::Debug for BundleSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BundleSample")
            .field("at", &self.at)
            .field("session", &self.session)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for PoseSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoseSample")
            .field("at", &self.at)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for ByteSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteSample")
            .field("at", &self.at)
            .field("source", &self.source)
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlignConfig {
    pub search_s: f64,
    pub step_s: f64,
    pub displacement_s: f64,
    pub max_gap_s: f64,
    pub min_pairs: usize,
}

impl Default for AlignConfig {
    fn default() -> Self {
        Self {
            search_s: 3.0,
            step_s: 0.04,
            displacement_s: 0.2,
            max_gap_s: 0.5,
            min_pairs: 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alignment {
    /// Add to recording UTC to obtain the original bundle's clock. Bundle
    /// timestamps are never shifted here; display-only offsets belong to callers.
    pub offset_s: f64,
    pub paired_displacements: usize,
    pub squared_error: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlignSecond {
    pub at: i64,
    pub dongle_states: Vec<i8>,
    pub dongle_last_state: Option<i8>,
    pub high_flag_poses: u64,
    pub dongle_distance_m: Option<f64>,
    pub omitted: u64,
    pub bundle_statuses: Vec<u32>,
    pub imu_distance_m: Option<f64>,
    pub inlier_median: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ByteCorrelation {
    pub source: ByteSource,
    pub offset: usize,
    pub correlation: Option<f64>,
    pub pairs: u64,
    pub distinct_values: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawRange {
    pub loss: u64,
    pub session: u64,
    pub start: Timestamp,
    pub end: Timestamp,
    pub poses: u64,
    pub max_distance_m: Option<f64>,
    pub end_distance_m: Option<f64>,
    pub over_100m: u64,
    pub rotation: u64,
    pub other: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlignError {
    InvalidConfig,
    InvalidTimeline,
    RelativeTime,
    InsufficientData,
    NoMotion,
    AmbiguousOffset,
    TimeOverflow,
}

impl fmt::Display for AlignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid alignment configuration",
            Self::InvalidTimeline => "invalid alignment timeline",
            Self::RelativeTime => "alignment requires absolute timestamps",
            Self::InsufficientData => "not enough jointly tracked motion for alignment",
            Self::NoMotion => "motion does not vary enough to align clocks",
            Self::AmbiguousOffset => "clock offset is ambiguous",
            Self::TimeOverflow => "alignment timestamp overflow",
        })
    }
}
impl std::error::Error for AlignError {}

struct Point {
    at: i64,
    session: u64,
    position: Option<[f64; 3]>,
}

struct Series {
    points: Vec<Point>,
    /// Number of invalid edges through each point, allowing O(log n) window checks.
    breaks: Vec<usize>,
}

impl Series {
    fn new(points: Vec<Point>, max_gap: i64) -> Result<Self, AlignError> {
        let mut unique: Vec<Point> = Vec::with_capacity(points.len());
        for point in points {
            if let Some(previous) = unique.last() {
                if point.at < previous.at {
                    return Err(AlignError::InvalidTimeline);
                }
                if point.at == previous.at {
                    // Conflicting observations at one instant cannot support interpolation.
                    if point.session != previous.session || point.position != previous.position {
                        unique.last_mut().expect("previous point").position = None;
                    }
                    continue;
                }
            }
            unique.push(point);
        }
        let mut breaks = vec![0; unique.len()];
        for index in 1..unique.len() {
            let a = &unique[index - 1];
            let b = &unique[index];
            breaks[index] = breaks[index - 1]
                + usize::from(
                    a.position.is_none()
                        || b.position.is_none()
                        || a.session != b.session
                        || i128::from(b.at) - i128::from(a.at) > i128::from(max_gap),
                );
        }
        Ok(Self {
            points: unique,
            breaks,
        })
    }

    fn position(&self, at: i64) -> Option<([f64; 3], usize, usize)> {
        let after = self.points.partition_point(|point| point.at <= at);
        let left = after.checked_sub(1)?;
        let a = &self.points[left];
        let position = a.position?;
        if a.at == at {
            return Some((position, left, left));
        }
        let b = self.points.get(after)?;
        if self.breaks[after] != self.breaks[left] {
            return None;
        }
        let end = b.position?;
        let fraction = (i128::from(at) - i128::from(a.at)) as f64
            / (i128::from(b.at) - i128::from(a.at)) as f64;
        let interpolated =
            std::array::from_fn(|axis| position[axis] + (end[axis] - position[axis]) * fraction);
        finite(interpolated).then_some((interpolated, left, after))
    }

    fn displacement(&self, from: i64, to: i64) -> Option<f64> {
        let (a, low, _) = self.position(from)?;
        let (b, _, high) = self.position(to)?;
        (self.breaks[high] == self.breaks[low])
            .then(|| distance(a, b))
            .flatten()
    }
}

/// Uses the same jointly valid windows for every candidate. Endpoint positions
/// are linearly interpolated, never extrapolated or bridged across tracking loss.
pub fn estimate_offset(
    bundle: &[BundleSample],
    poses: &[PoseSample],
    config: AlignConfig,
) -> Result<Alignment, AlignError> {
    let search = positive_micros(config.search_s, true)?;
    let step = positive_micros(config.step_s, false)?;
    let width = positive_micros(config.displacement_s, false)?;
    let max_gap = positive_micros(config.max_gap_s, false)?;
    if config.min_pairs < 2 || search / step > 5000 || search % step != 0 {
        return Err(AlignError::InvalidConfig);
    }
    let bundle = bundle_series(bundle, max_gap)?;
    let poses = pose_series(poses, max_gap)?;
    let Some(first) = bundle.points.first() else {
        return Err(AlignError::InsufficientData);
    };
    let Some(last) = bundle.points.last() else {
        return Err(AlignError::InsufficientData);
    };
    let Some(pose_first) = poses.points.first() else {
        return Err(AlignError::InsufficientData);
    };
    let Some(pose_last) = poses.points.last() else {
        return Err(AlignError::InsufficientData);
    };
    let lower = first.at.max(add(pose_first.at, search)?);
    let upper = last.at.min(add(pose_last.at, -search)?);
    let mut pairs = Vec::new();
    // Walk only observed, interpolatable runs. Years between two short files
    // must not turn into years of candidate grid points.
    let mut index = 0;
    while index < bundle.points.len() {
        if bundle.points[index].position.is_none() {
            index += 1;
            continue;
        }
        let begin = index;
        while index + 1 < bundle.points.len() && bundle.breaks[index + 1] == bundle.breaks[begin] {
            index += 1;
        }
        let run_from = lower.max(bundle.points[begin].at);
        let run_to = upper.min(bundle.points[index].at);
        let mut at = run_from
            .div_euclid(width)
            .checked_mul(width)
            .ok_or(AlignError::TimeOverflow)?;
        if at < run_from {
            at = add(at, width)?;
        }
        while i128::from(at) + i128::from(width) <= i128::from(run_to) {
            let end = add(at, width)?;
            if let (Some(moved), Some(_)) = (
                bundle.displacement(at, end),
                poses.displacement(add(at, -search)?, add(end, search)?),
            ) {
                pairs.push((at, moved));
            }
            at = add(at, width)?;
        }
        index += 1;
    }
    if pairs.len() < config.min_pairs {
        return Err(AlignError::InsufficientData);
    }
    let min = pairs
        .iter()
        .map(|(_, value)| *value)
        .fold(f64::INFINITY, f64::min);
    let max = pairs
        .iter()
        .map(|(_, value)| *value)
        .fold(f64::NEG_INFINITY, f64::max);
    if max - min <= 1e-6 {
        return Err(AlignError::NoMotion);
    }
    let mut scores = Vec::new();
    let mut shift = -search;
    loop {
        let mut squared = 0.0;
        for (at, expected) in &pairs {
            let moved = poses
                .displacement(add(*at, -shift)?, add(add(*at, width)?, -shift)?)
                .ok_or(AlignError::InsufficientData)?;
            squared += (moved - expected).powi(2);
        }
        if !squared.is_finite() {
            return Err(AlignError::InsufficientData);
        }
        scores.push((shift, squared));
        if shift == search {
            break;
        }
        shift = add(shift, step)?;
    }
    let &(offset, score) = scores
        .iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("candidate grid");
    let tied: Vec<_> = scores
        .iter()
        .filter(|(_, value)| (*value - score).abs() <= 1e-12 * score.max(1.0))
        .map(|(shift, _)| *shift)
        .collect();
    if i128::from(*tied.last().expect("minimum score"))
        - i128::from(*tied.first().expect("minimum score"))
        > i128::from(step)
    {
        return Err(AlignError::AmbiguousOffset);
    }
    Ok(Alignment {
        offset_s: offset as f64 / SECOND as f64,
        paired_displacements: pairs.len(),
        squared_error: score,
    })
}

fn bundle_series(samples: &[BundleSample], max_gap: i64) -> Result<Series, AlignError> {
    let points = samples
        .iter()
        .map(|sample| {
            if sample.at.base != TimeBase::Absolute {
                return Err(AlignError::RelativeTime);
            }
            Ok(Point {
                at: sample.at.micros,
                session: sample.session,
                position: sample
                    .imu_position
                    .filter(|position| sample.status == 200 && finite(*position)),
            })
        })
        .collect::<Result<_, _>>()?;
    Series::new(points, max_gap)
}

fn pose_series(samples: &[PoseSample], max_gap: i64) -> Result<Series, AlignError> {
    Series::new(
        samples
            .iter()
            .map(|sample| Point {
                at: sample.at,
                session: 0,
                position: sample.position.filter(|position| {
                    sample.state == Some(2)
                        && !sample.rotation_invalid
                        && !sample.other_invalid
                        && finite(*position)
                        && norm(*position) <= 100.0
                }),
            })
            .collect(),
        max_gap,
    )
}

fn positive_micros(seconds: f64, zero_allowed: bool) -> Result<i64, AlignError> {
    let micros = (seconds * SECOND as f64).round();
    if !micros.is_finite()
        || seconds < 0.0
        || micros >= i64::MAX as f64
        || micros < 0.0
        || (!zero_allowed && micros == 0.0)
    {
        return Err(AlignError::InvalidConfig);
    }
    Ok(micros as i64)
}

fn offset(alignment: Alignment) -> Result<i64, AlignError> {
    let value = (alignment.offset_s * SECOND as f64).round();
    if !value.is_finite() || value >= i64::MAX as f64 || value <= i64::MIN as f64 {
        return Err(AlignError::InvalidConfig);
    }
    Ok(value as i64)
}

fn add(at: i64, delta: i64) -> Result<i64, AlignError> {
    at.checked_add(delta).ok_or(AlignError::TimeOverflow)
}
fn finite(position: [f64; 3]) -> bool {
    position.into_iter().all(f64::is_finite)
}
fn norm(position: [f64; 3]) -> f64 {
    position[0].hypot(position[1]).hypot(position[2])
}
fn distance(a: [f64; 3], b: [f64; 3]) -> Option<f64> {
    let value = norm(std::array::from_fn(|axis| a[axis] - b[axis]));
    value.is_finite().then_some(value)
}

#[derive(Default)]
struct SecondBucket {
    states: BTreeSet<i8>,
    last_state: Option<(i64, Option<i8>)>,
    high_flags: u64,
    dongle_first: Option<(i64, Option<[f64; 3]>)>,
    dongle_last: Option<(i64, Option<[f64; 3]>)>,
    omitted: u64,
    statuses: BTreeSet<u32>,
    imu_first: Option<(i64, Option<[f64; 3]>)>,
    imu_last: Option<(i64, Option<[f64; 3]>)>,
    inliers: Vec<f64>,
}

/// One row per observed second, including seconds containing only omitted reports.
/// Distances are first-to-last net displacement, not trajectory length.
pub fn public_table(
    bundle: &[BundleSample],
    poses: &[PoseSample],
    omitted: &[OmittedSample],
    alignment: Alignment,
) -> Result<Vec<AlignSecond>, AlignError> {
    let shift = offset(alignment)?;
    let mut buckets: BTreeMap<i64, SecondBucket> = BTreeMap::new();
    for sample in bundle {
        if sample.at.base != TimeBase::Absolute {
            return Err(AlignError::RelativeTime);
        }
        let at = sample.at.micros;
        let bucket = buckets.entry(second(at)?).or_default();
        bucket.statuses.insert(sample.status);
        if let Some(value) = sample.inlier.filter(|value| value.is_finite()) {
            bucket.inliers.push(value);
        }
        endpoints(
            &mut bucket.imu_first,
            &mut bucket.imu_last,
            at,
            sample.imu_position.filter(|position| finite(*position)),
        );
    }
    for sample in poses {
        let at = add(sample.at, shift)?;
        let bucket = buckets.entry(second(at)?).or_default();
        if let Some(state) = sample.state {
            bucket.states.insert(state);
        }
        if bucket.last_state.is_none_or(|(previous, _)| previous <= at) {
            bucket.last_state = Some((at, sample.state));
        }
        bucket.high_flags += u64::from(sample.high_flags & 0xf0 != 0);
        endpoints(
            &mut bucket.dongle_first,
            &mut bucket.dongle_last,
            at,
            sample.position.filter(|position| finite(*position)),
        );
    }
    for sample in omitted {
        buckets
            .entry(second(add(sample.at, shift)?)?)
            .or_default()
            .omitted += 1;
    }
    Ok(buckets
        .into_iter()
        .map(|(at, mut bucket)| AlignSecond {
            at,
            dongle_states: bucket.states.into_iter().collect(),
            dongle_last_state: bucket.last_state.and_then(|(_, state)| state),
            high_flag_poses: bucket.high_flags,
            dongle_distance_m: endpoint_distance(bucket.dongle_first, bucket.dongle_last),
            omitted: bucket.omitted,
            bundle_statuses: bucket.statuses.into_iter().collect(),
            imu_distance_m: endpoint_distance(bucket.imu_first, bucket.imu_last),
            inlier_median: median(&mut bucket.inliers),
        })
        .collect())
}

type Endpoint = Option<(i64, Option<[f64; 3]>)>;

fn endpoints(first: &mut Endpoint, last: &mut Endpoint, at: i64, position: Option<[f64; 3]>) {
    if first.is_none_or(|(previous, _)| at < previous) {
        *first = Some((at, position));
    }
    if last.is_none_or(|(previous, _)| previous <= at) {
        *last = Some((at, position));
    }
}

fn endpoint_distance(first: Endpoint, last: Endpoint) -> Option<f64> {
    distance(first?.1?, last?.1?)
}

fn second(at: i64) -> Result<i64, AlignError> {
    at.div_euclid(SECOND)
        .checked_mul(SECOND)
        .ok_or(AlignError::TimeOverflow)
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable_by(f64::total_cmp);
    let middle = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        values[middle - 1] / 2.0 + values[middle] / 2.0
    } else {
        values[middle]
    })
}

/// Each observed byte is paired with the median inlier in its aligned second.
/// No byte values, raw samples, coordinates or tracker identifiers are returned.
pub fn raw_correlate(
    bundle: &[BundleSample],
    bytes: &[ByteSample],
    alignment: Alignment,
) -> Result<Vec<ByteCorrelation>, AlignError> {
    let shift = offset(alignment)?;
    let mut inliers: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    for sample in bundle {
        if sample.at.base != TimeBase::Absolute {
            return Err(AlignError::RelativeTime);
        }
        if let Some(value) = sample.inlier.filter(|value| value.is_finite()) {
            inliers
                .entry(second(sample.at.micros)?)
                .or_default()
                .push(value);
        }
    }
    let medians: BTreeMap<_, _> = inliers
        .into_iter()
        .filter_map(|(at, mut values)| median(&mut values).map(|value| (at, value)))
        .collect();
    let mut columns: BTreeMap<(ByteSource, usize), Vec<(u8, f64)>> = BTreeMap::new();
    for sample in bytes {
        if sample.source == ByteSource::Pose && sample.offset < 37 {
            continue;
        }
        let pairs = columns.entry((sample.source, sample.offset)).or_default();
        if let Some(inlier) = medians.get(&second(add(sample.at, shift)?)?) {
            pairs.push((sample.value, *inlier));
        }
    }
    Ok(columns
        .into_iter()
        .map(|((source, offset), pairs)| {
            let values: Vec<_> = pairs.iter().map(|(value, _)| f64::from(*value)).collect();
            let inliers: Vec<_> = pairs.iter().map(|(_, inlier)| *inlier).collect();
            ByteCorrelation {
                source,
                offset,
                correlation: spearman(&values, &inliers),
                pairs: pairs.len() as u64,
                distinct_values: pairs
                    .iter()
                    .map(|(value, _)| *value)
                    .collect::<BTreeSet<_>>()
                    .len(),
            }
        })
        .collect())
}

fn spearman(a: &[f64], b: &[f64]) -> Option<f64> {
    if a.len() < 2 || a.len() != b.len() {
        return None;
    }
    let a = ranks(a);
    let b = ranks(b);
    let middle = (a.len() as f64 + 1.0) / 2.0;
    let (mut covariance, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (a, b) in a.into_iter().zip(b) {
        let (a, b) = (a - middle, b - middle);
        covariance += a * b;
        aa += a * a;
        bb += b * b;
    }
    if aa == 0.0 || bb == 0.0 {
        return None;
    }
    let value = covariance / aa.sqrt() / bb.sqrt();
    value.is_finite().then(|| value.clamp(-1.0, 1.0))
}

fn ranks(values: &[f64]) -> Vec<f64> {
    let mut indices: Vec<_> = (0..values.len()).collect();
    indices.sort_unstable_by(|a, b| values[*a].total_cmp(&values[*b]));
    let mut ranks = vec![0.0; values.len()];
    let mut begin = 0;
    while begin < indices.len() {
        let mut end = begin + 1;
        while end < indices.len() && values[indices[begin]] == values[indices[end]] {
            end += 1;
        }
        let rank = (begin as f64 + 1.0 + end as f64) / 2.0;
        for index in &indices[begin..end] {
            ranks[*index] = rank;
        }
        begin = end;
    }
    ranks
}

/// Raw poses are counted even when unreadable. Range is from the last valid
/// tracked position strictly before each half-open loss interval, never origin.
pub fn raw_range(
    report: &LossReport,
    poses: &[PoseSample],
    alignment: Alignment,
) -> Result<Vec<RawRange>, AlignError> {
    let shift = offset(alignment)?;
    for (index, sample) in poses.iter().enumerate() {
        add(sample.at, shift)?;
        if index > 0 && sample.at < poses[index - 1].at {
            return Err(AlignError::InvalidTimeline);
        }
    }
    let tracked: Vec<_> = poses
        .iter()
        .enumerate()
        .filter(|(_, sample)| valid_tracked(sample))
        .map(|(index, _)| index)
        .collect();
    let mut rows = Vec::new();
    for loss in &report.losses {
        if loss.start.base != TimeBase::Absolute || loss.end.base != TimeBase::Absolute {
            return Err(AlignError::RelativeTime);
        }
        if loss.end.micros < loss.start.micros {
            return Err(AlignError::InvalidTimeline);
        }
        let before = |at: i64, bound: i64| i128::from(at) + i128::from(shift) < i128::from(bound);
        let begin = poses.partition_point(|sample| before(sample.at, loss.start.micros));
        let end = poses.partition_point(|sample| before(sample.at, loss.end.micros));
        let baseline_index =
            tracked.partition_point(|index| before(poses[*index].at, loss.start.micros));
        let baseline = baseline_index
            .checked_sub(1)
            .and_then(|index| poses[tracked[index]].position);
        let mut row = RawRange {
            loss: loss.id,
            session: loss.session,
            start: loss.start,
            end: loss.end,
            poses: (end - begin) as u64,
            max_distance_m: None,
            end_distance_m: None,
            over_100m: 0,
            rotation: 0,
            other: 0,
        };
        for sample in &poses[begin..end] {
            let position = sample.position.filter(|position| finite(*position));
            row.over_100m += u64::from(position.is_some_and(|position| norm(position) > 100.0));
            row.rotation += u64::from(sample.rotation_invalid);
            row.other += u64::from(
                sample.other_invalid
                    || position.is_none()
                    || sample.state.is_none_or(|state| !(-1..=4).contains(&state)),
            );
            let moved = baseline.zip(position).and_then(|(a, b)| distance(a, b));
            if let Some(moved) = moved {
                row.max_distance_m = Some(
                    row.max_distance_m
                        .map_or(moved, |previous| previous.max(moved)),
                );
            }
            // A malformed final pose must not masquerade as an earlier end value.
            row.end_distance_m = moved;
        }
        row.max_distance_m = row.max_distance_m.and_then(one_decimal);
        row.end_distance_m = row.end_distance_m.and_then(one_decimal);
        rows.push(row);
    }
    Ok(rows)
}

fn valid_tracked(sample: &PoseSample) -> bool {
    sample.state == Some(2)
        && !sample.rotation_invalid
        && !sample.other_invalid
        && sample
            .position
            .is_some_and(|position| finite(position) && norm(position) <= 100.0)
}

fn one_decimal(value: f64) -> Option<f64> {
    let rounded = (value * 10.0).round() / 10.0;
    rounded.is_finite().then_some(rounded)
}
