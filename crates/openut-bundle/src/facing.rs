//! Streaming camera-facing statistics for tracker bundle and dongle records.

use crate::join::JoinedRow;
use crate::loss::{Kind, LossAnalyzer, LossConfig};
use crate::orient::{CameraAxis, EulerSpec, Rotation, vector_angle_deg};
use crate::reloc::{RelocAnalyzer, RelocStartup, RelocSummary, RelocWindow};
use crate::{Column, TimeBase, TimeConfig};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
    pub reloc_pre_s: f64,
    pub held_s: f64,
    pub stable_deg: f64,
    pub min_samples: usize,
    pub min_loss_s: f64,
    pub long_loss_s: f64,
    pub near_deg: f64,
    pub top_bins: usize,
    pub dongle_gap_s: f64,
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
            reloc_pre_s: 1.0,
            held_s: 10.0,
            stable_deg: 20.0,
            min_samples: 5,
            min_loss_s: 2.0,
            long_loss_s: 60.0,
            near_deg: 15.0,
            top_bins: 10,
            dongle_gap_s: 5.0,
        }
    }
}

impl FacingConfig {
    pub fn validate(self) -> Result<(), FacingError> {
        let durations = [
            self.max_dt_s,
            self.min_bin_s,
            self.pre_s,
            self.reloc_pre_s,
            self.held_s,
            self.min_loss_s,
            self.long_loss_s,
            self.dongle_gap_s,
        ];
        if !(0.000_001..=360.0).contains(&self.heading_deg)
            || !(0.000_001..=180.0).contains(&self.elev_deg)
            || !self.height_m.is_finite()
            || self.height_m < 0.000_001
            || !(0.0..=180.0).contains(&self.stable_deg)
            || !(0.0..=180.0).contains(&self.near_deg)
            || self.min_samples == 0
            || self.top_bins == 0
            || !durations
                .into_iter()
                .all(|s| (0.0..i64::MAX as f64 / SECOND_US as f64).contains(&s))
            || micros(self.max_dt_s) == 0
            || micros(self.dongle_gap_s) == 0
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
    tracking_us: i128,
}

pub struct FacingLoss {
    pub id: u64,
    pub start: i64,
    pub duration_s: f64,
    pub unfinished: bool,
    pub kind: Option<Kind>,
    pub ended: Option<DongleLossEnd>,
    pub counted: bool,
    pub pre: Option<DirectionBin>,
    pub held: Option<DirectionBin>,
    pub dir_from: Option<&'static str>,
    pub height_m: Option<f64>,
    pub turn_deg: Option<f64>,
    pub group: Option<u64>,
    pub reloc: Option<RelocSummary>,
    // Exact means are needed across bin boundaries, but are never report data.
    direction: Option<[f64; 3]>,
}

impl fmt::Debug for FacingLoss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FacingLoss")
            .field("id", &self.id)
            .field("start", &self.start)
            .field("duration_s", &self.duration_s)
            .field("unfinished", &self.unfinished)
            .field("kind", &self.kind)
            .field("ended", &self.ended)
            .field("counted", &self.counted)
            .field("pre", &self.pre)
            .field("held", &self.held)
            .field("dir_from", &self.dir_from)
            .field("height_m", &self.height_m)
            .field("turn_deg", &self.turn_deg)
            .field("group", &self.group)
            .field("reloc", &self.reloc)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DongleLossEnd {
    Tracking,
    OtherState,
    Gap,
    RecordEnd,
}

impl DongleLossEnd {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tracking => "tracking",
            Self::OtherState => "other_state",
            Self::Gap => "gap",
            Self::RecordEnd => "record_end",
        }
    }
}

#[derive(Debug)]
pub struct FacingNight {
    pub start: i64,
    pub tracking_s: f64,
    pub binned_s: f64,
    pub bins: Vec<FacingBin>,
    pub losses: Vec<FacingLoss>,
    pub maps: Vec<FacingMap>,
}

/// Parsed map numbers and an anonymized alias, supplied by the I/O adapter.
#[derive(Debug)]
pub struct FacingMapEvent {
    pub loaded_at: Option<i64>,
    pub map: Option<String>,
    pub map_created: Option<String>,
    pub kf_loaded: Option<u64>,
    pub kf_saved: Option<u64>,
    pub mp_loaded: Option<u64>,
    pub mp_saved: Option<u64>,
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct FacingMap {
    pub map: Option<String>,
    pub map_created: Option<String>,
    pub kf_loaded: Option<u64>,
    pub kf_saved: Option<u64>,
    pub kf_change: Option<i128>,
    pub mp_loaded: Option<u64>,
    pub mp_saved: Option<u64>,
}

#[derive(Debug)]
pub struct FacingSummary {
    pub nights: Vec<FacingNight>,
    pub loss_bins: Vec<FacingLossBin>,
    pub repeats: Vec<FacingRepeat>,
    pub top_bins: Vec<FacingTopBin>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FacingLossBinKey {
    pub direction: DirectionBin,
    pub height_m: Option<f64>,
}

#[derive(Debug)]
pub struct FacingLossBin {
    pub direction: DirectionBin,
    pub height_m: Option<f64>,
    pub losses: u64,
    pub lost_s: f64,
    pub longest_s: f64,
    pub long_losses: u64,
    pub nights: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub struct FacingLossRef {
    pub night: i64,
    pub id: u64,
}

#[derive(Debug)]
pub struct FacingRepeat {
    pub id: u64,
    pub count: u64,
    pub lost_s: f64,
    pub longest_s: f64,
    pub spread_deg: f64,
    pub bins: Vec<FacingLossBinKey>,
    pub losses: Vec<FacingLossRef>,
}

#[derive(Debug)]
pub struct FacingTopBin {
    pub direction: DirectionBin,
    pub height_m: f64,
    pub tracking_s: f64,
    pub by_night: Vec<FacingTopNight>,
}

#[derive(Debug)]
pub struct FacingTopNight {
    pub night: i64,
    pub tracking_s: f64,
    pub inlier_median: Option<f64>,
}

#[derive(Default)]
pub struct FacingInput {
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub no_rotation: u64,
    pub inlier_unusable: u64,
    nights: BTreeMap<i64, Night>,
    reloc_losses: Vec<RelocWindow>,
    reloc_startup: Vec<RelocStartup>,
}

impl FacingInput {
    /// Preserve every loss for unique assignment, then aggregate only output IDs.
    pub fn relocation(&self, time: TimeConfig, offset_us: i64, pre_s: f64) -> RelocAnalyzer {
        let selected: BTreeSet<_> = self
            .nights
            .values()
            .flat_map(|night| night.losses.iter().map(|loss| loss.id))
            .collect();
        let losses = self
            .reloc_losses
            .iter()
            .map(|loss| RelocWindow {
                selected: selected.contains(&loss.id),
                ..*loss
            })
            .collect();
        RelocAnalyzer::new(
            time,
            offset_us,
            micros(pre_s),
            losses,
            self.reloc_startup.clone(),
        )
    }

    pub fn add_relocation(&mut self, values: &BTreeMap<u64, RelocSummary>) {
        for loss in self.nights.values_mut().flat_map(|night| &mut night.losses) {
            loss.reloc = values.get(&loss.id).cloned();
        }
    }

    /// Times are already clock-corrected; aliases must be shared by the caller.
    pub fn add_maps(
        &mut self,
        events: impl IntoIterator<Item = FacingMapEvent>,
        range: InputRange,
        utc_minutes: i16,
    ) -> Result<(), FacingError> {
        let utc_offset_us = i64::from(utc_minutes) * 60 * SECOND_US;
        for event in events {
            let at = match event.loaded_at {
                Some(at) if range.contains(at) => at,
                Some(_) => continue,
                None => match self.last {
                    Some(last) => last,
                    None => continue,
                },
            };
            let night = night_at(at, utc_offset_us)?;
            let map = FacingMap {
                map: event.map,
                map_created: event.map_created,
                kf_loaded: event.kf_loaded,
                kf_saved: event.kf_saved,
                kf_change: event
                    .kf_loaded
                    .zip(event.kf_saved)
                    .map(|(loaded, saved)| i128::from(saved) - i128::from(loaded)),
                mp_loaded: event.mp_loaded,
                mp_saved: event.mp_saved,
            };
            self.nights.entry(night).or_default().maps.push((at, map));
        }
        Ok(())
    }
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
        let inliers: u64 = self.counts.iter().sum();
        if self.time_us >= i128::from(min_us) && inliers > 0 {
            let low = self.value_at((inliers - 1) / 2);
            let high = self.value_at(inliers / 2);
            median = low.zip(high).map(|(lo, hi)| f64::from(lo + hi) / 2.0);
            p10 = self.value_at((inliers - 1) / 10);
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
            tracking_us: self.time_us,
        }
    }
}

#[derive(Default)]
struct Night {
    tracking_us: i128,
    binned_us: i128,
    bins: BTreeMap<BinKey, Histogram>,
    losses: Vec<FacingLoss>,
    maps: Vec<(i64, FacingMap)>,
}

impl Night {
    fn merge(&mut self, other: Self) {
        self.tracking_us += other.tracking_us;
        self.binned_us += other.binned_us;
        self.losses.extend(other.losses);
        self.maps.extend(other.maps);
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
        self.maps.sort_unstable();
        FacingNight {
            start,
            tracking_s: seconds(self.tracking_us),
            binned_s: seconds(self.binned_us),
            bins: bins.into_iter().map(|(_, bin)| bin).collect(),
            losses: self.losses,
            maps: self.maps.into_iter().map(|(_, map)| map).collect(),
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

/// Combines all input nights and derives summaries without retaining input rows.
pub fn summarize(
    config: FacingConfig,
    inputs: Vec<FacingInput>,
) -> Result<FacingSummary, FacingError> {
    let mut nights = merge_inputs(config, inputs)?;
    let loss_bins = loss_bins(&nights, config.long_loss_s);
    let repeats = repeat_groups(&mut nights, config.near_deg);
    let top_bins = top_bins(&nights, config.top_bins);
    Ok(FacingSummary {
        nights,
        loss_bins,
        repeats,
        top_bins,
    })
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct LossBinKey {
    heading: u64,
    elev: u64,
    height: Option<u64>,
}

impl LossBinKey {
    fn from_loss(loss: &FacingLoss) -> Option<Self> {
        let direction = match loss.dir_from {
            Some("pre") => loss.pre,
            Some("held") => loss.held,
            _ => None,
        }?;
        Some(Self {
            heading: direction.heading.to_bits(),
            elev: direction.elev.to_bits(),
            height: loss.height_m.map(f64::to_bits),
        })
    }

    fn finish(self) -> FacingLossBinKey {
        FacingLossBinKey {
            direction: DirectionBin {
                heading: f64::from_bits(self.heading),
                elev: f64::from_bits(self.elev),
            },
            height_m: self.height.map(f64::from_bits),
        }
    }
}

fn compare_loss_bins(a: FacingLossBinKey, b: FacingLossBinKey) -> std::cmp::Ordering {
    a.direction
        .heading
        .total_cmp(&b.direction.heading)
        .then_with(|| a.direction.elev.total_cmp(&b.direction.elev))
        .then_with(|| match (a.height_m, b.height_m) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
}

fn loss_bins(nights: &[FacingNight], long_loss_s: f64) -> Vec<FacingLossBin> {
    let mut bins = BTreeMap::<LossBinKey, (FacingLossBin, BTreeSet<i64>)>::new();
    for night in nights {
        for loss in night.losses.iter().filter(|loss| loss.counted) {
            let Some(key) = LossBinKey::from_loss(loss) else {
                continue;
            };
            let location = key.finish();
            let (bin, seen) = bins.entry(key).or_insert_with(|| {
                (
                    FacingLossBin {
                        direction: location.direction,
                        height_m: location.height_m,
                        losses: 0,
                        lost_s: 0.0,
                        longest_s: 0.0,
                        long_losses: 0,
                        nights: 0,
                    },
                    BTreeSet::new(),
                )
            });
            bin.losses += 1;
            bin.lost_s += loss.duration_s;
            bin.longest_s = bin.longest_s.max(loss.duration_s);
            bin.long_losses += u64::from(loss.duration_s >= long_loss_s);
            seen.insert(night.start);
        }
    }
    let mut bins: Vec<_> = bins
        .into_values()
        .map(|(mut bin, seen)| {
            bin.nights = seen.len();
            bin
        })
        .collect();
    bins.sort_by(|a, b| {
        compare_loss_bins(
            FacingLossBinKey {
                direction: a.direction,
                height_m: a.height_m,
            },
            FacingLossBinKey {
                direction: b.direction,
                height_m: b.height_m,
            },
        )
    });
    bins
}

fn repeat_groups(nights: &mut [FacingNight], near_deg: f64) -> Vec<FacingRepeat> {
    let mut losses: Vec<_> = nights
        .iter()
        .enumerate()
        .flat_map(|(night, report)| {
            report
                .losses
                .iter()
                .enumerate()
                .filter_map(move |(index, loss)| {
                    loss.direction
                        .filter(|_| loss.counted)
                        .map(|direction| (night, index, direction))
                })
        })
        .collect();
    losses.sort_by_key(|&(night, loss, _)| {
        let loss = &nights[night].losses[loss];
        (loss.start, nights[night].start, loss.id)
    });
    let direction = |index: usize| losses[index].2;
    let mut parents: Vec<_> = (0..losses.len()).collect();
    for right in 0..losses.len() {
        for left in 0..right {
            let angle = vector_angle_deg(direction(left), direction(right));
            // Include the mathematical boundary despite trig roundoff.
            if angle <= near_deg + 64.0 * f64::EPSILON * 180.0 {
                let a = component_root(&parents, left);
                let b = component_root(&parents, right);
                parents[a.max(b)] = a.min(b);
            }
        }
    }
    let mut components = BTreeMap::<usize, Vec<usize>>::new();
    for index in 0..losses.len() {
        components
            .entry(component_root(&parents, index))
            .or_default()
            .push(index);
    }
    let mut repeats = Vec::new();
    for members in components.into_values().filter(|group| group.len() > 1) {
        let id = repeats.len() as u64 + 1;
        let mut group = FacingRepeat {
            id,
            count: members.len() as u64,
            lost_s: 0.0,
            longest_s: 0.0,
            spread_deg: 0.0,
            bins: Vec::new(),
            losses: Vec::new(),
        };
        let mut bins = BTreeSet::new();
        for (position, &index) in members.iter().enumerate() {
            let (night, loss_index, _) = losses[index];
            let loss = &nights[night].losses[loss_index];
            group.lost_s += loss.duration_s;
            group.longest_s = group.longest_s.max(loss.duration_s);
            group.losses.push(FacingLossRef {
                night: nights[night].start,
                id: loss.id,
            });
            if let Some(bin) = LossBinKey::from_loss(loss) {
                bins.insert(bin);
            }
            for &other in &members[..position] {
                group.spread_deg = group
                    .spread_deg
                    .max(vector_angle_deg(direction(index), direction(other)));
            }
        }
        group.bins = bins.into_iter().map(LossBinKey::finish).collect();
        group.bins.sort_by(|a, b| compare_loss_bins(*a, *b));
        repeats.push(group);
    }
    for group in &repeats {
        for reference in &group.losses {
            if let Some(night) = nights
                .iter_mut()
                .find(|night| night.start == reference.night)
                && let Some(loss) = night.losses.iter_mut().find(|loss| loss.id == reference.id)
            {
                loss.group = Some(group.id);
            }
        }
    }
    repeats
}

fn component_root(parents: &[usize], mut index: usize) -> usize {
    while parents[index] != index {
        index = parents[index];
    }
    index
}

fn top_bins(nights: &[FacingNight], limit: usize) -> Vec<FacingTopBin> {
    let mut totals = BTreeMap::<BinKey, i128>::new();
    for night in nights {
        for bin in &night.bins {
            *totals
                .entry(BinKey::new(bin.direction, bin.height_m))
                .or_default() += bin.tracking_us;
        }
    }
    let mut totals: Vec<_> = totals.into_iter().collect();
    let location = |key: BinKey| FacingLossBinKey {
        direction: DirectionBin {
            heading: f64::from_bits(key.heading),
            elev: f64::from_bits(key.elev),
        },
        height_m: Some(f64::from_bits(key.height)),
    };
    totals.sort_by(|(a, a_us), (b, b_us)| {
        b_us.cmp(a_us)
            .then_with(|| compare_loss_bins(location(*a), location(*b)))
    });
    totals
        .into_iter()
        .take(limit)
        .map(|(key, tracking_us)| {
            let direction = DirectionBin {
                heading: f64::from_bits(key.heading),
                elev: f64::from_bits(key.elev),
            };
            let height_m = f64::from_bits(key.height);
            let by_night = nights
                .iter()
                .map(|night| {
                    let bin = night
                        .bins
                        .iter()
                        .find(|bin| BinKey::new(bin.direction, bin.height_m) == key);
                    FacingTopNight {
                        night: night.start,
                        tracking_s: bin.map_or(0.0, |bin| bin.tracking_s),
                        inlier_median: bin.and_then(|bin| bin.inlier_median),
                    }
                })
                .collect();
            FacingTopBin {
                direction,
                height_m,
                tracking_s: seconds(tracking_us),
                by_night,
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
struct TrackingRow {
    at: i64,
    bin: Option<BinKey>,
}

#[derive(Clone, Copy)]
struct DirectionSample {
    at: i64,
    vector: Option<[f64; 3]>,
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
    direction: Option<[f64; 3]>,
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
                self.recent.push_back(DirectionSample {
                    at,
                    vector: Some(vector),
                    height,
                });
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
        night_at(at, self.utc_offset_us)
    }

    fn track_interval(&mut self, row: TrackingRow, next: i64) {
        track_interval(
            &mut self.report,
            self.config,
            self.range,
            self.utc_offset_us,
            row,
            next,
        );
    }

    fn bin_direction(&self, vector: [f64; 3]) -> DirectionBin {
        bin_direction(self.config, self.steamvr, vector)
    }

    fn bin_height(&self, height: f64) -> Option<f64> {
        bin_height(self.config, self.steamvr, height)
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
            self.open = Some(start_direction(id, at, night, &self.recent, self.config));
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
            let id = open.id;
            let directions = finish_direction(open, self.config, self.steamvr);
            self.loss_directions.insert(id, directions);
        }
    }

    pub fn finish(mut self) -> FacingInput {
        self.close_direction();
        let losses = self.analyzer.finish();
        // Every endpoint comes from a row checked for offset overflow by push.
        self.report.reloc_startup = losses
            .startup
            .iter()
            .map(|startup| RelocStartup {
                start: startup.start.micros.saturating_add(self.clock_offset_us),
                end: startup.end.micros.saturating_add(self.clock_offset_us),
                unfinished: startup.unfinished,
            })
            .collect();
        for loss in losses.losses {
            self.report.reloc_losses.push(RelocWindow {
                id: loss.id,
                session: loss.session,
                start: loss.start.micros.saturating_add(self.clock_offset_us),
                end: loss.end.micros.saturating_add(self.clock_offset_us),
                unfinished: loss.unfinished,
                selected: false,
            });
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
                        kind: Some(loss.kind),
                        ended: None,
                        counted: dir_from.is_some()
                            && loss.duration_s >= self.config.min_loss_s
                            && loss.kind != Kind::FrameGap,
                        pre: direction.pre,
                        held: direction.held,
                        dir_from,
                        height_m: direction.height,
                        turn_deg: direction.turn_deg,
                        group: None,
                        reloc: None,
                        direction: direction.direction,
                    });
            }
        }
        self.report
    }
}

/// A selected tracker's pose. Invalid numeric components remain absent without
/// removing the state or timestamp that ends the preceding pose's interval.
#[derive(Clone, Copy)]
pub struct DonglePose {
    pub at: i64,
    pub position: Option<[f64; 3]>,
    pub rotation_wxyz: Option<[f64; 4]>,
    pub state: Option<i8>,
}

impl fmt::Debug for DonglePose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DonglePose")
            .field("at", &self.at)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Reduces one recording session without retaining its poses. Unlike bundle
/// loss classification, dongle losses are consecutive states 3/4 after state 2.
pub struct DongleFacingAnalyzer {
    config: FacingConfig,
    range: InputRange,
    utc_offset_us: i64,
    steamvr: Option<SteamVr>,
    report: FacingInput,
    previous: Option<TrackingRow>,
    recent: VecDeque<DirectionSample>,
    open: Option<OpenDirection>,
    last_at: Option<i64>,
    tracked_once: bool,
}

impl DongleFacingAnalyzer {
    pub fn new(
        config: FacingConfig,
        range: InputRange,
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
            utc_offset_us: i64::from(utc_minutes) * 60 * SECOND_US,
            steamvr,
            report: FacingInput::default(),
            previous: None,
            recent: VecDeque::new(),
            open: None,
            last_at: None,
            tracked_once: false,
        })
    }

    pub fn push(&mut self, pose: DonglePose) -> Result<(), FacingError> {
        let at = pose.at;
        let night = night_at(at, self.utc_offset_us)?;
        if self.last_at.is_some_and(|last| at < last) {
            return Err(FacingError::OutOfOrder);
        }
        if let Some(previous) = self.previous.take() {
            track_interval(
                &mut self.report,
                self.config,
                self.range,
                self.utc_offset_us,
                previous,
                at,
            );
        }
        if let Some(last) = self.last_at
            && i128::from(at) - i128::from(last) > i128::from(micros(self.config.dongle_gap_s))
        {
            self.close_loss(last, DongleLossEnd::Gap);
            self.recent.clear();
        }
        self.last_at = Some(at);

        let in_range = self.range.contains(at);
        if in_range {
            self.report.first.get_or_insert(at);
            self.report.last = Some(at);
            self.report.nights.entry(night).or_default();
        }
        let vector = pose
            .rotation_wxyz
            .and_then(Rotation::from_quaternion)
            .map(|rotation| rotation.camera_direction(self.config.camera_axis));
        let height = pose
            .position
            .filter(|position| position.iter().all(|value| value.is_finite()))
            .map(|position| position[1]);
        while self
            .recent
            .front()
            .is_some_and(|row| row.at < at.saturating_sub(micros(self.config.pre_s)))
        {
            self.recent.pop_front();
        }

        let lost = matches!(pose.state, Some(3 | 4));
        if !lost {
            self.close_loss(
                at,
                if pose.state == Some(2) {
                    DongleLossEnd::Tracking
                } else {
                    DongleLossEnd::OtherState
                },
            );
        } else if self.tracked_once && self.open.is_none() {
            self.open = Some(start_direction(0, at, night, &self.recent, self.config));
        }
        if pose.state == Some(3)
            && let Some(open) = &mut self.open
            && let Some(vector) = vector
            && i128::from(at) - i128::from(open.at) <= i128::from(micros(self.config.held_s))
        {
            open.held.push(vector);
        }

        if pose.state == Some(2) {
            self.tracked_once = true;
            self.recent
                .push_back(DirectionSample { at, vector, height });
            let bin = vector.zip(height).and_then(|(vector, height)| {
                let direction = bin_direction(self.config, self.steamvr, vector);
                bin_height(self.config, self.steamvr, height)
                    .map(|height| BinKey::new(direction, height))
            });
            if in_range {
                if let Some(key) = bin {
                    self.report
                        .nights
                        .entry(night)
                        .or_default()
                        .bins
                        .entry(key)
                        .or_default()
                        .rows += 1;
                } else {
                    self.report.no_rotation += 1;
                }
            }
            self.previous = Some(TrackingRow { at, bin });
        }
        Ok(())
    }

    fn close_loss(&mut self, at: i64, ended: DongleLossEnd) {
        let Some(open) = self.open.take() else {
            return;
        };
        if !self.range.contains(open.at) {
            return;
        }
        let duration_s = seconds(i128::from(at) - i128::from(open.at));
        let direction = finish_direction(open, self.config, self.steamvr);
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
                id: 0, // Assigned by night when inputs are combined.
                start: direction.at,
                duration_s,
                unfinished: ended == DongleLossEnd::RecordEnd,
                kind: None,
                ended: Some(ended),
                counted: dir_from.is_some() && duration_s >= self.config.min_loss_s,
                pre: direction.pre,
                held: direction.held,
                dir_from,
                height_m: direction.height,
                turn_deg: direction.turn_deg,
                group: None,
                reloc: None,
                direction: direction.direction,
            });
    }

    pub fn finish(mut self) -> FacingInput {
        // The last selected pose is the measured end. Do not extrapolate from
        // another tracker, a footer, or the absence of a recording footer.
        if let Some(last) = self.last_at {
            self.close_loss(last, DongleLossEnd::RecordEnd);
        }
        self.report
    }
}

fn start_direction(
    id: u64,
    at: i64,
    night: i64,
    recent: &VecDeque<DirectionSample>,
    config: FacingConfig,
) -> OpenDirection {
    let pre = stable_direction(
        recent
            .iter()
            .filter(|row| row.at < at)
            .filter_map(|row| row.vector),
        config,
    );
    let mut height_count = 0;
    let mut height = 0.0;
    for value in recent
        .iter()
        .filter(|row| row.at < at)
        .filter_map(|row| row.height)
    {
        height_count += 1;
        height += value;
    }
    OpenDirection {
        id,
        at,
        night,
        pre,
        height: (height_count >= config.min_samples).then(|| height / height_count as f64),
        held: Vec::new(),
    }
}

fn finish_direction(
    open: OpenDirection,
    config: FacingConfig,
    steamvr: Option<SteamVr>,
) -> LossDirections {
    let held = stable_direction(open.held.iter().copied(), config);
    LossDirections {
        at: open.at,
        night: open.night,
        pre: open.pre.map(|pre| bin_direction(config, steamvr, pre)),
        held: held.map(|held| bin_direction(config, steamvr, held)),
        height: open
            .height
            .and_then(|height| bin_height(config, steamvr, height)),
        turn_deg: open
            .pre
            .zip(held)
            .map(|(pre, held)| vector_angle_deg(pre, held)),
        direction: open
            .pre
            .or(held)
            .map(|vector| reference_direction(steamvr, vector)),
    }
}

fn bin_direction(config: FacingConfig, steamvr: Option<SteamVr>, vector: [f64; 3]) -> DirectionBin {
    let (heading, elev) = direction_angles(vector);
    let heading = steamvr.map_or(heading, |transform| heading - transform.yaw_deg);
    config.direction_bin(heading, elev)
}

fn reference_direction(steamvr: Option<SteamVr>, [x, y, z]: [f64; 3]) -> [f64; 3] {
    match steamvr {
        None => [x, y, z],
        Some(transform) => {
            let (sine, cosine) = transform.yaw_deg.to_radians().sin_cos();
            [cosine * x + sine * z, y, cosine * z - sine * x]
        }
    }
}

fn bin_height(config: FacingConfig, steamvr: Option<SteamVr>, height: f64) -> Option<f64> {
    config.height_bin(steamvr.map_or(height, |transform| height * transform.scale + transform.y_m))
}

fn track_interval(
    report: &mut FacingInput,
    config: FacingConfig,
    range: InputRange,
    utc_offset_us: i64,
    row: TrackingRow,
    next: i64,
) {
    let mut at = range.from.map_or(row.at, |from| from.max(row.at));
    let cap = row.at.saturating_add(micros(config.max_dt_s));
    let end = next.min(cap).min(range.to.unwrap_or(i64::MAX));
    while at < end {
        let Ok(night) = night_at(at, utc_offset_us) else {
            return;
        };
        let stop = end.min(night.saturating_add(DAY_US));
        let duration = i128::from(stop) - i128::from(at);
        let totals = report.nights.entry(night).or_default();
        totals.tracking_us += duration;
        if let Some(key) = row.bin {
            totals.binned_us += duration;
            totals.bins.entry(key).or_default().time_us += duration;
        }
        at = stop;
    }
}

fn night_at(at: i64, utc_offset_us: i64) -> Result<i64, FacingError> {
    let local_since_noon = (at.rem_euclid(DAY_US) + utc_offset_us - NOON_US).rem_euclid(DAY_US);
    at.checked_sub(local_since_noon)
        .ok_or(FacingError::InvalidTime)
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
        assert_eq!(losses[1].kind, Some(Kind::FrameGap));
        assert_eq!(losses[1].duration_s, 3.0);
        assert!(losses[1].dir_from.is_some());
        assert!(!losses[1].counted);
    }

    fn vector(heading: f64, elev: f64) -> [f64; 3] {
        let (h_sin, h_cos) = heading.to_radians().sin_cos();
        let (e_sin, e_cos) = elev.to_radians().sin_cos();
        [h_sin * e_cos, e_sin, -h_cos * e_cos]
    }

    fn input_with_losses(at: i64, specs: &[(f64, f64, Option<f64>, f64, bool)]) -> FacingInput {
        let config = FacingConfig::default();
        let night = night_at(at, 0).unwrap();
        let losses = specs
            .iter()
            .enumerate()
            .map(
                |(index, &(heading, elev, height_m, duration_s, counted))| FacingLoss {
                    id: index as u64 + 1,
                    start: at + index as i64 * 100 * SECOND_US,
                    duration_s,
                    unfinished: false,
                    kind: Some(Kind::VisualFeatures),
                    ended: None,
                    counted,
                    pre: Some(config.direction_bin(heading, elev)),
                    held: None,
                    dir_from: Some("pre"),
                    height_m,
                    turn_deg: None,
                    group: None,
                    reloc: None,
                    direction: Some(vector(heading, elev)),
                },
            )
            .collect();
        FacingInput {
            first: Some(at),
            last: Some(at + specs.len() as i64 * 100 * SECOND_US),
            nights: BTreeMap::from([(
                night,
                Night {
                    losses,
                    ..Night::default()
                },
            )]),
            ..FacingInput::default()
        }
    }

    #[test]
    fn loss_bins_combine_nights_keep_unknown_height_and_exclude_uncounted() {
        let first = input_with_losses(
            AT,
            &[
                (156.0, 47.0, Some(0.5), 60.0, true),
                (157.0, 48.0, None, 80.0, true),
                (156.0, 47.0, Some(0.5), 1.0, false),
            ],
        );
        let second = input_with_losses(AT + DAY_US, &[(158.0, 49.0, Some(0.5), 12.0, true)]);
        let report = summarize(FacingConfig::default(), vec![second, first]).unwrap();
        assert_eq!(report.loss_bins.len(), 2);
        let unknown = &report.loss_bins[0];
        assert_eq!(unknown.height_m, None);
        assert_eq!(
            (unknown.losses, unknown.lost_s, unknown.nights),
            (1, 80.0, 1)
        );
        let bin = &report.loss_bins[1];
        assert_eq!(bin.height_m, Some(0.5));
        assert_eq!((bin.losses, bin.lost_s, bin.longest_s), (2, 72.0, 60.0));
        assert_eq!((bin.long_losses, bin.nights), (1, 2));
        assert_eq!(report.repeats[0].count, 3);
        assert_eq!(report.nights[0].losses[2].group, None);
    }

    #[test]
    fn repeats_are_transitive_use_exact_angles_and_have_chronological_ids() {
        let inputs = || {
            vec![
                input_with_losses(
                    AT,
                    &[
                        (0.0, 0.0, Some(0.5), 3.0, true),
                        (12.0, 0.0, Some(0.5), 4.0, true),
                        (150.0, 14.9, None, 5.0, true),
                        (250.0, 0.0, Some(0.5), 6.0, true),
                    ],
                ),
                input_with_losses(
                    AT + DAY_US,
                    &[
                        (24.0, 0.0, Some(0.5), 7.0, true),
                        (150.0, 15.1, None, 8.0, true),
                        (270.0, 0.0, Some(0.5), 9.0, true),
                    ],
                ),
            ]
        };
        let report = summarize(FacingConfig::default(), inputs()).unwrap();
        assert_eq!(report.repeats.len(), 2);
        let chain = &report.repeats[0];
        assert_eq!(
            (chain.id, chain.count, chain.lost_s, chain.longest_s),
            (1, 3, 14.0, 7.0)
        );
        assert!((chain.spread_deg - 24.0).abs() < 1e-10);
        assert_eq!(chain.bins.len(), 1);
        assert_eq!(chain.losses[0].id, 1);
        assert_eq!(chain.losses[1].id, 2);
        assert_eq!(chain.losses[2].night, report.nights[1].start);
        assert_eq!(report.repeats[1].bins.len(), 2);
        assert_eq!(report.repeats[1].id, 2);
        assert!((report.repeats[1].spread_deg - 0.2).abs() < 1e-10);
        assert_eq!(report.nights[0].losses[3].group, None);
        assert_eq!(report.nights[1].losses[2].group, None);
        let mut reversed = inputs();
        reversed.reverse();
        let reversed = summarize(FacingConfig::default(), reversed).unwrap();
        assert_eq!(format!("{report:?}"), format!("{reversed:?}"));
    }

    #[test]
    fn repeat_threshold_includes_fifteen_degrees_and_excludes_twenty() {
        for (difference, count) in [(10.0, 1), (15.0, 1), (15.000_001, 0), (20.0, 0)] {
            let input = input_with_losses(
                AT,
                &[
                    (0.0, 0.0, None, 3.0, true),
                    (difference, 0.0, None, 4.0, true),
                ],
            );
            let report = summarize(FacingConfig::default(), vec![input]).unwrap();
            assert_eq!(report.repeats.len(), count, "angle {difference}");
        }
    }

    #[test]
    fn replay_preserves_precise_directions_across_elevation_bin_boundaries() {
        let mut inputs = Vec::new();
        for (day, elev) in [(0, 14.9), (1, 15.1)] {
            let mut analyzer = FacingAnalyzer::new(
                FacingConfig::default(),
                LossConfig::default(),
                InputRange::default(),
                0,
                0,
                None,
            )
            .unwrap();
            for mut row in loss_rows(day * DAY_US, 1, 100_000, 30, false) {
                row.row.values.insert(
                    Column::ImuRot,
                    vec![-127.0_f64.to_radians(), (90.0_f64 + elev).to_radians(), 0.0],
                );
                analyzer.push(row).unwrap();
            }
            inputs.push(analyzer.finish());
        }
        let report = summarize(FacingConfig::default(), inputs).unwrap();
        assert_eq!(report.loss_bins.len(), 2);
        assert_eq!(report.repeats.len(), 1);
        assert_eq!(report.repeats[0].bins.len(), 2);
        assert!((report.repeats[0].spread_deg - 0.2).abs() < 1e-10);
        assert_eq!(report.nights[0].losses[0].group, Some(1));
        assert_eq!(report.nights[1].losses[0].group, Some(1));
    }

    #[test]
    fn top_bins_select_ten_by_combined_time_with_missing_nights() {
        let mut first = input_with_losses(AT, &[]);
        let mut second = input_with_losses(AT + DAY_US, &[]);
        for index in 0..11 {
            let direction = DirectionBin {
                heading: index as f64 * 30.0,
                elev: -15.0,
            };
            let key = BinKey::new(direction, -0.5);
            let mut histogram = Histogram {
                time_us: i128::from((11 - index) * SECOND_US),
                rows: 1,
                ..Histogram::default()
            };
            histogram.counts[30] = 1;
            first
                .nights
                .values_mut()
                .next()
                .unwrap()
                .bins
                .insert(key, histogram);
            if index == 10 {
                let mut histogram = Histogram {
                    time_us: 20 * i128::from(SECOND_US),
                    rows: 1,
                    ..Histogram::default()
                };
                histogram.counts[90] = 1;
                second
                    .nights
                    .values_mut()
                    .next()
                    .unwrap()
                    .bins
                    .insert(key, histogram);
            }
        }
        let config = FacingConfig {
            min_bin_s: 1.0,
            ..FacingConfig::default()
        };
        let report = summarize(config, vec![second, first]).unwrap();
        assert_eq!(report.top_bins.len(), 10);
        assert_eq!(report.top_bins[0].direction.heading, 300.0);
        assert_eq!(report.top_bins[0].tracking_s, 21.0);
        assert_eq!(report.top_bins[0].by_night[0].inlier_median, Some(30.0));
        assert_eq!(report.top_bins[0].by_night[1].inlier_median, Some(90.0));
        assert!(
            !report
                .top_bins
                .iter()
                .any(|bin| bin.direction.heading == 270.0)
        );
        assert_eq!(report.top_bins[1].by_night[1].tracking_s, 0.0);
        assert_eq!(report.top_bins[1].by_night[1].inlier_median, None);
        assert_eq!(report.top_bins[1].height_m, -0.5);
    }

    #[test]
    fn top_bin_time_ties_use_exact_microseconds_then_numeric_bin_edges() {
        let mut first = input_with_losses(AT, &[]);
        let mut second = input_with_losses(AT + DAY_US, &[]);
        for (input, elev, time_us) in [(&mut first, -15.0, 300_000), (&mut second, 0.0, 200_000)] {
            input.nights.values_mut().next().unwrap().bins.insert(
                BinKey::new(DirectionBin { heading: 0.0, elev }, -0.5),
                Histogram {
                    time_us,
                    ..Histogram::default()
                },
            );
        }
        first.nights.values_mut().next().unwrap().bins.insert(
            BinKey::new(
                DirectionBin {
                    heading: 0.0,
                    elev: 0.0,
                },
                -0.5,
            ),
            Histogram {
                time_us: 100_000,
                ..Histogram::default()
            },
        );
        let report = summarize(FacingConfig::default(), vec![first, second]).unwrap();
        assert_eq!(report.top_bins[0].tracking_s, 0.3);
        assert_eq!(report.top_bins[1].tracking_s, 0.3);
        assert_eq!(report.top_bins[0].direction.elev, -15.0);
    }

    #[test]
    fn repeats_compare_directions_in_each_inputs_reference_frame() {
        let mut inputs = Vec::new();
        for (day, heading, yaw_deg) in [(0, 127.0_f64, 8.0), (1, 167.0, 48.0)] {
            let mut analyzer = FacingAnalyzer::new(
                FacingConfig::default(),
                LossConfig::default(),
                InputRange::default(),
                0,
                0,
                Some(SteamVr {
                    yaw_deg,
                    y_m: 0.0,
                    scale: 1.0,
                }),
            )
            .unwrap();
            for mut row in loss_rows(day * DAY_US, 1, 100_000, 30, false) {
                row.row.values.get_mut(&Column::ImuRot).unwrap()[0] = -heading.to_radians();
                analyzer.push(row).unwrap();
            }
            inputs.push(analyzer.finish());
        }
        let report = summarize(FacingConfig::default(), inputs).unwrap();
        assert_eq!(report.repeats.len(), 1);
        assert_eq!(report.repeats[0].spread_deg, 0.0);
        assert_eq!(report.repeats[0].bins.len(), 1);
    }

    #[test]
    fn map_events_use_loaded_time_or_last_input_night_and_only_same_record_delta() {
        let mut input = input_with_losses(AT, &[]);
        input.last = Some(AT + DAY_US);
        let event = |loaded_at, kf_loaded, kf_saved| FacingMapEvent {
            loaded_at,
            map: Some("MAP-A".to_owned()),
            map_created: Some("2026-12-07 21:55:05".to_owned()),
            kf_loaded,
            kf_saved,
            mp_loaded: Some(900),
            mp_saved: Some(912),
        };
        input
            .add_maps(
                [
                    event(Some(AT), Some(120), Some(123)),
                    event(None, None, Some(150)),
                    event(Some(AT - SECOND_US), Some(1), Some(1000)),
                ],
                InputRange {
                    from: Some(AT),
                    to: Some(AT + 2 * DAY_US),
                },
                0,
            )
            .unwrap();
        let report = summarize(FacingConfig::default(), vec![input]).unwrap();
        assert_eq!(report.nights.len(), 2);
        assert_eq!(report.nights[0].maps.len(), 1);
        assert_eq!(report.nights[0].maps[0].kf_change, Some(3));
        assert_eq!(report.nights[1].maps.len(), 1);
        assert_eq!(report.nights[1].maps[0].kf_change, None);
        assert_eq!(report.nights[1].maps[0].kf_saved, Some(150));
    }

    #[test]
    fn loss_debug_hides_precise_directions() {
        let input = input_with_losses(AT, &[(77.777, 0.0, Some(0.5), 3.0, true)]);
        let exact = input.nights.values().next().unwrap().losses[0]
            .direction
            .unwrap();
        let report = summarize(FacingConfig::default(), vec![input]).unwrap();
        let debug = format!("{report:?}");
        assert!(!debug.contains("77.777"));
        for coordinate in exact.into_iter().filter(|value| value.abs() > 0.01) {
            assert!(!debug.contains(&coordinate.to_string()));
        }
    }

    fn dongle_pose(ms: i64, state: Option<i8>, heading: f64) -> DonglePose {
        DonglePose {
            at: AT + ms * 1000,
            position: Some([0.0, 0.6, 0.0]),
            rotation_wxyz: FacingConfig::default()
                .euler
                .rotation([-heading.to_radians(), 137.0_f64.to_radians(), 0.0])
                .map(Rotation::quaternion),
            state,
        }
    }

    fn dongle_input(
        config: FacingConfig,
        range: InputRange,
        steamvr: Option<SteamVr>,
        poses: impl IntoIterator<Item = DonglePose>,
    ) -> FacingInput {
        let mut analyzer = DongleFacingAnalyzer::new(config, range, 0, steamvr).unwrap();
        for pose in poses {
            analyzer.push(pose).unwrap();
        }
        analyzer.finish()
    }

    fn dongle_summary(poses: impl IntoIterator<Item = DonglePose>) -> FacingSummary {
        let config = FacingConfig::default();
        summarize(
            config,
            vec![dongle_input(config, InputRange::default(), None, poses)],
        )
        .unwrap()
    }

    #[test]
    fn dongle_replay_requires_tracking_and_keeps_state_three_four_as_one_loss() {
        let mut poses = vec![
            dongle_pose(0, Some(3), 156.0),
            dongle_pose(100, Some(4), 156.0),
            dongle_pose(200, Some(2), 156.0),
        ];
        poses.extend((0..30).map(|second| {
            dongle_pose(
                300 + second * 1000,
                Some(if second % 2 == 0 { 3 } else { 4 }),
                156.0,
            )
        }));
        poses.push(dongle_pose(30_300, Some(2), 156.0));
        let report = dongle_summary(poses);
        let losses = &report.nights[0].losses;
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].start, AT + 300_000);
        assert_eq!(losses[0].duration_s, 30.0);
        assert_eq!(losses[0].ended, Some(DongleLossEnd::Tracking));
        assert_eq!(losses[0].kind, None);
        assert!(!losses[0].unfinished);

        for state in [None, Some(-1), Some(0), Some(1), Some(9)] {
            let report = dongle_summary([
                dongle_pose(0, Some(2), 156.0),
                dongle_pose(100, Some(3), 156.0),
                dongle_pose(2100, state, 156.0),
                dongle_pose(2200, Some(4), 156.0),
                dongle_pose(4200, Some(2), 156.0),
            ]);
            let losses = &report.nights[0].losses;
            assert_eq!(losses.len(), 2, "state {state:?}");
            assert_eq!(losses[0].duration_s, 2.0);
            assert_eq!(losses[0].ended, Some(DongleLossEnd::OtherState));
            assert_eq!(losses[1].duration_s, 2.0);
            assert_eq!(losses[1].ended, Some(DongleLossEnd::Tracking));
        }
        assert!(
            dongle_summary([
                dongle_pose(0, Some(3), 156.0),
                dongle_pose(2000, Some(4), 156.0),
            ])
            .nights[0]
                .losses
                .is_empty()
        );
    }

    #[test]
    fn dongle_gap_is_strict_and_record_end_uses_the_last_selected_pose() {
        let report = dongle_summary([
            dongle_pose(0, Some(2), 156.0),
            dongle_pose(100, Some(3), 156.0),
            dongle_pose(5100, Some(4), 156.0), // Exactly five seconds is continuous.
            dongle_pose(5101, Some(3), 156.0),
            dongle_pose(11_101, Some(3), 156.0),
            dongle_pose(12_101, Some(3), 156.0),
        ]);
        let losses = &report.nights[0].losses;
        assert_eq!(losses.len(), 2);
        assert_eq!(losses[0].duration_s, 5.001);
        assert_eq!(losses[0].ended, Some(DongleLossEnd::Gap));
        assert!(!losses[0].unfinished);
        assert_eq!(losses[1].start, AT + 11_101_000);
        assert_eq!(losses[1].duration_s, 1.0);
        assert_eq!(losses[1].ended, Some(DongleLossEnd::RecordEnd));
        assert!(losses[1].unfinished);
        assert_eq!(losses[1].pre, None);

        let config = FacingConfig {
            dongle_gap_s: 1.0,
            ..FacingConfig::default()
        };
        let input = dongle_input(
            config,
            InputRange::default(),
            None,
            [
                dongle_pose(0, Some(2), 156.0),
                dongle_pose(100, Some(3), 156.0),
                dongle_pose(1200, Some(4), 156.0),
            ],
        );
        let report = summarize(config, vec![input]).unwrap();
        assert_eq!(report.nights[0].losses.len(), 2);
        assert_eq!(report.nights[0].losses[0].duration_s, 0.0);
        assert_eq!(report.nights[0].losses[0].ended, Some(DongleLossEnd::Gap));
    }

    #[test]
    fn dongle_held_uses_only_state_three_and_short_losses_are_not_counted() {
        let mut poses: Vec<_> = (0..5)
            .map(|index| {
                dongle_pose(
                    index * 100,
                    Some(2),
                    if index % 2 == 0 { 66.0 } else { 156.0 },
                )
            })
            .collect();
        poses.extend((5..10).map(|index| dongle_pose(index * 100, Some(4), 66.0)));
        poses.extend((10..15).map(|index| dongle_pose(index * 100, Some(3), 156.0)));
        poses.push(dongle_pose(1500, Some(4), 66.0));
        poses.push(dongle_pose(3000, Some(2), 156.0));
        let report = dongle_summary(poses);
        let loss = &report.nights[0].losses[0];
        assert_eq!(loss.pre, None);
        assert_eq!(loss.dir_from, Some("held"));
        assert_eq!(
            loss.held,
            Some(DirectionBin {
                heading: 150.0,
                elev: 45.0,
            })
        );
        assert_eq!(loss.height_m, Some(0.5));
        assert_eq!(loss.turn_deg, None);
        assert!(loss.counted);

        let mut poses: Vec<_> = (0..5)
            .map(|index| dongle_pose(index * 100, Some(2), 156.0))
            .collect();
        poses.extend((5..10).map(|index| dongle_pose(index * 100, Some(4), 66.0)));
        poses.push(dongle_pose(1050, Some(2), 156.0));
        let report = dongle_summary(poses);
        let loss = &report.nights[0].losses[0];
        assert!(loss.pre.is_some());
        assert_eq!(loss.held, None);
        assert_eq!(loss.duration_s, 0.55);
        assert!(!loss.counted);

        let mut poses = vec![dongle_pose(0, Some(2), 156.0)];
        poses.extend((0..12).map(|second| dongle_pose(100 + second * 1000, Some(4), 66.0)));
        poses.extend((0..5).map(|index| dongle_pose(11_200 + index * 100, Some(3), 156.0)));
        let report = dongle_summary(poses);
        assert_eq!(report.nights[0].losses[0].held, None); // After the held window.
    }

    #[test]
    fn dongle_tracking_ends_at_every_pose_and_never_fabricates_inliers() {
        let config = FacingConfig {
            min_bin_s: 0.0,
            ..FacingConfig::default()
        };
        let mut invalid_loss_pose = dongle_pose(40, Some(3), 156.0);
        invalid_loss_pose.rotation_wxyz = None;
        let input = dongle_input(
            config,
            InputRange::default(),
            None,
            [
                dongle_pose(0, Some(2), 156.0),
                invalid_loss_pose,
                dongle_pose(3040, Some(2), 156.0),
                dongle_pose(3080, Some(4), 156.0),
                dongle_pose(6080, Some(2), 156.0),
                dongle_pose(6120, None, 156.0),
                dongle_pose(9120, Some(2), 156.0),
                dongle_pose(11_120, Some(2), 156.0),
            ],
        );
        assert_eq!(input.inlier_unusable, 0);
        let report = summarize(config, vec![input]).unwrap();
        let night = &report.nights[0];
        assert_eq!(night.tracking_s, 0.42);
        assert_eq!(night.binned_s, 0.42);
        assert_eq!(night.bins[0].rows, 5);
        assert_eq!(night.bins[0].inlier_median, None);
        assert_eq!(night.bins[0].inlier_p10, None);
        assert_eq!(report.top_bins[0].by_night[0].inlier_median, None);
        assert!(night.maps.is_empty());
    }

    #[test]
    fn dongle_reuses_reference_noon_splitting_and_range_clipping() {
        let config = FacingConfig::default();
        let noon = night_at(AT, 0).unwrap() + DAY_US;
        let poses = [-100_000, 100_000, 300_000].map(|offset| DonglePose {
            at: noon + offset,
            ..dongle_pose(0, Some(2), 5.0)
        });
        let input = dongle_input(
            config,
            InputRange {
                from: Some(noon - 50_000),
                to: Some(noon + 200_000),
            },
            Some(SteamVr {
                yaw_deg: 8.0,
                y_m: 0.1,
                scale: 0.98,
            }),
            poses,
        );
        let report = summarize(config, vec![input]).unwrap();
        assert_eq!(report.nights.len(), 2);
        for (night, seconds, rows) in [(&report.nights[0], 0.05, 0), (&report.nights[1], 0.2, 1)] {
            assert_eq!(night.tracking_s, seconds);
            assert_eq!(night.binned_s, seconds);
            assert_eq!(night.bins[0].rows, rows);
            assert_eq!(night.bins[0].direction.heading, 330.0);
            assert_eq!(night.bins[0].direction.elev, 45.0);
            assert_eq!(night.bins[0].height_m, 0.5);
        }
    }

    #[test]
    fn dongle_range_excludes_a_loss_started_before_it_without_restarting_it() {
        let config = FacingConfig::default();
        let input = dongle_input(
            config,
            InputRange {
                from: Some(AT + SECOND_US),
                to: Some(AT + 4_500_000),
            },
            None,
            [
                dongle_pose(0, Some(2), 156.0),
                dongle_pose(500, Some(3), 156.0),
                dongle_pose(1500, Some(3), 156.0),
                dongle_pose(2500, Some(4), 156.0),
                dongle_pose(3000, Some(2), 156.0),
                dongle_pose(3500, Some(2), 156.0),
                dongle_pose(4000, Some(3), 156.0),
                dongle_pose(5000, Some(3), 156.0),
                dongle_pose(6000, Some(4), 156.0),
                dongle_pose(6500, Some(2), 156.0),
            ],
        );
        let report = summarize(config, vec![input]).unwrap();
        let losses = &report.nights[0].losses;
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].start, AT + 4 * SECOND_US);
        assert_eq!(losses[0].duration_s, 2.5);
        assert_eq!(losses[0].ended, Some(DongleLossEnd::Tracking));
    }

    #[test]
    fn dongle_invalid_rotation_keeps_height_samples_and_unknown_state_ends_loss() {
        let config = FacingConfig::default();
        let mut poses: Vec<_> = (0..5)
            .map(|index| DonglePose {
                rotation_wxyz: None,
                ..dongle_pose(index * 100, Some(2), 156.0)
            })
            .collect();
        poses.extend((5..10).map(|index| dongle_pose(index * 100, Some(3), 156.0)));
        poses.push(DonglePose {
            position: None,
            rotation_wxyz: None,
            ..dongle_pose(2500, None, 156.0)
        });
        let input = dongle_input(config, InputRange::default(), None, poses);
        assert_eq!(input.no_rotation, 5);
        let report = summarize(config, vec![input]).unwrap();
        let loss = &report.nights[0].losses[0];
        assert_eq!(loss.pre, None);
        assert_eq!(loss.dir_from, Some("held"));
        assert_eq!(loss.height_m, Some(0.5));
        assert_eq!(loss.ended, Some(DongleLossEnd::OtherState));
        assert!(loss.counted);
        assert_eq!(report.nights[0].binned_s, 0.0);
        assert_eq!(report.nights[0].tracking_s, 0.5);
    }

    #[test]
    fn dongle_bad_configuration_and_reversed_timestamps_are_errors() {
        for dongle_gap_s in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            let config = FacingConfig {
                dongle_gap_s,
                ..FacingConfig::default()
            };
            assert!(matches!(config.validate(), Err(FacingError::InvalidConfig)));
        }
        let mut analyzer =
            DongleFacingAnalyzer::new(FacingConfig::default(), InputRange::default(), 0, None)
                .unwrap();
        analyzer.push(dongle_pose(1000, Some(2), 156.0)).unwrap();
        assert_eq!(
            analyzer.push(dongle_pose(0, Some(3), 156.0)),
            Err(FacingError::OutOfOrder)
        );
        analyzer.push(dongle_pose(1040, Some(2), 156.0)).unwrap();
        let report = summarize(FacingConfig::default(), vec![analyzer.finish()]).unwrap();
        assert_eq!(report.nights[0].tracking_s, 0.04);
    }
}
