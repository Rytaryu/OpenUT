//! The losses in a recording, one by one, for `--losses`.
//!
//! The recording alone decides where each loss starts and ends, and most of its
//! columns. A variant only adds how it found the position during the loss and
//! how far from it the tracker came back.

pub(super) mod report;

use std::collections::{BTreeMap, VecDeque};
use std::ops::RangeInclusive;
use std::path::Path;

use openut_space::estimate::{Gate, LossDiagnostics, Method, Params, StandbyMethod};
use openut_space::{Quat, Vec3};

use crate::motion_record::{Pose, ReadError, Row};

use super::long::{BodyPart, LongSettings, Posture, Source, Unseen};
use super::prior::Input;
use super::replay::{Converted, Key, Learning, Observed, exceeds, observe_actual_with_fit};
use super::report::ReadCounts;
use super::runaways::settings;
use super::select::base;
use super::{Options, Variant, prior};
use report::LossReport;

const SECOND: u64 = 1_000_000;
/// Without a pose for this long, a loss is over.
const POSE_GAP: u64 = SECOND;
/// Over a longer time, movement may have turned the tracker as well.
const TURN_GAP: u64 = 100_000;
/// A loss that starts later than this is not the next one.
const NEXT_WITHIN: u64 = 60 * SECOND;
/// Faster than this just before a loss, the tracker probably ran away.
const FAST_M_S: f64 = 1.0;
/// A tracker on the body is never this far from the HMD.
const FAR_M: f64 = 2.5;

pub(super) const LIST_MIN: &str = "loss_list_min_s";
pub(super) const LIST_MIN_DEFAULT_S: f64 = 10.0;
/// No loss lasts longer, because the tracker then goes to sleep.
pub(super) const LIST_MIN_RANGE_S: RangeInclusive<f64> = 0.0..=900.0;

/// How a loss ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    Recovered,
    State3,
    Gap,
    End,
}

impl Ending {
    fn name(self) -> &'static str {
        match self {
            Self::Recovered => "recovered",
            Self::State3 => "state3",
            Self::Gap => "gap",
            Self::End => "end",
        }
    }
}

/// The first tracked pose after a loss.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Recovery {
    /// How far the orientation jumped, around the vertical axis and otherwise.
    turn_deg: Option<(f64, f64)>,
    /// Whether it was too far from the HMD; `None` when that is unknown.
    far: Option<bool>,
    hold_m: Option<f64>,
}

/// What the recording says about a loss, the same for every variant.
#[derive(Clone, Debug, PartialEq)]
struct Recorded {
    key: Key,
    start_us: u64,
    /// The last pose of a loss which ended without another one.
    end_us: u64,
    end: Ending,
    /// Time by how many other trackers were lost: none, one, or more.
    others_us: [u64; 3],
    posture_us: [u64; 4],
    fast: bool,
    turned_deg: Option<f64>,
    recovery: Recovery,
    next_loss_us: Option<u64>,
}

impl Recorded {
    fn length_us(&self) -> u64 {
        self.end_us.saturating_sub(self.start_us)
    }
}

/// What one variant did during a loss.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Estimated {
    recover_m: Option<f64>,
    source_us: [u64; 5],
    end_diagnostics: Option<EndDiagnostics>,
}

/// An eligible variant reports missing values as null. Other variants omit the
/// fields so their existing JSON rows do not change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct EndDiagnostics(Option<LossDiagnostics>);

#[derive(Clone, Debug)]
struct Loss {
    recorded: Recorded,
    part: BodyPart,
    estimated: Estimated,
}

/// One night, with what each variant did during its losses.
#[derive(Clone, Debug)]
struct Night {
    origin_us: u64,
    /// Every loss, with one result per variant.
    losses: Vec<(Loss, Vec<Estimated>)>,
    skipped: ReadCounts,
}

/// The rotation that turns `from` into `to`, in the space of both.
fn rotation(from: Quat, to: Quat) -> Quat {
    to * from.conjugate()
}

/// The size of a rotation in degrees. Both signs of a quaternion mean the same
/// rotation, and `atan2` keeps small angles exact.
fn degrees(Quat { w, x, y, z }: Quat) -> f64 {
    (2.0 * x.hypot(y).hypot(z).atan2(w.abs())).to_degrees()
}

/// The angle around the vertical axis, and that of the tilt which remains.
fn yaw_and_tilt(Quat { w, x, y, z }: Quat) -> (f64, f64) {
    (
        (2.0 * y.abs().atan2(w.abs())).to_degrees(),
        // The same as an arccosine of √(w² + y²).
        (2.0 * x.hypot(z).atan2(w.hypot(y))).to_degrees(),
    )
}

/// Time by what the other trackers and the HMD did.
#[derive(Clone, Copy, Debug, Default)]
struct Times {
    others_us: [u64; 3],
    posture_us: [u64; 4],
}

struct Active {
    start_us: u64,
    /// Only a stretch that reached state 4 is a loss.
    state4: bool,
    fast: bool,
    part: BodyPart,
    /// Up to the tracker's latest pose, which may turn out to end the loss.
    counted: Times,
    since_pose: Times,
    /// The orientation at the start, before any calibration.
    start_rotation: Option<Quat>,
    turned_deg: Option<f64>,
    /// The latest orientation in the SteamVR space.
    rotation: Option<(u64, Quat)>,
    hold: Option<Vec3>,
    estimate: Option<Vec3>,
    /// Diagnostics of the last lost pose, never of the pose that recovered.
    end_diagnostics: Option<EndDiagnostics>,
    source: Source,
    source_us: [u64; 5],
}

impl Active {
    /// Counts the time up to a pose of the tracker itself.
    fn reach_pose(&mut self, elapsed_us: u64) {
        let since = std::mem::take(&mut self.since_pose);
        for (total, time) in self.counted.others_us.iter_mut().zip(since.others_us) {
            *total += time;
        }
        for (total, time) in self.counted.posture_us.iter_mut().zip(since.posture_us) {
            *total += time;
        }
        self.source_us[self.source as usize] += elapsed_us;
    }

    /// A pose that is still lost.
    fn lost_pose(&mut self, pose: &Pose, seen: &Observed<'_>, dev: u32) {
        if let Some(end) = &mut self.end_diagnostics {
            end.0 = seen.pose.and_then(|_| seen.estimator.loss_diagnostics(dev));
        }
        if let Some([w, x, y, z]) = pose.q.map(|q| q.map(f64::from))
            && let Some(current) = Quat::new(w, x, y, z).normalized()
        {
            let start = *self.start_rotation.get_or_insert(current);
            let turned = degrees(rotation(start, current));
            self.turned_deg = Some(self.turned_deg.map_or(turned, |most| most.max(turned)));
        }
        if let Some((value, output)) = seen.pose {
            self.rotation = value.sample.rotation.normalized().map(|q| (pose.t, q));
            self.hold = Some(value.hold);
            self.estimate = Some(output.position);
            self.source = Source::of(seen.estimator, dev, output);
        }
    }

    fn recovery(&self, value: &Converted, seen: &Observed<'_>, calibrated: bool) -> Recovery {
        let t = value.sample.at_us;
        let hmd = seen.context.hmd(t).filter(|_| calibrated);
        Recovery {
            turn_deg: self
                .rotation
                .filter(|(at, _)| t.saturating_sub(*at) <= TURN_GAP)
                .zip(value.sample.rotation.normalized())
                .map(|((_, before), after)| yaw_and_tilt(rotation(before, after))),
            far: hmd.map(|hmd| exceeds((value.truth - hmd.position).norm(), FAR_M)),
            hold_m: self.hold.map(|hold| (hold - value.truth).norm()),
        }
    }
}

struct Track {
    last_at: Option<u64>,
    last_status: i8,
    /// A loss before any known position has nothing to compare.
    known: bool,
    speeds: VecDeque<(u64, f64)>,
    active: Option<Active>,
    /// The latest recovery, with the index of its loss, until the next loss.
    recovered: Option<(usize, u64)>,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            last_at: None,
            last_status: -1,
            known: false,
            speeds: VecDeque::new(),
            active: None,
            recovered: None,
        }
    }
}

impl Track {
    fn is_lost(&self, t: u64) -> bool {
        self.last_status != 2
            && self
                .last_at
                .is_some_and(|last| t.saturating_sub(last) < POSE_GAP)
    }

    fn close(
        &mut self,
        key: Key,
        (end, end_us): (Ending, u64),
        recovery: Recovery,
        recover_m: Option<f64>,
        losses: &mut Vec<Loss>,
    ) {
        let Some(active) = self.active.take().filter(|active| active.state4) else {
            return;
        };
        if end == Ending::Recovered {
            self.recovered = Some((losses.len(), end_us));
        }
        losses.push(Loss {
            recorded: Recorded {
                key,
                start_us: active.start_us,
                end_us,
                end,
                others_us: active.counted.others_us,
                posture_us: active.counted.posture_us,
                fast: active.fast,
                turned_deg: active.turned_deg,
                recovery,
                next_loss_us: None,
            },
            part: active.part,
            estimated: Estimated {
                recover_m,
                source_us: active.source_us,
                end_diagnostics: active.end_diagnostics.map(|diagnostics| match end {
                    Ending::Recovered => diagnostics,
                    _ => EndDiagnostics::default(),
                }),
            },
        });
    }

    /// Ends a loss that no later pose of this connection can follow.
    fn cut(&mut self, key: Key, end: Ending, losses: &mut Vec<Loss>) {
        if let Some(last) = self.last_at {
            self.close(key, (end, last), Recovery::default(), None, losses);
        }
    }
}

/// Follows every tracker through one unmasked replay.
struct Watch<'a> {
    settings: &'a LongSettings,
    diagnose_end: bool,
    origin_us: Option<u64>,
    /// Every row up to this time has been seen.
    clock: u64,
    /// The posture at `clock`.
    posture: Posture,
    tracks: BTreeMap<Key, Track>,
    losses: Vec<Loss>,
}

impl<'a> Watch<'a> {
    fn new(settings: &'a LongSettings, diagnose_end: bool) -> Self {
        Self {
            settings,
            diagnose_end,
            origin_us: None,
            clock: 0,
            posture: Posture::Unknown,
            tracks: BTreeMap::new(),
            losses: Vec::new(),
        }
    }

    /// What was known at `clock` held until `t`.
    fn advance(&mut self, t: u64) {
        let elapsed = t.saturating_sub(self.clock);
        if elapsed > 0 {
            let clock = self.clock;
            let lost = self
                .tracks
                .values()
                .filter(|track| track.is_lost(clock))
                .count();
            for track in self.tracks.values_mut() {
                let others = lost - usize::from(track.is_lost(clock));
                if let Some(active) = &mut track.active {
                    active.since_pose.others_us[others.min(2)] += elapsed;
                    active.since_pose.posture_us[self.posture as usize] += elapsed;
                }
            }
            self.clock = t;
        }
    }

    fn observe(&mut self, seen: &Observed<'_>) {
        let row = &seen.record.row;
        if let Some(t) = row.t() {
            if self.origin_us.is_none() {
                self.origin_us = Some(t);
                self.clock = t;
            }
            self.advance(t);
            self.posture = self.settings.posture(seen.context.hmd(t));
        }
        if seen.reset {
            for active in self.tracks.values_mut().filter_map(|t| t.active.as_mut()) {
                // No later orientation is in the space of this one.
                active.rotation = None;
                if let Some(end) = &mut active.end_diagnostics {
                    end.0 = None;
                }
            }
        }
        if let Some(dev) = Learning::reconnected(row) {
            for (key, track) in &mut self.tracks {
                if u32::from(key.1) == dev {
                    track.cut(*key, Ending::Gap, &mut self.losses);
                    track.last_at = None;
                }
            }
        }
        if let Row::Pose(pose) = row
            && let Some(dev) = pose.dev
        {
            self.pose(pose, Key(pose.slot, dev), seen);
        }
    }

    fn pose(&mut self, pose: &Pose, key: Key, seen: &Observed<'_>) {
        let t = pose.t;
        let dev = u32::from(key.1);
        let status = base(pose.st);
        let losses = &mut self.losses;
        let track = self.tracks.entry(key).or_default();
        let since_pose = track
            .last_at
            .map(|last| t.saturating_sub(last))
            .filter(|elapsed| *elapsed < POSE_GAP);
        if since_pose.is_none() {
            track.cut(key, Ending::Gap, losses);
            track.speeds.clear();
        }
        while track
            .speeds
            .front()
            .is_some_and(|(at, _)| t.saturating_sub(*at) > SECOND)
        {
            track.speeds.pop_front();
        }
        if let (Some(active), Some(elapsed)) = (&mut track.active, since_pose) {
            active.reach_pose(elapsed);
        }
        match status {
            2 => {
                let (recovery, recover_m) = track
                    .active
                    .as_ref()
                    .zip(seen.pose)
                    .map(|(active, (value, _))| {
                        let calibrated = seen
                            .record
                            .space
                            .as_ref()
                            .is_some_and(|space| space.calibration.is_some());
                        (
                            active.recovery(value, seen, calibrated),
                            active.estimate.map(|last| (last - value.truth).norm()),
                        )
                    })
                    .unwrap_or_default();
                track.close(key, (Ending::Recovered, t), recovery, recover_m, losses);
                if let Some((value, _)) = seen.pose {
                    track.speeds.push_back((t, value.raw_velocity.norm()));
                }
            }
            // From here on, orientations no longer fit the map's coordinates.
            3 => track.close(key, (Ending::State3, t), Recovery::default(), None, losses),
            _ => {
                if track.active.is_none()
                    && since_pose.is_some()
                    && track.last_status == 2
                    && (track.known || seen.pose.is_some())
                {
                    let speed = track.speeds.iter().map(|(_, v)| *v).fold(0.0, f64::max);
                    track.active = Some(Active {
                        start_us: t,
                        state4: false,
                        fast: speed > FAST_M_S,
                        part: BodyPart::of(seen.estimator, dev),
                        counted: Times::default(),
                        since_pose: Times::default(),
                        start_rotation: None,
                        turned_deg: None,
                        rotation: None,
                        hold: None,
                        estimate: None,
                        end_diagnostics: self.diagnose_end.then(EndDiagnostics::default),
                        source: Source::Stop,
                        source_us: [0; 5],
                    });
                }
                if let Some(active) = &mut track.active {
                    active.lost_pose(pose, seen, dev);
                    if status == 4 && !std::mem::replace(&mut active.state4, true) {
                        // Even a loss too short for the list is the next one.
                        if let Some((index, at)) = track.recovered.take() {
                            let after = active.start_us.saturating_sub(at);
                            losses[index].recorded.next_loss_us =
                                (after <= NEXT_WITHIN).then_some(after);
                        }
                    }
                }
            }
        }
        track.known |= seen.pose.is_some();
        track.last_at = Some(t);
        track.last_status = status;
    }

    fn finish(mut self) -> Vec<Loss> {
        for (key, track) in &mut self.tracks {
            let silent = track
                .last_at
                .is_some_and(|last| self.clock.saturating_sub(last) >= POSE_GAP);
            let end = if silent { Ending::Gap } else { Ending::End };
            track.cut(*key, end, &mut self.losses);
        }
        self.losses
            .sort_by_key(|loss| (loss.recorded.start_us, loss.recorded.key));
        self.losses
    }
}

/// One unmasked replay of a night.
struct Watched {
    fit: Option<super::refit::audit::Captured>,
    origin_us: u64,
    losses: Vec<Loss>,
    skipped: ReadCounts,
}

fn watch(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&Input>,
) -> Result<Watched, ReadError> {
    let params = &variant.params;
    let diagnose_end = variant.method == Method::Ridge
        && variant.gate == Gate::Turn
        && (params.ood_mix != 0.0 || params.leg == 1.0 || params.torso_est == 1.0);
    let mut watch = Watch::new(&options.long_settings, diagnose_end);
    let (stats, fit) = observe_actual_with_fit(path, options, variant, prior, &mut |seen| {
        watch.observe(&seen);
    })?;
    Ok(Watched {
        fit,
        origin_us: watch.origin_us.unwrap_or(0),
        losses: watch.finish(),
        skipped: ReadCounts::from(&stats),
    })
}

pub(super) fn evaluate(options: &Options) -> Result<LossReport, ReadError> {
    let variants = if options.variants.is_empty() {
        vec![options.default_variant()]
    } else {
        options.variants.clone()
    };
    let priors = prior::nights(options, &variants)?;
    // The parts, and so the rows, must not depend on the variants. Only the
    // ridge method tells the parts apart.
    let parts = Variant {
        name: String::new(),
        method: Method::Ridge,
        gate: Gate::Score,
        params: Params::default(),
        runaway: false,
        unseen: Unseen::None,
        yaw_drift: 0.0,
        standby_s: 0.0,
        standby: StandbyMethod::Hold,
        overrides: BTreeMap::new(),
    };
    let mut options = options.clone();
    // Only the tables about the recorded nights' models need this.
    options.prior = None;
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let recorded = super::parallel::map_ordered(&indices, options.jobs, |&night| {
        watch(
            &options.paths[night],
            &super::refit::for_night(&options, night),
            &parts,
            None,
        )
    })?;
    let tasks: Vec<_> = (0..options.paths.len())
        .flat_map(|night| (0..variants.len()).map(move |variant| (night, variant)))
        .collect();
    let estimated = super::parallel::map_ordered(&tasks, options.jobs, |&(night, variant)| {
        let prior = priors[variant]
            .as_ref()
            .and_then(|inputs| inputs.get(night));
        watch(
            &options.paths[night],
            &super::refit::for_night(&options, night),
            &variants[variant],
            prior,
        )
    })?;
    let mut fit = None;
    let mut estimated = estimated.into_iter();
    let mut nights = Vec::new();
    for night in recorded {
        let mut losses: Vec<_> = night
            .losses
            .into_iter()
            .map(|loss| (loss, Vec::new()))
            .collect();
        for mut result in estimated.by_ref().take(variants.len()) {
            if let Some(captured) = result.fit.take() {
                super::refit::metrics::append(
                    &mut fit,
                    super::refit::metrics::attach(captured, &[], 0),
                );
            }
            if result.losses.len() != losses.len() {
                return Err(ReadError::InvalidInput);
            }
            for ((loss, values), result) in losses.iter_mut().zip(result.losses) {
                if result.recorded != loss.recorded {
                    return Err(ReadError::InvalidInput);
                }
                values.push(result.estimated);
            }
        }
        nights.push(Night {
            origin_us: night.origin_us,
            losses,
            skipped: night.skipped,
        });
    }
    let mut report = report::assemble(&options, variants.iter().map(settings).collect(), &nights);
    report.fit = fit;
    Ok(report)
}

#[cfg(test)]
mod tests;
