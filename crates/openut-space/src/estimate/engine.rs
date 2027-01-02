use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use super::learning::{LearningRuleStatistics, TorsoDistance};
use super::leg;
use super::mix::{self, Anchor};
use super::model::{self, Observation, Pair};
use super::parts::Parts;
use super::prior::{PriorChoices, SelectedFit, record_binned_prior};
use super::resume::{
    ModelCheck, ResumeEnd, ResumePart, ResumeReport, ResumeSide, ResumeWatch, WrongResume,
};
use super::ridge::{self, Candidate, Frame, Ridge};
use super::{
    BinnedPrior, EstimateOutput, Event, EventKind, Gate, Method, Offset, Params, Part, PartEvent,
    PartEventKind, PartStatus, Phase, PriorArchive, PriorError, PriorEvent, PriorSnapshot,
    PriorStatus, Reason, Reference, ReferenceId, RidgeLearned, RidgeStatus, RoleRestart,
    TrackerSample, base_status, finite, seconds,
};
use crate::{Quat, Vec3};

#[path = "standby.rs"]
mod standby;
pub use standby::{Standby, StandbyMethod, StandbyPose};

#[cfg(test)]
#[path = "engine_fit_tests.rs"]
mod fit_tests;
#[cfg(test)]
#[path = "learn_guard_tests.rs"]
mod learn_guard_tests;
#[cfg(test)]
#[path = "learning_tests.rs"]
mod learning_tests;
#[cfg(test)]
#[path = "leg_engine_tests.rs"]
mod leg_tests;
#[cfg(test)]
#[path = "mix_engine_tests.rs"]
mod mix_tests;
#[cfg(test)]
#[path = "runaway_tests.rs"]
mod runaway_tests;
#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "torso_est_tests.rs"]
mod torso_est_tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LearningGuardStatistics {
    pub hmd: u64,
    pub jump: u64,
    pub starts: u64,
    pub samples: u64,
}

impl LearningGuardStatistics {
    fn detect(&mut self, jump: bool, far: bool, started: bool) {
        self.jump = self.jump.saturating_add(u64::from(jump));
        self.hmd = self.hmd.saturating_add(u64::from(far));
        self.starts = self.starts.saturating_add(u64::from(started));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub nonfinite: u64,
    /// Invalid latest reference values, counted only by `prepare`, not `learn`.
    pub invalid_references: u64,
    pub backwards: u64,
    pub clamped: u64,
    pub guarded_references: u64,
    pub reference_guard_jump: u64,
    pub reference_guard_hmd: u64,
    pub ignored_ridge_references: u64,
    pub learning_guard: LearningGuardStatistics,
    /// Losses which began during a runaway stop, with or without a model.
    pub runaway_losses: u64,
}

/// Coordinate-free state from the most recently prepared/learned sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Diagnostics {
    pub ridge_active_mask: Option<u8>,
    pub ridge_available_mask: Option<u8>,
    pub turned: bool,
    /// The angle pinned with the first valid state-4 rotation, including score gating.
    pub turn_deg: Option<f64>,
    /// Why the output is held still. `None` unless the phase is `Holding`.
    /// `Hold` events do not repeat when only the reason changes.
    pub hold_reason: Option<Reason>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScoreObservation {
    pub start_us: u64,
    pub at_us: u64,
    pub model: Vec3,
    pub hold: Vec3,
    pub theta: [f64; 8],
    pub offset: Offset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairStatus {
    pub reference: ReferenceId,
    pub theta: [f64; 8],
    pub samples: u64,
    pub pairs: [u64; 2],
    pub outliers: u64,
    pub score_m: Option<f64>,
    pub hold_score_m: Option<f64>,
    pub sigma_m: f64,
    pub ready: bool,
    pub errors: [Option<ScoreObservation>; 2],
}

#[derive(Clone, Debug)]
struct Frozen {
    reference: ReferenceId,
    theta: [f64; 8],
    joint: Option<Box<model::JointMix>>,
    offset: Offset,
    at_us: u64,
}
#[derive(Clone, Debug)]
struct FrozenRidge {
    model: ridge::Frozen,
    offset: Offset,
    at_us: u64,
    leg_offset: bool,
}
#[derive(Clone, Debug, Default)]
struct ReferenceGuard {
    previous: Option<(u64, u64, Vec3)>,
    excluded_until: u64,
}
#[derive(Clone, Copy, Debug)]
struct Blend {
    at_us: u64,
    duration: f64,
    offset: Vec3,
}
#[derive(Clone, Debug)]
struct Pending {
    sample: TrackerSample,
    previous: Option<Vec3>,
    eligible: bool,
    snapshot: bool,
    referenceable: bool,
}
#[derive(Clone, Debug)]
struct History {
    at_us: u64,
    reference: ReferenceId,
    mask: u8,
    position: Vec3,
    residual: f64,
}
/// The place to return to while a runaway stop has no usable model.
#[derive(Clone, Copy, Debug)]
struct Back {
    position: Vec3,
    offset: Offset,
    at_us: u64,
}
/// A runaway stop, from the pose which enters it until tracking resumes. With
/// `runaway_return` it also spans the losses which happen in between.
#[derive(Clone, Debug)]
struct Stop {
    /// The rule which entered: only a residual stop questions the model.
    rule: Reason,
    /// The latest of the entry, the last far pose and the return from a loss.
    timeout_from: u64,
    /// The tracker is lost, and has not been tracked again yet.
    losing: bool,
    /// At least one loss happened during this stop.
    lost: bool,
    agreed_since: Option<u64>,
    near_since: Option<u64>,
    back: Option<Back>,
}
impl Stop {
    fn new(rule: Reason, at_us: u64) -> Self {
        Self {
            rule,
            timeout_from: at_us,
            losing: false,
            lost: false,
            agreed_since: None,
            near_since: None,
            back: None,
        }
    }
}
/// Snapshot the fitted models once, before the first pose can be learned.
#[derive(Clone, Debug)]
struct ResumeModels {
    pairs: BTreeMap<ReferenceId, Pair>,
    ridge: Option<Ridge>,
}

#[derive(Clone, Debug, Default)]
struct ResumeState {
    watch: ResumeWatch,
    models: Option<ResumeModels>,
}

#[derive(Clone, Debug)]
struct Tracker {
    phase: Phase,
    pairs: BTreeMap<ReferenceId, Pair>,
    last_position: Option<Vec3>,
    last_at: Option<u64>,
    last_status: i8,
    tracked_since: Option<u64>,
    sample_bucket: Option<u64>,
    active: Option<Frozen>,
    ridge: Option<Ridge>,
    ridge_active: Option<FrozenRidge>,
    mix: mix::State,
    leg: Option<Box<leg::State>>,
    estimated_torso: Option<ridge::EstimatedTorso>,
    ridge_ever_used: bool,
    ridge_available_mask: Option<u8>,
    loss_rotation: Option<Quat>,
    loss_turn_deg: Option<f64>,
    turned: bool,
    hold_reason: Option<Reason>,
    blend: Option<Blend>,
    pending: Option<Pending>,
    history: VecDeque<History>,
    far_history: VecDeque<(u64, Vec3)>,
    /// The last tracked position within `ref_max_m` of the HMD.
    near_position: Option<Vec3>,
    /// Positions sent during the last `runaway_back_s`, one per 10 Hz bucket.
    sent: VecDeque<(u64, Vec3)>,
    runaway_since: Option<u64>,
    stop: Option<Stop>,
    /// When OpenUT last made this tracker the host, until tracking resumes
    /// after the state 3 which that causes.
    host_changed_at: Option<u64>,
    /// That state 3 has begun, and no tracked pose has followed yet.
    restarting: bool,
}
impl Default for Tracker {
    fn default() -> Self {
        Self {
            phase: Phase::Tracking,
            pairs: BTreeMap::new(),
            last_position: None,
            last_at: None,
            last_status: -1,
            tracked_since: None,
            sample_bucket: None,
            active: None,
            ridge: None,
            ridge_active: None,
            mix: mix::State::default(),
            leg: None,
            estimated_torso: None,
            ridge_ever_used: false,
            ridge_available_mask: None,
            loss_rotation: None,
            loss_turn_deg: None,
            turned: false,
            hold_reason: None,
            blend: None,
            pending: None,
            history: VecDeque::new(),
            far_history: VecDeque::new(),
            near_position: None,
            sent: VecDeque::new(),
            runaway_since: None,
            stop: None,
            host_changed_at: None,
            restarting: false,
        }
    }
}

/// Session-local estimator for any number of trackers. It owns no IO and is
/// cloneable so offline evaluation can fork the exact pre-loss learning state.
#[derive(Clone, Debug, Default)]
pub struct Estimator {
    params: Params,
    calibrated: bool,
    runaway: bool,
    report_tracked: bool,
    method: Method,
    gate: Gate,
    guards: BTreeMap<u32, ReferenceGuard>,
    learning_guards: BTreeMap<u32, ReferenceGuard>,
    learning_guard_statistics: BTreeMap<u32, LearningGuardStatistics>,
    torso_distance: TorsoDistance,
    resume_watches: BTreeMap<u32, ResumeState>,
    wrong_resumes: Vec<WrongResume>,
    capture_resume_reports: bool,
    resume_reports: Vec<ResumeReport>,
    learning_rule_statistics: BTreeMap<u32, LearningRuleStatistics>,
    connected: BTreeSet<u32>,
    parts: Parts,
    fit: super::fit::FitWatch,
    part_events: Vec<PartEvent>,
    prior: PriorSnapshot,
    original_prior: PriorSnapshot,
    prior_choices: Option<Arc<PriorChoices>>,
    selected_fit: Option<Option<SelectedFit>>,
    used_prior_groups: Vec<usize>,
    prior_events: Vec<PriorEvent>,
    role_restarts: Vec<RoleRestart>,
    floor: Option<f64>,
    trackers: BTreeMap<u32, Tracker>,
    statistics: Statistics,
}
impl Estimator {
    pub fn new(params: Params) -> Result<Self, super::ParameterError> {
        params.validate()?;
        Ok(Self {
            params,
            ..Self::default()
        })
    }
    pub fn params(&self) -> &Params {
        &self.params
    }
    /// Only present for a finite mixed prediction actually sent by `prepare`.
    pub fn mix_diagnostics(&self, dev: u32) -> Option<super::MixDiagnostics> {
        self.trackers.get(&dev)?.mix.diagnostics
    }
    /// Describes the prediction for the last prepared loss pose, if known.
    pub fn loss_diagnostics(&self, dev: u32) -> Option<super::LossDiagnostics> {
        self.trackers.get(&dev)?.mix.loss_diagnostics
    }
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }
    /// Cumulative, coordinate-free counters; model resets do not erase them.
    pub fn learning_guard_statistics(&self, dev: u32) -> LearningGuardStatistics {
        self.learning_guard_statistics
            .get(&dev)
            .copied()
            .unwrap_or_default()
    }
    /// Cumulative, coordinate-free counters; model resets do not erase them.
    pub fn learning_rule_statistics(&self, dev: u32) -> LearningRuleStatistics {
        self.learning_rule_statistics
            .get(&dev)
            .copied()
            .unwrap_or_default()
    }
    /// The sum of every tracker.
    pub fn learning_rule_totals(&self) -> LearningRuleStatistics {
        self.learning_rule_statistics
            .values()
            .copied()
            .fold(LearningRuleStatistics::default(), |sum, one| sum.plus(one))
    }
    /// One entry per suspicion. Classification is not another return.
    pub fn take_wrong_resumes(&mut self) -> Vec<WrongResume> {
        self.take_resume_log_updates()
            .into_iter()
            .filter(|entry| entry.side == ResumeSide::Undecided)
            .collect()
    }
    /// Application-log updates at the start and when a side is decided.
    /// The motion record does not contain these rows.
    pub fn take_resume_log_updates(&mut self) -> Vec<WrongResume> {
        std::mem::take(&mut self.wrong_resumes)
    }
    /// Evaluation can capture finished episodes. The runtime does not queue them.
    pub fn enable_resume_reports(&mut self) {
        self.capture_resume_reports = true;
    }
    pub fn take_resume_reports(&mut self) -> Vec<ResumeReport> {
        std::mem::take(&mut self.resume_reports)
    }
    /// The end of a replay ends its open report rows, without a synthetic pose.
    pub fn finish_resume_reports(&mut self, at_us: u64) {
        if self.capture_resume_reports {
            self.resume_reports
                .extend(self.resume_watches.values_mut().filter_map(|s| {
                    s.watch.finish(at_us, ResumeEnd::End);
                    s.models = None;
                    s.watch.take_completed()
                }));
        }
    }
    /// Coordinate-free fit diagnostics, empty in the default mode.
    pub fn fit_status(&self, part: Part) -> super::FitStatus {
        self.fit.status(part)
    }
    pub fn take_fit_events(&mut self) -> Vec<super::FitEvent> {
        self.fit.take_events()
    }
    /// Confirmed/pending accepted observations for the target-only saved subset.
    pub fn fit_saved_counts(&self, dev: u32) -> (u64, u64) {
        if self.params.fit_watch == 0.0 {
            return (0, 0);
        }
        self.trackers
            .get(&dev)
            .and_then(|t| t.ridge.as_ref())
            .map_or((0, 0), Ridge::fit_counts)
    }
    pub fn fit_cohort_counts(&self, dev: u32) -> Vec<super::FitCohortCounts> {
        self.trackers
            .get(&dev)
            .and_then(|t| t.ridge.as_ref())
            .map_or_else(Vec::new, Ridge::fit_cohort_counts)
    }
    pub fn parts_status(&self) -> PartStatus {
        self.parts.status()
    }
    /// Separate from motion-record events: these contain no coordinates.
    pub fn take_part_events(&mut self) -> Vec<PartEvent> {
        std::mem::take(&mut self.part_events)
    }
    /// Install a validated startup snapshot. Runtime adapters read it once,
    /// before learning, and never replace it with this session's saved values.
    pub fn set_prior(&mut self, snapshot: PriorSnapshot) -> Result<(), PriorError> {
        snapshot.validate()?;
        self.prior_choices = None;
        self.selected_fit = None;
        self.used_prior_groups.clear();
        if self.params.fit_watch == 1.0 {
            self.original_prior = snapshot.clone();
        }
        self.install_prior(snapshot);
        Ok(())
    }

    /// Prepare all bounded groups once before tracking. An older unbinned file
    /// is still usable until the first version-three group has been saved.
    pub fn set_prior_archive(
        &mut self,
        legacy: PriorSnapshot,
        archive: PriorArchive,
    ) -> Result<(), PriorError> {
        archive.validate()?;
        legacy.validate()?;
        let choices = PriorChoices::new(archive);
        if let Some(startup) = choices.startup() {
            self.set_prior(startup.clone())?;
            self.prior_choices = Some(Arc::new(choices));
        } else {
            self.set_prior(legacy)?;
        }
        Ok(())
    }

    fn install_prior(&mut self, snapshot: PriorSnapshot) {
        self.prior = snapshot;
        let status = self.parts.status();
        for (&dev, tracker) in &mut self.trackers {
            if let Some(ridge) = &mut tracker.ridge {
                let (part, ids) = prior_assignment(status, dev);
                let source = (self.params.prior == 1.0)
                    .then(|| {
                        self.prior
                            .parts
                            .iter()
                            .find(|p| Some(p.part) == part)
                            .cloned()
                    })
                    .flatten();
                ridge.set_parts(part, ids, source, false);
                tracker.ridge_active = None;
            }
        }
    }
    /// Copy only qualifying parts, in canonical anatomical order. The caller
    /// owns serialization, timestamps, and preservation of older disk records.
    pub fn prior_snapshot(&self) -> PriorSnapshot {
        if self.method != Method::Ridge {
            return PriorSnapshot::default();
        }
        if self.params.prior_form == 2 {
            return self
                .binned_prior_snapshot()
                .last()
                .map_or_else(PriorSnapshot::default, BinnedPrior::collapsed);
        }
        let mut parts: Vec<_> = self
            .trackers
            .values()
            .filter_map(|t| t.ridge.as_ref()?.prior_snapshot(&self.params))
            .collect();
        parts.sort_by_key(|p| p.part);
        PriorSnapshot { parts }
    }

    /// Copy only qualified, confirmed height bins from this session.
    pub fn binned_prior_snapshot(&self) -> Vec<BinnedPrior> {
        if self.method != Method::Ridge || self.params.prior_form != 2 {
            return Vec::new();
        }
        let mut night = Vec::new();
        for ridge in self
            .trackers
            .values()
            .filter_map(|tracker| tracker.ridge.as_ref())
        {
            for cohort in ridge.binned_prior_snapshot(&self.params) {
                record_binned_prior(&mut night, cohort, &self.params);
            }
        }
        night
    }

    /// Signatures of startup groups selected this night, independent of whether
    /// enough new observations have been confirmed to update their sums.
    pub fn used_prior_fits(&self) -> Vec<[super::FitBaseline; 3]> {
        let Some(choices) = &self.prior_choices else {
            return Vec::new();
        };
        self.used_prior_groups
            .iter()
            .filter_map(|&index| choices.fit(index).cloned())
            .collect()
    }

    fn mark_prior_used(used: &mut Vec<usize>, index: usize) {
        used.retain(|&previous| previous != index);
        used.push(index);
    }

    fn select_prior_fit(&mut self, refitted: bool) {
        let Some(choices) = &self.prior_choices else {
            return;
        };
        let Some(fit) = self.fit.fit_set() else {
            return;
        };
        let (chosen, snapshot) = choices.select(&fit, &self.params).map_or_else(
            || (None, PriorSnapshot::default()),
            |(index, snapshot)| (Some(index), snapshot),
        );
        if !refitted && self.selected_fit == Some(chosen) {
            return;
        }
        self.selected_fit = Some(chosen);
        if self.params.prior == 1.0
            && let Some((index, _)) = chosen
        {
            Self::mark_prior_used(&mut self.used_prior_groups, index);
        }
        if !refitted && self.prior == snapshot {
            // The startup group can already have passed its numerical check.
            // Keep those coefficients when the standing fit confirms it.
            return;
        }
        self.install_prior(snapshot);
        for tracker in self.trackers.values_mut() {
            tracker.mix.active = None;
        }
    }
    pub fn prior_status(&self, dev: u32) -> PriorStatus {
        self.trackers
            .get(&dev)
            .and_then(|t| t.ridge.as_ref())
            .map_or_else(PriorStatus::default, Ridge::prior_status)
    }
    /// Whether the selected subset's coefficients include the startup prior.
    pub fn ridge_uses_prior(&self, dev: u32, mask: u8) -> bool {
        self.trackers
            .get(&dev)
            .and_then(|tracker| tracker.ridge.as_ref())
            .is_some_and(|ridge| ridge.uses_prior(mask))
    }
    /// Connected OpenUT devices, independent of temporary reference eligibility.
    pub fn connected_tracker_count(&self) -> usize {
        self.connected.len()
    }
    /// These diagnostics stay separate from the motion recording format.
    pub fn take_prior_events(&mut self) -> Vec<PriorEvent> {
        std::mem::take(&mut self.prior_events)
    }
    fn part_event(&mut self, event: PartEvent, previous: PartStatus) {
        let previous_torso = previous.torso;
        if self.params.fit_watch == 1.0 && event.kind != PartEventKind::Decided {
            for (part, old, new) in [
                (Part::Torso, previous.torso, event.status.torso),
                (Part::Left, previous.left, event.status.left),
                (Part::Right, previous.right, event.status.right),
            ] {
                if old != new || event.kind == PartEventKind::Reset {
                    self.fit.reset(part);
                    if self.params.leg == 1.0 {
                        for (&dev, tracker) in &mut self.trackers {
                            if part == Part::Torso || old == Some(dev) || new == Some(dev) {
                                tracker.leg = None;
                            }
                        }
                    }
                    self.prior.parts.retain(|prior| prior.part != part);
                    for prior in &mut self.prior.parts {
                        prior.subsets.retain(|s| !s.references.contains(&part));
                    }
                    self.prior.parts.retain(|prior| !prior.subsets.is_empty());
                    for (&dev, tracker) in &mut self.trackers {
                        if old == Some(dev) || new == Some(dev) {
                            tracker.pairs.clear();
                            tracker.ridge = tracker.ridge.as_ref().map(|_| Ridge::new());
                            tracker.ridge_active = None;
                            tracker.active = None;
                            tracker.ridge_available_mask = None;
                            tracker.mix = mix::State::default();
                        } else {
                            for changed in [old, new].into_iter().flatten() {
                                tracker.pairs.remove(&ReferenceId::Tracker(changed));
                                if tracker.active.as_ref().is_some_and(|active| {
                                    active.reference == ReferenceId::Tracker(changed)
                                }) {
                                    tracker.active = None;
                                }
                            }
                            if let Some(ridge) = &mut tracker.ridge {
                                ridge.reset_fit_assignment(part);
                            }
                        }
                    }
                }
            }
        }
        let invalidate =
            event.kind != PartEventKind::Decided || event.status.torso != previous_torso;
        if event.status.torso != previous_torso {
            self.torso_distance = TorsoDistance::default();
        }
        for (&dev, tracker) in &mut self.trackers {
            if let Some(ridge) = &mut tracker.ridge {
                let discard_active = tracker.ridge_active.as_ref().is_some_and(|active| {
                    ridge.uses_prior(active.model.mask)
                        || (invalidate && active.model.mask & ridge::HIP_MASK != 0)
                });
                if invalidate {
                    ridge.set_torso(event.status.torso);
                }
                let (part, ids) = prior_assignment(event.status, dev);
                let source = (self.params.prior == 1.0)
                    .then(|| {
                        self.prior
                            .parts
                            .iter()
                            .find(|p| Some(p.part) == part)
                            .cloned()
                    })
                    .flatten();
                ridge.set_parts(
                    part,
                    ids,
                    source,
                    event.kind != PartEventKind::Decided && self.params.fit_watch == 0.0,
                );
                if discard_active {
                    tracker.ridge_active = None;
                    tracker.mix.active = None;
                }
            }
            if invalidate
                && tracker
                    .ridge_available_mask
                    .is_some_and(|mask| mask & ridge::HIP_MASK != 0)
            {
                tracker.ridge_available_mask = None;
            }
        }
        self.part_events.push(event);
    }
    fn reset_parts(&mut self, at_us: u64) {
        if self.method == Method::Ridge {
            let previous = self.parts.status();
            let event = self.parts.reset(at_us);
            self.part_event(event, previous);
            if self.params.fit_watch == 1.0 {
                self.prior = self.original_prior.clone();
                self.selected_fit = None;
            }
        }
    }
    fn learn_parts(
        &mut self,
        sample: TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        referenceable: bool,
    ) {
        if self.method != Method::Ridge {
            return;
        }
        let mut positions = Vec::new();
        let excluded = self
            .guards
            .get(&sample.dev)
            .is_some_and(|g| sample.at_us < g.excluded_until)
            || self.misplaced(sample.dev);
        if referenceable && !excluded && self.connected.len() == 3 {
            let refs = guarded(refs, &self.guards, sample.at_us);
            for &dev in &self.connected {
                if dev == sample.dev {
                    positions.push((dev, sample.position));
                } else if let Some(reference) = refs.get(&ReferenceId::Tracker(dev)) {
                    positions.push((dev, reference.position));
                } else {
                    positions.clear();
                    break;
                }
            }
        }
        let previous = self.parts.status();
        // Consume the second even when its first learning call cannot vote.
        if let Some(event) = self.parts.observe(
            sample.at_us,
            &positions,
            refs.get(&ReferenceId::Hmd),
            &self.params,
        ) {
            self.part_event(event, previous);
        }
        if self.params.fit_watch == 1.0 && referenceable && !excluded {
            let safe_refs = guarded(refs, &self.guards, sample.at_us);
            let changes = self.fit.observe(
                sample,
                &safe_refs,
                self.parts.status(),
                self.parts.vote_matches(sample.at_us),
                &self.params,
            );
            let compare = !changes.is_empty();
            let mut refitted = false;
            for (part, kind) in changes {
                let refit = kind == super::FitEventKind::Refit;
                if refit {
                    refitted = true;
                    self.leg_refitted(part, sample.at_us);
                    self.prior.parts.retain(|prior| prior.part != part);
                    for prior in &mut self.prior.parts {
                        prior.subsets.retain(|s| !s.references.contains(&part));
                    }
                    self.prior.parts.retain(|prior| !prior.subsets.is_empty());
                    if part == Part::Torso {
                        self.torso_distance = TorsoDistance::default();
                    }
                }
                for tracker in self.trackers.values_mut() {
                    if let Some(ridge) = &mut tracker.ridge {
                        ridge.fit_change(part, refit, &self.params);
                    }
                }
            }
            if compare && self.prior_choices.is_some() {
                self.select_prior_fit(refitted);
            }
            if self.fit.checked(sample.at_us) {
                for tracker in self.trackers.values_mut() {
                    if let Some(ridge) = &mut tracker.ridge {
                        let rejected = ridge.fit_update(
                            &self.fit,
                            &self.params,
                            compare && self.prior_choices.is_none(),
                        );
                        if let Some(part) = ridge.prior_status().part {
                            if let Some(source) =
                                self.prior.parts.iter_mut().find(|p| p.part == part)
                            {
                                source
                                    .subsets
                                    .retain(|s| !rejected.contains(&(s.references.clone(), s.hip)));
                            }
                            self.prior.parts.retain(|p| !p.subsets.is_empty());
                        }
                    }
                }
            }
        }
    }
    /// `resume_guard` neither learns this tracker nor uses it as a reference.
    fn misplaced(&self, dev: u32) -> bool {
        self.resume_watches
            .get(&dev)
            .is_some_and(|s| s.watch.excludes())
    }
    fn drop_misplaced(&self, refs: &mut BTreeMap<ReferenceId, Reference>) {
        refs.retain(|id, _| !matches!(id, ReferenceId::Tracker(dev) if self.misplaced(*dev)));
    }
    /// Leave out the references which an estimate must not use by the learning
    /// rules: misplaced trackers, and the torso while the HMD is away from it.
    fn drop_distrusted(&self, refs: &mut BTreeMap<ReferenceId, Reference>, at_us: u64) {
        self.drop_misplaced(refs);
        if self.torso_distance.excludes(at_us)
            && let Some(torso) = self.known_torso()
        {
            refs.remove(&ReferenceId::Tracker(torso));
        }
    }
    /// Watch the actual tracker report after sending the outgoing pose.
    fn watch_resume(
        &mut self,
        sample: &TrackerSample,
        eligible: bool,
        refs: &BTreeMap<ReferenceId, Reference>,
    ) {
        if self.params.resume_guard != 1.0 {
            return;
        }
        let mut state = self.resume_watches.remove(&sample.dev).unwrap_or_default();
        let part = ResumePart::of(self.parts.status().torso, sample.dev);
        let finding = state
            .watch
            .observe(sample, eligible, refs, part, &self.params);
        let turn = self.gate == Gate::Turn;
        if let Some(entry) = finding {
            state.models = self.trackers.get(&sample.dev).map(|t| ResumeModels {
                pairs: t.pairs.clone(),
                ridge: t.ridge.clone(),
            });
            let before = state.watch.take_before_samples();
            state.watch.set_before_model(before.iter().map(|p| {
                check_resume_model(
                    state.models.as_mut(),
                    &p.sample,
                    &p.refs,
                    &p.ridge_refs,
                    turn,
                    &self.params,
                )
            }));
            let count = &mut self
                .learning_rule_statistics
                .entry(sample.dev)
                .or_default()
                .wrong_resumes;
            *count = count.saturating_add(1);
            self.wrong_resumes.push(entry);
        }
        if state.watch.needs_check(sample.at_us) {
            let ridge_refs = guarded(refs, &self.guards, sample.at_us);
            let check = check_resume_model(
                state.models.as_mut(),
                sample,
                refs,
                &ridge_refs,
                turn,
                &self.params,
            );
            if let Some(update) = state.watch.check(sample.at_us, check, &self.params) {
                self.wrong_resumes.push(update);
            }
        }
        state.watch.end_due_jump(sample.at_us);
        if let Some(report) = state.watch.take_completed() {
            state.models = None;
            if self.capture_resume_reports {
                self.resume_reports.push(report);
            }
        }
        if eligible {
            state
                .watch
                .remember(*sample, refs, || guarded(refs, &self.guards, sample.at_us));
        }
        self.resume_watches.insert(sample.dev, state);
    }
    #[cfg(test)]
    fn check_model(
        &mut self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
    ) -> ModelCheck {
        let Some(t) = self.trackers.get_mut(&sample.dev) else {
            return ModelCheck::NoModel;
        };
        let ridge_refs = guarded(refs, &self.guards, sample.at_us);
        check_resume_models(
            &t.pairs,
            t.ridge.as_mut(),
            sample,
            refs,
            &ridge_refs,
            self.gate == Gate::Turn,
            &self.params,
        )
    }
    fn leg_refitted(&mut self, part: Part, at_us: u64) {
        if self.params.leg != 1.0 {
            return;
        }
        let status = self.parts.status();
        for dev in match part {
            Part::Torso => [status.left, status.right],
            Part::Left => [status.left, None],
            Part::Right => [status.right, None],
        }
        .into_iter()
        .flatten()
        {
            if let Some(tracker) = self.trackers.get_mut(&dev) {
                tracker.leg.get_or_insert_with(Box::default).refit(at_us);
            }
        }
    }

    fn leg_baselines(&self, dev: u32) -> Option<(u32, leg::Baselines)> {
        if self.params.leg != 1.0 || self.method != Method::Ridge || self.gate != Gate::Turn {
            return None;
        }
        let torso = self.known_torso()?;
        let status = self.parts.status();
        let part = if status.left == Some(dev) {
            Part::Left
        } else if status.right == Some(dev) {
            Part::Right
        } else {
            return None;
        };
        Some((
            torso,
            leg::Baselines::new(
                part,
                self.fit.baseline(part)?,
                self.fit.baseline(Part::Torso)?,
            )?,
        ))
    }

    /// The torso, once all three parts are known.
    fn known_torso(&self) -> Option<u32> {
        let status = self.parts.status();
        status
            .torso
            .filter(|_| status.left.is_some() && status.right.is_some())
    }
    fn learning_guarded(&self, dev: u32, at_us: u64) -> bool {
        self.params.learn_guard == 1.0
            && self
                .learning_guards
                .get(&dev)
                .is_some_and(|guard| at_us < guard.excluded_until)
    }
    /// Notice that the HMD was taken off, at the poses of any tracker.
    fn watch_torso_distance(
        &mut self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
    ) {
        if self.params.torso_far != 1.0 {
            return;
        }
        let Some(torso) = self.known_torso() else {
            return;
        };
        let position = if torso == sample.dev {
            (base_status(sample.status) == 2).then_some(sample.position)
        } else {
            refs.get(&ReferenceId::Tracker(torso)).map(|r| r.position)
        };
        // A torso at a wrong position says nothing about the HMD.
        if let (Some(position), Some(hmd)) = (position, refs.get(&ReferenceId::Hmd))
            && !self.learning_guarded(torso, sample.at_us)
            && !self.misplaced(torso)
        {
            self.torso_distance
                .observe(sample.at_us, position, hmd.position, &self.params);
        }
        if torso == sample.dev {
            let far_us = self.torso_distance.take_far_us();
            let total = &mut self
                .learning_rule_statistics
                .entry(torso)
                .or_default()
                .torso_far_us;
            *total = total.saturating_add(far_us);
        }
    }
    /// The height below which `dev` is not sent, before the margin.
    fn floor_for(&self, dev: u32) -> Option<f64> {
        let status = self.parts.status();
        let (1.0, Some(torso), Some(left), Some(right)) = (
            self.params.floor_self,
            status.torso,
            status.left,
            status.right,
        ) else {
            return self.floor;
        };
        let lowest = |dev: u32| self.trackers.get(&dev)?.ridge.as_ref()?.lowest_height();
        let learned = if dev != torso {
            lowest(dev)
        } else if lowest(left).is_some() || lowest(right).is_some() {
            // Its own poses may only be of standing and sitting, and must not
            // keep it from lying down where the feet already are.
            [torso, left, right]
                .into_iter()
                .filter_map(lowest)
                .reduce(f64::min)
        } else {
            None
        };
        learned.or(self.floor)
    }
    pub fn set_runaway(&mut self, enabled: bool) {
        self.runaway = enabled;
    }
    pub fn set_report_tracked(&mut self, enabled: bool) {
        self.report_tracked = enabled;
    }
    pub fn set_method(&mut self, method: Method) {
        self.method = method;
        if method == Method::Joint {
            self.parts = Parts::default();
            self.part_events.clear();
            self.prior_events.clear();
            self.guards.clear();
            self.torso_distance = TorsoDistance::default();
            for tracker in self.trackers.values_mut() {
                tracker.ridge = None;
                tracker.ridge_active = None;
                tracker.ridge_available_mask = None;
            }
        }
    }
    pub fn set_gate(&mut self, gate: Gate) {
        self.gate = gate;
    }
    pub fn ridge_status(&self, dev: u32) -> Option<RidgeStatus> {
        Some(
            self.trackers
                .get(&dev)?
                .ridge
                .as_ref()?
                .status(&self.params),
        )
    }

    /// A copy of what `dev`'s ridge models have learned; `None` until one of
    /// them is ready. Only the offline evaluation uses it.
    pub fn ridge_learned(&self, dev: u32) -> Option<RidgeLearned> {
        self.trackers
            .get(&dev)?
            .ridge
            .as_ref()?
            .learned(&self.params)
    }
    /// The leverage of an input in `learned`, usually taken from this estimator
    /// earlier. The references are the ones the models could use now.
    pub fn ridge_leverage(
        &self,
        learned: &RidgeLearned,
        sample: &TrackerSample,
        references: &[Reference],
    ) -> Option<f64> {
        let (refs, _) = available(references, sample.at_us, sample.dev, &self.params);
        let mut refs = guarded(&refs, &self.guards, sample.at_us);
        self.drop_distrusted(&mut refs, sample.at_us);
        learned.leverage(sample, &refs, &self.params)
    }
    pub fn diagnostics(&self, dev: u32) -> Option<Diagnostics> {
        let tracker = self.trackers.get(&dev)?;
        Some(Diagnostics {
            ridge_active_mask: tracker
                .ridge_active
                .as_ref()
                .map(|active| active.model.mask),
            ridge_available_mask: tracker.ridge_available_mask,
            turned: tracker.turned,
            turn_deg: tracker.loss_turn_deg,
            hold_reason: tracker
                .hold_reason
                .filter(|_| tracker.phase == Phase::Holding),
        })
    }

    /// A stopped runaway can be estimating or holding without a usable model.
    /// It stays active through its losses unless `runaway_return` is 0.
    pub fn runaway_active(&self, dev: u32) -> bool {
        self.trackers.get(&dev).is_some_and(|t| t.stop.is_some())
    }

    /// Changes calibration availability and discards all dependent learning.
    pub fn set_calibrated(&mut self, available: bool, at_us: u64) -> Vec<Event> {
        if self.calibrated == available {
            return Vec::new();
        }
        self.calibrated = available;
        self.reset_all(Reason::Calibration, at_us)
    }
    pub fn reset_all(&mut self, reason: Reason, at_us: u64) -> Vec<Event> {
        self.reset_parts(at_us);
        self.guards.clear();
        self.learning_guards.clear();
        if matches!(reason, Reason::Calibration | Reason::SpaceChange) {
            self.floor = None;
            let watches = std::mem::take(&mut self.resume_watches);
            for mut state in watches.into_values() {
                self.end_resume(&mut state, at_us, ResumeEnd::Reset);
            }
        } else {
            for state in self.resume_watches.values_mut() {
                state.watch.interrupt(at_us);
            }
        }
        self.trackers
            .iter_mut()
            .map(|(&dev, t)| reset(t, dev, reason, at_us))
            .collect()
    }
    /// A reconnect resets this tracker and every pair which used it as a reference.
    pub fn reset_tracker(&mut self, dev: u32, reason: Reason, at_us: u64) -> Vec<Event> {
        self.guards.remove(&dev);
        self.learning_guards.remove(&dev);
        if reason == Reason::Reconnect {
            self.reconnect_resume(dev, at_us);
        } else if let Some(mut state) = self.resume_watches.remove(&dev) {
            self.end_resume(&mut state, at_us, ResumeEnd::Reset);
        }
        let mut events = Vec::new();
        if let Some(t) = self.trackers.get_mut(&dev) {
            events.push(reset(t, dev, reason, at_us));
        }
        events.extend(self.forget_reference(ReferenceId::Tracker(dev), at_us));
        events
    }
    fn end_resume(&mut self, state: &mut ResumeState, at_us: u64, reason: ResumeEnd) {
        state.watch.finish(at_us, reason);
        if let Some(report) = state.watch.take_completed()
            && self.capture_resume_reports
        {
            self.resume_reports.push(report);
        }
    }
    fn reconnect_resume(&mut self, dev: u32, at_us: u64) {
        if let Some(state) = self.resume_watches.get_mut(&dev) {
            state.watch.reconnect(at_us);
            if let Some(report) = state.watch.take_completed() {
                state.models = None;
                if self.capture_resume_reports {
                    self.resume_reports.push(report);
                }
            }
        }
    }
    /// A disconnect clears this tracker while other ridge models retain its
    /// fixed slot and learned subsets until it actually reconnects.
    pub fn disconnect_tracker(&mut self, dev: u32, at_us: u64) -> Vec<Event> {
        self.connected.remove(&dev);
        self.reset_parts(at_us);
        self.guards.remove(&dev);
        self.learning_guards.remove(&dev);
        self.reconnect_resume(dev, at_us);
        let mut events = Vec::new();
        if let Some(tracker) = self.trackers.get_mut(&dev) {
            events.push(reset(tracker, dev, Reason::Reconnect, at_us));
        }
        events.extend(self.disconnect_reference(ReferenceId::Tracker(dev), at_us));
        events
    }
    /// OpenUT has made this connected tracker the host, or repeated the start
    /// commands of its role, which restarts its tracking. The state 3 which
    /// begins within `role_restart_s` keeps the learning: the tracker stays
    /// connected and nobody touched it. Callers report only trackers which have
    /// been tracked on this connection.
    pub fn host_changed(&mut self, dev: u32, at_us: u64) {
        if let Some(tracker) = self.trackers.get_mut(&dev) {
            tracker.host_changed_at = Some(at_us);
        }
    }
    /// One entry for each state 3 which kept its learning, for the app log.
    pub fn take_role_restarts(&mut self) -> Vec<RoleRestart> {
        std::mem::take(&mut self.role_restarts)
    }
    /// Invalidates learning on a device-kind/role change or tracker reconnect.
    pub fn forget_reference(&mut self, id: ReferenceId, at_us: u64) -> Vec<Event> {
        if matches!(id, ReferenceId::Tracker(_)) {
            self.reset_parts(at_us);
        }
        for tracker in self.trackers.values_mut() {
            if let Some(ridge) = &mut tracker.ridge
                && let Some(bit) = ridge.invalidate_reference(id)
                && tracker
                    .ridge_active
                    .as_ref()
                    .is_some_and(|active| active.model.mask & bit != 0)
            {
                tracker.ridge_active = None;
            }
        }
        self.disconnect_reference(id, at_us)
    }
    /// A temporarily disconnected reference retains ridge slots and learning.
    pub fn disconnect_reference(&mut self, id: ReferenceId, at_us: u64) -> Vec<Event> {
        let mut events = Vec::new();
        for (&dev, t) in &mut self.trackers {
            if t.pairs.remove(&id).is_some() {
                if t.active.as_ref().is_some_and(|a| a.reference == id) {
                    t.active = None;
                }
                events.push(event(
                    dev,
                    at_us,
                    EventKind::Reset,
                    Some(id),
                    None,
                    0.0,
                    Some(Reason::RefLost),
                ));
            }
        }
        events
    }
    pub fn pair_status(&self, dev: u32, id: ReferenceId) -> Option<PairStatus> {
        let p = self.trackers.get(&dev)?.pairs.get(&id)?;
        Some(PairStatus {
            reference: id,
            theta: p.theta(),
            samples: p.samples(),
            pairs: p.pairs(),
            outliers: p.outliers(),
            score_m: p.score(),
            hold_score_m: p.hold_score(),
            sigma_m: p.sigma(),
            ready: p.ready(&self.params),
            errors: p.last_errors().map(|e| {
                e.map(|v| ScoreObservation {
                    start_us: v.start_us,
                    at_us: v.at_us,
                    model: v.model,
                    hold: v.hold,
                    theta: v.theta,
                    offset: v.offset,
                })
            }),
        })
    }
    /// Records a known tracked floor observation without storing its coordinates.
    pub fn observe_floor(&mut self, height: f64) {
        if height.is_finite() {
            self.floor = Some(self.floor.map_or(height, |old| old.min(height)));
        }
    }

    /// Seed a fresh runtime's fallback with the last position actually sent.
    /// This retains no fit, scoring history, loss branch or recovery blend.
    pub fn seed_position(&mut self, dev: u32, position: Vec3) {
        if finite(position) {
            self.trackers.insert(
                dev,
                Tracker {
                    last_position: Some(position),
                    ..Tracker::default()
                },
            );
        }
    }

    pub fn prepare(&mut self, sample: TrackerSample, references: &[Reference]) -> EstimateOutput {
        if self.connected.insert(sample.dev) && self.parts.status().torso_votes > 0 {
            self.reset_parts(sample.at_us);
        }
        let (mut refs, invalid_references) =
            available(references, sample.at_us, sample.dev, &self.params);
        self.statistics.invalid_references = self
            .statistics
            .invalid_references
            .saturating_add(invalid_references);
        for r in refs.values() {
            if matches!(
                r.id,
                ReferenceId::Left | ReferenceId::Right | ReferenceId::Tracker(_)
            ) {
                self.observe_floor(r.position.y);
            }
        }
        self.drop_distrusted(&mut refs, sample.at_us);
        let state3_started = base_status(sample.status) == 3
            && finite(sample.position)
            && finite(sample.velocity)
            && sample.rotation.normalized().is_some()
            && self.trackers.get(&sample.dev).is_none_or(|t| {
                t.last_status != 3 && t.last_at.is_none_or(|at| sample.at_us >= at)
            });
        let since_host_change = self
            .trackers
            .get(&sample.dev)
            .and_then(|t| sample.at_us.checked_sub(t.host_changed_at?))
            .filter(|&since_us| {
                state3_started
                    && self.params.role_restart_s > 0.0
                    && seconds(since_us) <= self.params.role_restart_s
            });
        if state3_started {
            // The position before a loss is forgotten even when the learning is
            // kept: unlearned-posture §3.6 makes no exception for a host change.
            if let Some(mut state) = self.resume_watches.remove(&sample.dev) {
                self.end_resume(&mut state, sample.at_us, ResumeEnd::Reset);
            }
        }
        let dependent_events = if state3_started && since_host_change.is_none() {
            self.learning_guards.remove(&sample.dev);
            self.forget_reference(ReferenceId::Tracker(sample.dev), sample.at_us)
        } else {
            Vec::new()
        };
        let ridge_refs = guarded(&refs, &self.guards, sample.at_us);
        let guarded_start = self.params.guard_start == 1.0
            && self.params.learn_guard == 1.0
            && self
                .learning_guards
                .get(&sample.dev)
                .is_some_and(|guard| sample.at_us < guard.excluded_until);
        let floor = self.floor_for(sample.dev);
        let variance_enabled = self.params.uses_loss_variance()
            && self.method == Method::Ridge
            && self.gate == Gate::Turn;
        let mix_enabled = variance_enabled && self.params.ood_mix != 0.0;
        let mix_torso = self.known_torso() == Some(sample.dev);
        let turn_deg = match (self.method, self.parts.status().torso) {
            (Method::Ridge, Some(torso)) if torso == sample.dev => self.params.turn_torso_deg,
            (Method::Ridge, Some(_)) => self.params.turn_foot_deg,
            _ => self.params.turn_undecided_deg,
        };
        let estimated_torso = (self.params.torso_est == 1.0
            && variance_enabled
            && base_status(sample.status) == 4
            && (self.params.ood_mix != 2.0
                || self
                    .trackers
                    .get(&sample.dev)
                    .is_some_and(|t| t.mix.ready())))
        .then(|| self.known_torso())
        .flatten()
        .filter(|&torso| {
            torso != sample.dev
                && self.connected.contains(&torso)
                && !self.misplaced(torso)
                && !self.torso_distance.excludes(sample.at_us)
        })
        .and_then(|torso| self.trackers.get(&torso))
        .filter(|torso| torso.stop.is_none() && torso.last_status == 4)
        .and_then(|torso| torso.estimated_torso)
        .filter(|torso| {
            sample
                .at_us
                .checked_sub(torso.at_us)
                .is_some_and(|age| age <= 100_000)
        });
        let leg_input = (base_status(sample.status) == 4)
            .then(|| {
                let (torso, baselines) = self.leg_baselines(sample.dev)?;
                let torso = ridge_refs
                    .get(&ReferenceId::Tracker(torso))
                    .map(leg::Torso::from)
                    .or_else(|| estimated_torso.map(leg::Torso::from))?;
                Some((torso, baselines))
            })
            .flatten();
        let t = self.trackers.entry(sample.dev).or_default();
        if base_status(sample.status) != 4
            && let Some(leg) = &mut t.leg
        {
            leg.pause();
        }
        if self.params.torso_est == 1.0 {
            t.estimated_torso = None;
        }
        t.pending = None;
        t.mix.enabled = mix_enabled;
        if !mix_enabled {
            t.mix.active = None;
        }
        t.mix.torso = mix_torso;
        t.mix.diagnostics = None;
        t.mix.loss_diagnostics = None;
        t.ridge_available_mask = None;
        if t.last_at.is_some_and(|last| sample.at_us < last) {
            self.statistics.backwards = self.statistics.backwards.saturating_add(1);
            if let Some(leg) = &mut t.leg {
                leg.interrupt();
            }
            interrupt_runaway(t);
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            if let Some(ridge) = &mut t.ridge {
                ridge.interrupt();
            }
            return fallback(t, sample, false);
        }
        if !finite(sample.position)
            || !finite(sample.velocity)
            || sample.rotation.normalized().is_none()
        {
            self.statistics.nonfinite = self.statistics.nonfinite.saturating_add(1);
            if let Some(leg) = &mut t.leg {
                leg.interrupt();
            }
            interrupt_runaway(t);
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            if let Some(ridge) = &mut t.ridge {
                ridge.interrupt();
            }
            return fallback(t, sample, true);
        }
        let previous = t.last_position;
        let previous_phase = t.phase;
        let status = base_status(sample.status);
        if status == 2 && std::mem::take(&mut t.restarting) {
            t.host_changed_at = None;
        }
        // A restarted tracker has not proved that its orientation fits the map
        // again, so state 4 holds like state 3 until the first tracked pose.
        let restarting = status == 4 && t.restarting;
        let lost = status == 4 && !restarting;
        if lost && t.loss_rotation.is_none() {
            t.loss_rotation = sample.rotation.normalized();
            t.loss_turn_deg = Some(turn_deg);
            t.turned = false;
            if variance_enabled && t.stop.is_none() {
                t.mix.anchor = previous
                    .zip(refs.get(&ReferenceId::Hmd))
                    .and_then(|(p, h)| Anchor::new(&sample, p, h.position));
                t.mix.active = None;
            }
        } else if status == 2 {
            t.loss_rotation = None;
            t.loss_turn_deg = None;
            t.turned = false;
        }
        if lost
            && self.gate == Gate::Turn
            && !t.turned
            && let (Some(initial), Some(current)) = (t.loss_rotation, sample.rotation.normalized())
        {
            let dot = (initial.w * current.w
                + initial.x * current.x
                + initial.y * current.y
                + initial.z * current.z)
                .abs()
                .clamp(0.0, 1.0);
            // Normalizing both quaternions and summing four products can
            // round an exact boundary upward. Cover that roundoff without
            // moving a measurably smaller angle across the threshold.
            t.turned = dot
                <= (t.loss_turn_deg.unwrap_or(turn_deg).to_radians() * 0.5).cos()
                    + 4.0 * f64::EPSILON;
        }
        let frame = if self.method == Method::Ridge && self.calibrated {
            let status = self.parts.status();
            let ridge = t.ridge.get_or_insert_with(|| {
                let mut ridge = Ridge::new();
                if status.torso.is_some() {
                    ridge.set_torso(status.torso);
                }
                let (part, ids) = prior_assignment(status, sample.dev);
                let source = (self.params.prior == 1.0)
                    .then(|| {
                        self.prior
                            .parts
                            .iter()
                            .find(|p| Some(p.part) == part)
                            .cloned()
                    })
                    .flatten();
                ridge.set_parts(part, ids, source, false);
                ridge
            });
            let before = ridge.ignored_references();
            let frame = ridge.frame(&sample, &ridge_refs, &self.params);
            self.statistics.ignored_ridge_references = self
                .statistics
                .ignored_ridge_references
                .saturating_add(ridge.ignored_references().saturating_sub(before));
            frame
        } else {
            None
        };
        let frame = estimated_torso
            .and_then(|torso| {
                t.ridge
                    .as_ref()?
                    .estimated_frame(&sample, &ridge_refs, torso, &self.params)
            })
            .or(frame);
        t.ridge_available_mask = frame.as_ref().map(|frame| frame.mask);
        let dt = t
            .last_at
            .map_or(0.0, |last| seconds(sample.at_us.saturating_sub(last)));
        let mut events = dependent_events;
        if status == 2 {
            t.tracked_since.get_or_insert(sample.at_us);
        } else {
            t.tracked_since = None;
            interrupt_runaway(t);
        }
        if status == 3 {
            if let Some(since_us) = since_host_change {
                if !std::mem::replace(&mut t.restarting, true) {
                    self.role_restarts.push(RoleRestart {
                        at_us: sample.at_us,
                        dev: sample.dev,
                        since_us,
                    });
                }
                hold_restart(t, &sample, &mut events);
            } else if t.last_status != 3 {
                events.push(reset(t, sample.dev, Reason::State3, sample.at_us));
            }
            t.phase = Phase::Holding;
        }
        let mut position = sample.position;
        let mut state = sample.state;
        let mut velocity = sample.velocity;
        let mut clamped = false;
        let mut sent_variance = None;
        let continues = self.params.runaway_return == 1.0;
        if status == 2 && t.stop.is_some() {
            if let Some(stop) = &mut t.stop
                && std::mem::take(&mut stop.losing)
            {
                // The same stop goes on: this is not another detection.
                stop.timeout_from = sample.at_us;
                events.push(active_event(
                    t,
                    &sample,
                    EventKind::Runaway,
                    Reason::Continued,
                    &self.params,
                ));
            }
            if let Some(reason) = runaway_ended(t, &sample, &refs, frame.as_ref(), &self.params) {
                // A timeout discards only the model actually used for output.
                // Holding without a model must not erase otherwise useful fits,
                // and a tracker which left the body says nothing about them.
                let reference = t
                    .ridge_active
                    .as_ref()
                    .map(|_| ReferenceId::Ridge)
                    .or_else(|| t.active.as_ref().map(|a| a.reference));
                if reason == Reason::Timeout
                    && (!continues || t.stop.as_ref().is_some_and(|s| s.rule == Reason::Residual))
                    && let Some(id) = reference
                {
                    if id == ReferenceId::Ridge {
                        t.ridge = None;
                    } else {
                        t.pairs.remove(&id);
                    }
                    events.push(event(
                        sample.dev,
                        sample.at_us,
                        EventKind::Reset,
                        Some(id),
                        None,
                        0.0,
                        Some(Reason::Outlier),
                    ));
                }
                let first = events.len();
                begin_blend(t, &sample, &self.params, &mut events);
                if !events[first..].iter().any(|e| e.kind == EventKind::Recover) {
                    events.insert(
                        first,
                        event(
                            sample.dev,
                            sample.at_us,
                            EventKind::Recover,
                            reference,
                            None,
                            0.0,
                            Some(reason),
                        ),
                    );
                } else {
                    for event in &mut events[first..] {
                        if event.kind == EventKind::Recover {
                            event.reason = Some(reason);
                        }
                    }
                }
            }
        } else if status == 2 && matches!(t.phase, Phase::Estimating | Phase::Holding) {
            // The first pose after a loss is judged before blending toward it.
            if continues
                && self.runaway
                && self.calibrated
                && far_from_body(t, &sample, &refs, &self.params)
            {
                if t.active.is_some() || t.ridge_active.is_some() {
                    // Keep the loss's model and offset. Its output is already
                    // near the body, so there is nothing to reconnect.
                    if t.mix.active.is_some()
                        && let (Some(frame), Some(model)) =
                            (&frame, t.ridge_active.as_ref().map(|a| a.model.clone()))
                    {
                        t.mix.runaway_anchor(sample.at_us, &self.params);
                        connect_mix(
                            t,
                            &sample,
                            &refs,
                            frame,
                            model,
                            &self.params,
                            EventKind::Runaway,
                            &mut events,
                        );
                        if let Some(event) = events.last_mut() {
                            event.reason = Some(Reason::Return);
                        }
                    } else {
                        events.push(active_event(
                            t,
                            &sample,
                            EventKind::Runaway,
                            Reason::Return,
                            &self.params,
                        ));
                    }
                    t.stop = Some(Stop::new(Reason::Return, sample.at_us));
                } else {
                    enter_runaway(
                        t,
                        &sample,
                        &refs,
                        frame.as_ref(),
                        &self.params,
                        self.gate,
                        Reason::Return,
                        &mut events,
                    );
                }
            } else {
                begin_blend(t, &sample, &self.params, &mut events);
            }
        } else if status == 2
            && self.runaway
            && self.calibrated
            && let Some(reason) = match t.phase {
                Phase::Tracking => {
                    runaway_detected(t, &sample, &refs, frame.as_ref(), self.gate, &self.params)
                }
                Phase::Blending if continues => {
                    observe_far(t, &sample, &refs, &self.params).then_some(Reason::Far)
                }
                _ => None,
            }
        {
            enter_runaway(
                t,
                &sample,
                &refs,
                frame.as_ref(),
                &self.params,
                self.gate,
                reason,
                &mut events,
            );
        }
        if lost && t.stop.is_some() {
            t.turned = true;
            let first = t
                .stop
                .as_mut()
                .is_some_and(|stop| !std::mem::replace(&mut stop.losing, true));
            if first {
                self.statistics.runaway_losses = self.statistics.runaway_losses.saturating_add(1);
                if t.active.is_some() || t.ridge_active.is_some() {
                    events.push(active_event(
                        t,
                        &sample,
                        EventKind::Start,
                        Reason::Runaway,
                        &self.params,
                    ));
                    t.phase = Phase::Estimating;
                }
            }
            if !continues {
                t.stop = None;
            } else if let Some(stop) = &mut t.stop {
                stop.lost = true;
            }
        } else if lost
            && guarded_start
            && self.gate == Gate::Turn
            && matches!(previous_phase, Phase::Tracking | Phase::Blending)
            && self.calibrated
        {
            // Evaluate the same selection as a turned loss without changing
            // the old Still branch unless its starting offset needs repair.
            let mut probe = t.clone();
            let mut selected = Vec::new();
            connect_runaway(
                &mut probe,
                &sample,
                &refs,
                frame.as_ref(),
                &self.params,
                self.gate,
                EventKind::Start,
                &mut selected,
            );
            let fixing = probe.active.as_ref().is_some_and(|a| a.offset.fixing)
                || probe.ridge_active.as_ref().is_some_and(|a| a.offset.fixing);
            if fixing {
                for event in &mut selected {
                    if event.kind == EventKind::Start {
                        event.reason = Some(Reason::Guarded);
                    }
                }
                *t = probe;
                events.extend(selected);
            }
        }
        if lost || (status == 2 && t.stop.is_some()) {
            let was_runaway = t.stop.is_some();
            let mut active_available = t
                .active
                .as_ref()
                .is_some_and(|a| refs.contains_key(&a.reference));
            if (status == 4 || was_runaway)
                && let Some(active) = &t.ridge_active
            {
                active_available = frame.as_ref().is_some_and(|frame| {
                    frame.mask & active.model.mask == active.model.mask
                        && (t.mix.active.is_some() || active.model.in_range(frame, &self.params))
                        && t.mix.active.as_ref().is_none_or(|mixed| {
                            mixed
                                .joint
                                .as_ref()
                                .is_none_or(|(id, _)| refs.contains_key(id))
                        })
                });
                // Returning references only replace an active ridge with a
                // larger available subset, never with a different pair.
                if active_available
                    && let (Some(ridge), Some(frame)) = (&t.ridge, &frame)
                    && let Candidate::Available(next) = if t.mix.active.is_some() {
                        ridge
                            .mix_candidate(frame, &self.params)
                            .map_or(Candidate::Unavailable, Candidate::Available)
                    } else {
                        ridge.candidate(frame, self.gate == Gate::Turn, &self.params)
                    }
                    && (
                        (next.mask & !ridge::HIP_MASK).count_ones(),
                        next.mask & ridge::HIP_MASK != 0,
                    ) > (
                        (active.model.mask & !ridge::HIP_MASK).count_ones(),
                        active.model.mask & ridge::HIP_MASK != 0,
                    )
                {
                    if t.mix.active.is_some() {
                        connect_mix(
                            t,
                            &sample,
                            &refs,
                            frame,
                            next,
                            &self.params,
                            EventKind::Switch,
                            &mut events,
                        );
                    } else {
                        connect_ridge(
                            t,
                            &sample,
                            frame,
                            next,
                            &self.params,
                            EventKind::Switch,
                            &mut events,
                        );
                    }
                }
            }
            // A temporary joint fallback must not block a ready composite when
            // its HMD/subset becomes available again. Neither old selector flag
            // participates in this transition.
            if t.mix.enabled
                && t.mix.ready()
                && (t.turned || was_runaway)
                && t.mix.active.is_none()
                && t.active.is_some()
                && let Some(frame) = &frame
                && let Some(model) = t
                    .ridge
                    .as_ref()
                    .and_then(|r| r.mix_candidate(frame, &self.params))
                && connect_mix(
                    t,
                    &sample,
                    &refs,
                    frame,
                    model,
                    &self.params,
                    EventKind::Switch,
                    &mut events,
                )
            {
                active_available = true;
            }
            // Mode 2 revisits ridge candidates after every turned loss pose,
            // including while a still-available joint fallback is active.
            if (status == 4 || was_runaway)
                && self.method == Method::Ridge
                && (self.gate == Gate::Turn || was_runaway)
                && !(t.mix.enabled && t.mix.ready())
                && self.params.turn_ood == 2.0
                && (t.turned || was_runaway)
                && t.ridge_active.is_none()
                && t.active.is_some()
                && matches!(t.phase, Phase::Estimating | Phase::Runaway)
                && let (Some(ridge), Some(frame)) = (&t.ridge, &frame)
                && let Candidate::Available(next) =
                    ridge.candidate(frame, self.gate == Gate::Turn, &self.params)
                && return_to_ridge(t, &sample, &refs, frame, next, &self.params, &mut events)
            {
                active_available = true;
            }
            if !active_available || !matches!(t.phase, Phase::Estimating | Phase::Runaway) {
                let kind = match t.phase {
                    Phase::Holding => EventKind::Resume,
                    Phase::Estimating | Phase::Runaway => EventKind::Switch,
                    _ => EventKind::Start,
                };
                if self.calibrated {
                    if was_runaway {
                        connect_runaway(
                            t,
                            &sample,
                            &refs,
                            frame.as_ref(),
                            &self.params,
                            self.gate,
                            kind,
                            &mut events,
                        );
                    } else if status == 4
                        && (self.method == Method::Ridge || self.gate == Gate::Turn)
                    {
                        connect_experimental(
                            t,
                            &sample,
                            &refs,
                            frame.as_ref(),
                            &self.params,
                            self.gate,
                            kind,
                            &mut events,
                        );
                    } else {
                        connect(t, &sample, &refs, &self.params, kind, &mut events);
                    }
                } else {
                    hold(t, &sample, Reason::NotReady, &mut events);
                }
            }
            // Without a model the stop returns to where the tracker was sent
            // before it ran away. A model lost midway already left the output
            // near the body, so hold there.
            let estimating = t.active.is_some() || t.ridge_active.is_some();
            if let Some(stop) = &mut t.stop {
                if estimating {
                    stop.back = None;
                } else if stop.back.is_none()
                    && self.params.runaway_back_s > 0.0
                    && let Some(last) = previous
                {
                    stop.back = Some(back_to(last, last, sample.at_us));
                }
            }
            if let (Some(a), Some(frame)) = (&mut t.ridge_active, &frame) {
                let prediction = if let Some(active) = &t.mix.active {
                    let mixed =
                        t.mix
                            .predict(active, &a.model, frame, &sample, &refs, &self.params);
                    mixed.map(|mut prediction| {
                        if blend_leg(&mut t.leg, leg_input, &sample, &mut prediction, a.at_us)
                            && let Some(previous) = previous
                        {
                            a.offset = Offset::new(
                                previous - prediction.position,
                                prediction.variance.sqrt(),
                                &self.params,
                            );
                            a.at_us = sample.at_us;
                            a.leg_offset = self.params.ood_mix != 2.0;
                        }
                        (
                            prediction.position,
                            Some(prediction.diagnostics),
                            Some(prediction.variance),
                        )
                    })
                } else {
                    a.model.predict(frame).map(|position| {
                        let measured = (variance_enabled && t.turned)
                            .then(|| {
                                let leverage = a.model.leverage(frame)?;
                                mix::Prediction::single(
                                    position,
                                    a.model
                                        .variance_at_leverage(frame, leverage, &self.params)?,
                                    leverage,
                                )
                            })
                            .flatten();
                        let Some(mut measured) = measured else {
                            return (position, None, None);
                        };
                        if self.params.ood_mix != 2.0
                            && blend_leg(&mut t.leg, leg_input, &sample, &mut measured, a.at_us)
                            && let Some(previous) = previous
                        {
                            a.offset = Offset::new(
                                previous - measured.position,
                                measured.variance.sqrt(),
                                &self.params,
                            );
                            a.at_us = sample.at_us;
                        }
                        (
                            measured.position,
                            Some(measured.diagnostics),
                            Some(measured.variance),
                        )
                    })
                };
                if let (Some((prediction, diagnostics, variance)), Some(reference)) =
                    (prediction, refs.get(&ReferenceId::Hmd))
                {
                    if let (Some(diagnostics), Some(variance)) = (diagnostics, variance) {
                        if lost {
                            t.mix.loss_diagnostics = Some(loss_diagnostics(diagnostics, variance));
                        }
                        // Add variance reporting to old fallbacks without
                        // changing the old mixture, offset, or torso cache.
                        if t.mix.active.is_some() || self.params.ood_mix != 2.0 {
                            sent_variance =
                                (variance.is_finite() && variance >= 0.0).then_some(variance);
                        }
                        if t.mix.active.is_some() || diagnostics.leg_sigma_m.is_some() {
                            t.mix.diagnostics = Some(diagnostics);
                        }
                    }
                    let mut ridge_params = self.params.clone();
                    ridge_params.offset_tau_s = if t.mix.active.is_some() && !a.leg_offset {
                        ridge_params.mix_offset_tau_s
                    } else {
                        ridge_params.ridge_offset_tau_s
                    };
                    position = prediction
                        + a.offset
                            .value(seconds(sample.at_us.saturating_sub(a.at_us)), &ridge_params);
                    if sample.at_us == a.at_us
                        && let Some(last) = previous
                    {
                        position = last;
                    }
                    (position, clamped) = bounded(
                        position,
                        Some(reference.position),
                        floor,
                        previous,
                        dt,
                        &self.params,
                    );
                    t.phase = Phase::Estimating;
                    state = u8::from(!self.report_tracked);
                } else {
                    position = previous.unwrap_or(sample.position);
                    state = if previous.is_some() { 1 } else { 2 };
                }
            } else if let Some(a) = &mut t.active {
                if let Some(reference) = refs.get(&a.reference) {
                    let rotation = sample.rotation.normalized().unwrap_or(Quat::IDENTITY);
                    let mut prediction = model::predict(a.theta, reference, rotation);
                    if variance_enabled
                        && t.turned
                        && let Some(joint) = &a.joint
                        && let Some(leverage) = joint.leverage(reference, rotation)
                        && let Some(variance) = joint.variance_at_leverage(leverage, &self.params)
                        && let Some(mut measured) =
                            mix::Prediction::single(prediction, variance, leverage)
                    {
                        if self.params.ood_mix != 2.0 {
                            if blend_leg(&mut t.leg, leg_input, &sample, &mut measured, a.at_us)
                                && let Some(previous) = previous
                            {
                                a.offset = Offset::new(
                                    previous - measured.position,
                                    measured.variance.sqrt(),
                                    &self.params,
                                );
                                a.at_us = sample.at_us;
                            }
                            sent_variance = Some(measured.variance);
                            if measured.diagnostics.leg_sigma_m.is_some() {
                                t.mix.diagnostics = Some(measured.diagnostics);
                            }
                        }
                        if lost {
                            t.mix.loss_diagnostics =
                                Some(loss_diagnostics(measured.diagnostics, measured.variance));
                        }
                        prediction = measured.position;
                    }
                    position = prediction
                        + a.offset
                            .value(seconds(sample.at_us.saturating_sub(a.at_us)), &self.params);
                    if sample.at_us == a.at_us
                        && let Some(last) = previous
                    {
                        position = last;
                    }
                    (position, clamped) = bounded(
                        position,
                        Some(reference.position),
                        floor,
                        previous,
                        dt,
                        &self.params,
                    );
                    t.phase = Phase::Estimating;
                    state = u8::from(!self.report_tracked);
                } else {
                    position = previous.unwrap_or(sample.position);
                    state = if previous.is_some() { 1 } else { 2 };
                }
            } else if let Some(back) = t.stop.as_ref().and_then(|stop| stop.back) {
                position = back.position
                    + back.offset.value(
                        seconds(sample.at_us.saturating_sub(back.at_us)),
                        &self.params,
                    );
                if sample.at_us == back.at_us
                    && let Some(last) = previous
                {
                    position = last;
                }
                (position, clamped) = bounded(
                    position,
                    refs.get(&ReferenceId::Hmd).map(|hmd| hmd.position),
                    floor,
                    previous,
                    dt,
                    &self.params,
                );
                state = u8::from(!self.report_tracked);
            } else {
                position = previous.unwrap_or(sample.position);
                state = if previous.is_some() { 1 } else { 2 };
            }
            velocity = Vec3::ZERO;
        } else if status == 2 && t.phase == Phase::Blending {
            if let Some(blend) = t.blend {
                let u = seconds(sample.at_us.saturating_sub(blend.at_us));
                if u >= blend.duration {
                    t.phase = Phase::Tracking;
                    t.blend = None;
                    t.active = None;
                    t.ridge_active = None;
                    events.push(event(
                        sample.dev,
                        sample.at_us,
                        EventKind::Tracked,
                        None,
                        None,
                        0.0,
                        None,
                    ));
                } else {
                    position = sample.position + blend.offset * (1.0 - u / blend.duration);
                    state = 0;
                    velocity = Vec3::ZERO;
                }
            }
        } else if status == 3 || restarting {
            position = previous.unwrap_or(sample.position);
            state = if previous.is_some() { 1 } else { 2 };
            velocity = Vec3::ZERO;
        } else if status != 2 {
            state = 2;
            velocity = Vec3::ZERO;
        }
        // A loss during the stop is reported like any other estimated loss.
        if status != 4 && t.stop.is_some() && (t.active.is_some() || t.ridge_active.is_some()) {
            t.phase = Phase::Runaway;
        }
        if !finite(position) || !finite(velocity) {
            self.statistics.nonfinite = self.statistics.nonfinite.saturating_add(1);
            hold(t, &sample, Reason::RefLost, &mut events);
            sent_variance = None;
            position = previous.unwrap_or(Vec3::ZERO);
            velocity = Vec3::ZERO;
            state = if previous.is_some() { 1 } else { 2 };
        }
        let held_variance = (variance_enabled
            && lost
            && state < 2
            && t.phase == Phase::Holding
            && !t.turned
            && t.stop.is_none()
            && (t.hold_reason == Some(Reason::Still) || self.params.ood_mix == 2.0))
            .then(|| t.mix.holding_variance(&sample, &refs))
            .flatten();
        if let Some(variance) = held_variance
            && t.hold_reason == Some(Reason::Still)
        {
            t.mix.loss_diagnostics = Some(super::LossDiagnostics {
                hold_weight: 1.0,
                leverage: None,
                sigma_m: Some(variance.sqrt()),
            });
        }
        if status == 2 && t.phase == Phase::Tracking {
            self.floor = Some(self.floor.map_or(position.y, |old| old.min(position.y)));
            if self.calibrated
                && refs.get(&ReferenceId::Hmd).is_some_and(|hmd| {
                    (sample.position - hmd.position).norm() <= self.params.ref_max_m
                })
            {
                t.near_position = Some(sample.position);
            }
        }
        if self.runaway && self.params.runaway_back_s > 0.0 && state < 2 {
            remember_sent(t, sample.at_us, position, &self.params);
        }
        if t.mix.diagnostics.is_none()
            && let Some(leg) = &mut t.leg
        {
            leg.pause();
        }
        if variance_enabled && state < 2 {
            t.mix.remember(
                &sample,
                position,
                refs.get(&ReferenceId::Hmd).map(|h| h.position),
                &self.params,
            );
        }
        let eligible = status == 2
            && t.phase == Phase::Tracking
            && self.calibrated
            && t.tracked_since.is_some_and(|start| {
                seconds(sample.at_us.saturating_sub(start)) >= self.params.settle_s
            });
        t.pending = Some(Pending {
            sample,
            previous,
            eligible,
            snapshot: previous_phase == Phase::Tracking && t.last_status == 2,
            referenceable: status == 2 && t.phase == Phase::Tracking && state == 0,
        });
        if self.params.torso_est == 1.0
            && mix_torso
            && variance_enabled
            && status == 4
            && state < 2
            && t.stop.is_none()
            && (self.params.ood_mix != 2.0 || t.mix.ready())
        {
            let variance = sent_variance.or(held_variance);
            t.estimated_torso = variance.map(|variance| ridge::EstimatedTorso {
                dev: sample.dev,
                at_us: sample.at_us,
                position,
                rotation: sample.rotation,
                variance,
            });
        }
        t.last_position = if state < 2 { Some(position) } else { previous };
        t.last_at = Some(sample.at_us);
        t.last_status = status;
        if clamped {
            self.statistics.clamped = self.statistics.clamped.saturating_add(1);
        }
        EstimateOutput {
            position,
            rotation: sample.rotation,
            velocity,
            state,
            phase: t.phase,
            events,
            clamped,
        }
    }

    /// Trains only the exact prepared sample; call after handing the pose to the
    /// bridge. Outliers and all fallback phases leave the fitted sums untouched.
    pub fn learn(&mut self, sample: TrackerSample, references: &[Reference]) -> Vec<Event> {
        self.learn_if(sample, references, true)
    }

    /// `learn`, with `teach` choosing whether the sample may train the models.
    /// A sample that may not is handled like one from an ineligible pose: it
    /// reaches no sum, score or input range and interrupts the current run.
    /// Runaway detection and part votes still observe it. Only the offline
    /// evaluation passes `false` (`motion eval --long`, `unseen=low`).
    pub fn learn_if(
        &mut self,
        sample: TrackerSample,
        references: &[Reference],
        teach: bool,
    ) -> Vec<Event> {
        let (mut refs, _) = available(references, sample.at_us, sample.dev, &self.params);
        let Some(pending) = self
            .trackers
            .get_mut(&sample.dev)
            .and_then(|tracker| tracker.pending.take())
        else {
            return Vec::new();
        };
        let learning_guard = self.params.learn_guard == 1.0;
        if pending.sample == sample && pending.referenceable {
            // Keep the legacy reference guard independent: passive learning
            // detection in joint mode must not affect a later ridge switch.
            let guard = self.learning_guards.entry(sample.dev).or_default();
            let was_excluded = sample.at_us < guard.excluded_until;
            let (jump, far) = guard.observe(&sample, refs.get(&ReferenceId::Hmd), &self.params);
            if jump || far {
                let started = learning_guard && !was_excluded;
                self.statistics.learning_guard.detect(jump, far, started);
                self.learning_guard_statistics
                    .entry(sample.dev)
                    .or_default()
                    .detect(jump, far, started);
            }
        }
        if pending.sample == sample && pending.referenceable && self.method == Method::Ridge {
            let guard = self.guards.entry(sample.dev).or_default();
            let (jump, far) = guard.observe(&sample, refs.get(&ReferenceId::Hmd), &self.params);
            self.statistics.reference_guard_jump = self
                .statistics
                .reference_guard_jump
                .saturating_add(u64::from(jump));
            self.statistics.reference_guard_hmd = self
                .statistics
                .reference_guard_hmd
                .saturating_add(u64::from(far));
            if jump || far {
                self.statistics.guarded_references =
                    self.statistics.guarded_references.saturating_add(1);
            }
        }
        self.drop_misplaced(&mut refs);
        if pending.sample == sample {
            self.watch_resume(&sample, pending.eligible, &refs);
            self.learn_parts(sample, &refs, pending.referenceable);
            self.watch_torso_distance(&sample, &refs);
        }
        let torso = self.known_torso();
        let leg_training = self.leg_baselines(sample.dev);
        let guarded_sample = self.learning_guarded(sample.dev, sample.at_us);
        let left_out = guarded_sample
            || self.torso_distance.excludes(sample.at_us)
            || self
                .resume_watches
                .get(&sample.dev)
                .is_some_and(|s| s.watch.excludes() || s.watch.settling());
        let Some(t) = self.trackers.get_mut(&sample.dev) else {
            return Vec::new();
        };
        if pending.sample != sample || !pending.eligible || !teach {
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            if let Some(ridge) = &mut t.ridge {
                ridge.interrupt();
                if self.params.loss_solve == 1.0
                    && pending.sample == sample
                    && base_status(sample.status) == 4
                    && let Some(mask) = t.ridge_available_mask
                {
                    let turn = self.gate == Gate::Turn;
                    ridge.solve_for_loss(mask, turn, sample.at_us, &self.params);
                }
            }
            return Vec::new();
        }
        let bucket = (seconds(sample.at_us) * self.params.sample_hz).floor() as u64;
        if left_out {
            // Consume the first otherwise-eligible pose in this bucket even
            // when excluded: a later pose in the same bucket is not a sample.
            if guarded_sample && t.sample_bucket != Some(bucket) && !refs.is_empty() {
                self.statistics.learning_guard.samples =
                    self.statistics.learning_guard.samples.saturating_add(1);
                let statistics = self
                    .learning_guard_statistics
                    .entry(sample.dev)
                    .or_default();
                statistics.samples = statistics.samples.saturating_add(1);
            }
            t.sample_bucket = Some(bucket);
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            if let Some(ridge) = &mut t.ridge {
                ridge.interrupt();
            }
            return Vec::new();
        }
        if t.sample_bucket == Some(bucket) {
            return Vec::new();
        }
        t.sample_bucket = Some(bucket);
        for (id, pair) in &mut t.pairs {
            if !refs.contains_key(id) {
                pair.interrupt();
            }
        }
        let mut events = Vec::new();
        let rules = self.learning_rule_statistics.entry(sample.dev).or_default();
        let mut normalized = sample;
        normalized.rotation = sample.rotation.normalized().unwrap_or(Quat::IDENTITY);
        for (&id, reference) in &refs {
            let pair = t.pairs.entry(id).or_insert_with(Pair::new);
            let observation = pair.observe(
                &normalized,
                reference,
                if pending.snapshot {
                    pending.previous
                } else {
                    None
                },
                &self.params,
            );
            rules.long_outliers = rules
                .long_outliers
                .saturating_add(u64::from(observation.reached_long_run()));
            if observation == Observation::Reset {
                events.push(event(
                    sample.dev,
                    sample.at_us,
                    EventKind::Reset,
                    Some(id),
                    None,
                    0.0,
                    Some(Reason::Outlier),
                ));
            }
        }
        if let Some(ridge) = &mut t.ridge {
            let ridge_refs = guarded(&refs, &self.guards, sample.at_us);
            let before = ridge.ignored_references();
            let frame = ridge.frame(&normalized, &ridge_refs, &self.params);
            self.statistics.ignored_ridge_references = self
                .statistics
                .ignored_ridge_references
                .saturating_add(ridge.ignored_references().saturating_sub(before));
            t.ridge_available_mask = frame.as_ref().map(|frame| frame.mask);
            if let Some(frame) = frame {
                let observation = ridge.observe(
                    &frame,
                    &normalized,
                    pending.previous.filter(|_| pending.snapshot),
                    &self.params,
                );
                rules.long_outliers = rules
                    .long_outliers
                    .saturating_add(u64::from(observation.reached_long_run()));
                if self.params.uses_loss_variance()
                    && self.gate == Gate::Turn
                    && observation.learned()
                    && let Some(hmd) = refs.get(&ReferenceId::Hmd)
                {
                    t.mix.learn(&normalized, hmd.position, &self.params);
                    if let Some((torso, baselines)) = leg_training
                        && let Some(torso) = ridge_refs.get(&ReferenceId::Tracker(torso))
                    {
                        t.leg.get_or_insert_with(Box::default).observe(
                            &normalized,
                            torso,
                            hmd.position.y,
                            baselines,
                            ridge.has_solve_budget(),
                        );
                    }
                }
                if self.params.torso_far == 1.0
                    && torso == Some(sample.dev)
                    && observation.learned()
                    && let Some(hmd) = refs.get(&ReferenceId::Hmd)
                {
                    self.torso_distance
                        .learn((sample.position - hmd.position).norm());
                }
                if observation == Observation::Reset {
                    t.ridge_active = None;
                    t.mix = mix::State::default();
                    // Until ridge is selected, even event output must match
                    // the unchanged joint estimator (LE-10(2)/(3)).
                    if t.ridge_ever_used {
                        events.push(event(
                            sample.dev,
                            sample.at_us,
                            EventKind::Reset,
                            Some(ReferenceId::Ridge),
                            None,
                            0.0,
                            Some(Reason::Outlier),
                        ));
                    }
                }
            } else {
                ridge.interrupt();
            }
            if let Some((accepted, error_m)) = ridge.take_prior_result()
                && let Some(part) = ridge.prior_status().part
            {
                if accepted && self.prior_choices.is_some() && self.selected_fit.is_none() {
                    Self::mark_prior_used(&mut self.used_prior_groups, 0);
                }
                if self.params.prior_early == 1.0 && !accepted {
                    rules.removed_priors = rules.removed_priors.saturating_add(1);
                }
                self.prior_events.push(PriorEvent {
                    at_us: sample.at_us,
                    dev: sample.dev,
                    part,
                    accepted,
                    error_m,
                });
            }
        }
        events
    }
    /// Offline helper. Runtime callers should use `prepare`, send, then `learn`.
    pub fn step(&mut self, sample: TrackerSample, references: &[Reference]) -> EstimateOutput {
        self.step_if(sample, references, true)
    }
    /// `step`, with the choice described at `learn_if`.
    pub fn step_if(
        &mut self,
        sample: TrackerSample,
        references: &[Reference],
        teach: bool,
    ) -> EstimateOutput {
        let mut output = self.prepare(sample, references);
        output
            .events
            .extend(self.learn_if(sample, references, teach));
        output
    }
}

fn prior_assignment(status: PartStatus, dev: u32) -> (Option<Part>, BTreeMap<ReferenceId, Part>) {
    let (Some(torso), Some(left), Some(right)) = (status.torso, status.left, status.right) else {
        return (None, BTreeMap::new());
    };
    let ids = BTreeMap::from([
        (ReferenceId::Tracker(torso), Part::Torso),
        (ReferenceId::Tracker(left), Part::Left),
        (ReferenceId::Tracker(right), Part::Right),
    ]);
    (ids.get(&ReferenceId::Tracker(dev)).copied(), ids)
}

fn available(
    references: &[Reference],
    at_us: u64,
    dev: u32,
    params: &Params,
) -> (BTreeMap<ReferenceId, Reference>, u64) {
    let mut latest = BTreeMap::new();
    for r in references {
        if r.id == ReferenceId::Tracker(dev) || r.id == ReferenceId::Ridge || r.at_us > at_us {
            continue;
        }
        if latest
            .get(&r.id)
            .is_none_or(|old: &Reference| old.at_us <= r.at_us)
        {
            latest.insert(r.id, *r);
        }
    }
    let mut invalid_references = 0u64;
    latest.retain(|_, r| {
        if !finite(r.position) || r.rotation.normalized().is_none() {
            invalid_references = invalid_references.saturating_add(1);
        }
        let good = r.valid
            && finite(r.position)
            && r.rotation.normalized().is_some()
            && !(r.id == ReferenceId::Hmd && r.worn == Some(false))
            && seconds(at_us.saturating_sub(r.at_us)) * 1000.0 <= params.ref_max_age_ms;
        if good {
            r.rotation = r.rotation.normalized().unwrap_or(Quat::IDENTITY);
        }
        good
    });
    (latest, invalid_references)
}
impl ReferenceGuard {
    fn observe(
        &mut self,
        sample: &TrackerSample,
        hmd: Option<&Reference>,
        params: &Params,
    ) -> (bool, bool) {
        let bucket = (seconds(sample.at_us) * params.sample_hz).floor() as u64;
        let far =
            hmd.is_some_and(|hmd| (sample.position - hmd.position).norm() > params.ref_guard_hmd_m);
        let jump = self.previous.is_some_and(|(old_bucket, at, position)| {
            bucket > old_bucket
                && sample.at_us >= at
                && sample.at_us - at <= 200_000
                && (sample.position - position).norm() > params.ref_guard_jump_m
        });
        if self
            .previous
            .is_none_or(|(old_bucket, at, _)| bucket > old_bucket && sample.at_us >= at)
        {
            self.previous = Some((bucket, sample.at_us, sample.position));
        }
        if far || jump {
            self.excluded_until = sample
                .at_us
                .saturating_add((params.ref_guard_s * 1_000_000.0) as u64);
        }
        (jump, far)
    }
}
fn guarded(
    references: &BTreeMap<ReferenceId, Reference>,
    guards: &BTreeMap<u32, ReferenceGuard>,
    at_us: u64,
) -> BTreeMap<ReferenceId, Reference> {
    references
        .iter()
        .filter(|(id, _)| match id {
            ReferenceId::Tracker(dev) => guards.get(dev).is_none_or(|g| at_us >= g.excluded_until),
            _ => true,
        })
        .map(|(&id, &reference)| (id, reference))
        .collect()
}
fn limited(v: Vec3, max: f64) -> Vec3 {
    let length = v.norm();
    if length > max && length > 0.0 {
        v * (max / length)
    } else {
        v
    }
}
/// Apply the floor, the reach of the reference and the speed limit, in this
/// order, and report whether any of them moved the position.
fn bounded(
    wanted: Vec3,
    reference: Option<Vec3>,
    floor: Option<f64>,
    last: Option<Vec3>,
    dt: f64,
    params: &Params,
) -> (Vec3, bool) {
    let mut position = wanted;
    if let Some(height) = floor {
        position.y = position.y.max(height - params.floor_margin_m);
    }
    if let Some(reference) = reference
        && (position - reference).norm() > params.ref_max_m
    {
        position = reference + limited(position - reference, params.ref_max_m);
    }
    if let Some(last) = last
        && (position - last).norm() > params.max_speed_m_s * dt
    {
        position = last + limited(position - last, params.max_speed_m_s * dt);
    }
    (position, position != wanted)
}
fn mm(value: f64) -> u64 {
    if value.is_finite() {
        (value.max(0.0) * 1000.0).round() as u64
    } else {
        0
    }
}
fn event(
    dev: u32,
    at_us: u64,
    kind: EventKind,
    reference: Option<ReferenceId>,
    score: Option<f64>,
    offset: f64,
    reason: Option<Reason>,
) -> Event {
    Event {
        at_us,
        dev,
        kind,
        reference,
        score_mm: score.map(mm),
        offset_mm: mm(offset),
        reason,
    }
}
/// Describe the model and the remaining offset in use, if any.
fn active_event(
    t: &Tracker,
    sample: &TrackerSample,
    kind: EventKind,
    reason: Reason,
    params: &Params,
) -> Event {
    let elapsed = |at_us: u64| seconds(sample.at_us.saturating_sub(at_us));
    let (reference, score, offset) = if let Some(a) = &t.ridge_active {
        let mut ridge_params = params.clone();
        ridge_params.offset_tau_s = if t.mix.active.is_some() && !a.leg_offset {
            ridge_params.mix_offset_tau_s
        } else {
            ridge_params.ridge_offset_tau_s
        };
        (
            Some(ReferenceId::Ridge),
            a.model.score,
            a.offset.value(elapsed(a.at_us), &ridge_params).norm(),
        )
    } else if let Some(a) = &t.active {
        (
            Some(a.reference),
            t.pairs.get(&a.reference).and_then(Pair::score),
            a.offset.value(elapsed(a.at_us), params).norm(),
        )
    } else {
        (None, None, 0.0)
    };
    event(
        sample.dev,
        sample.at_us,
        kind,
        reference,
        score,
        offset,
        Some(reason),
    )
}
fn reset(t: &mut Tracker, dev: u32, reason: Reason, at_us: u64) -> Event {
    t.pairs.clear();
    t.ridge = None;
    t.ridge_active = None;
    t.ridge_ever_used = false;
    t.ridge_available_mask = None;
    t.mix = mix::State::default();
    t.leg = None;
    t.loss_rotation = None;
    t.loss_turn_deg = None;
    t.turned = false;
    t.hold_reason = None;
    t.sample_bucket = None;
    t.tracked_since = None;
    t.active = None;
    t.blend = None;
    t.pending = None;
    t.history.clear();
    t.far_history.clear();
    t.runaway_since = None;
    t.stop = None;
    if reason != Reason::State3 {
        // These are places in the outgoing space, which state 3 leaves alone.
        t.near_position = None;
        t.sent.clear();
    }
    t.host_changed_at = None;
    t.restarting = false;
    t.phase = if t.last_status == 2 {
        Phase::Tracking
    } else {
        Phase::Holding
    };
    if reason == Reason::Reconnect {
        t.last_position = None;
        t.last_at = None;
        t.last_status = -1;
    }
    event(dev, at_us, EventKind::Reset, None, None, 0.0, Some(reason))
}
fn fallback(t: &Tracker, sample: TrackerSample, invalid: bool) -> EstimateOutput {
    EstimateOutput {
        position: t.last_position.unwrap_or(Vec3::ZERO),
        rotation: sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        velocity: Vec3::ZERO,
        state: if invalid || t.last_position.is_none() {
            2
        } else {
            1
        },
        phase: t.phase,
        events: Vec::new(),
        clamped: false,
    }
}
fn check_resume_model(
    models: Option<&mut ResumeModels>,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    ridge_refs: &BTreeMap<ReferenceId, Reference>,
    turn: bool,
    params: &Params,
) -> ModelCheck {
    let Some(models) = models else {
        return ModelCheck::NoModel;
    };
    check_resume_models(
        &models.pairs,
        models.ridge.as_mut(),
        sample,
        refs,
        ridge_refs,
        turn,
        params,
    )
}
fn check_resume_models(
    pairs: &BTreeMap<ReferenceId, Pair>,
    mut ridge: Option<&mut Ridge>,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    ridge_refs: &BTreeMap<ReferenceId, Reference>,
    turn: bool,
    params: &Params,
) -> ModelCheck {
    if let Some(ridge) = ridge.as_deref_mut()
        && let Some(frame) = ridge.frame(sample, ridge_refs, params)
        && let Some(model) = ridge.best(&frame, turn, params)
        && let Some(prediction) = model.predict(&frame)
    {
        return ModelCheck::Error {
            distance: (sample.position - prediction).norm(),
            sigma: model.sigma,
        };
    }
    if let Some((id, pair)) = best_ready_pair(pairs, refs, params) {
        let prediction = model::predict(
            pair.theta(),
            &refs[&id],
            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        );
        return ModelCheck::Error {
            distance: (sample.position - prediction).norm(),
            sigma: pair.sigma(),
        };
    }
    if ridge.is_some_and(|ridge| ridge.any_usable(turn, params))
        || pairs.values().any(|pair| pair.ready(params))
    {
        ModelCheck::Unknown
    } else {
        ModelCheck::NoModel
    }
}
fn best_pair<'a>(
    t: &'a Tracker,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> Option<(ReferenceId, &'a Pair)> {
    best_ready_pair(&t.pairs, refs, params)
}
fn best_ready_pair<'a>(
    pairs: &'a BTreeMap<ReferenceId, Pair>,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> Option<(ReferenceId, &'a Pair)> {
    pairs
        .iter()
        .filter(|(id, p)| refs.contains_key(id) && p.ready(params))
        .min_by(|(ida, a), (idb, b)| {
            a.score()
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.score().unwrap_or(f64::INFINITY))
                .then(ida.cmp(idb))
        })
        .map(|(&id, p)| (id, p))
}
fn choose<'a>(
    t: &'a Tracker,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> Option<(ReferenceId, &'a Pair)> {
    best_pair(t, refs, params).filter(|(_, p)| {
        p.score()
            .is_some_and(|s| p.hold_score().is_none_or(|hold| s < hold))
    })
}
fn hold(t: &mut Tracker, sample: &TrackerSample, reason: Reason, events: &mut Vec<Event>) {
    t.mix.active = None;
    t.mix.diagnostics = None;
    t.mix.loss_diagnostics = None;
    if t.phase != Phase::Holding {
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Hold,
            None,
            None,
            0.0,
            Some(reason),
        ));
    }
    t.phase = Phase::Holding;
    t.hold_reason = Some(reason);
    t.active = None;
    t.ridge_active = None;
    t.blend = None;
}
fn experimental_hold(
    t: &mut Tracker,
    sample: &TrackerSample,
    reason: Reason,
    events: &mut Vec<Event>,
) {
    if t.phase == Phase::Holding && t.hold_reason != Some(reason) {
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Hold,
            None,
            None,
            0.0,
            Some(reason),
        ));
    }
    hold(t, sample, reason, events);
}
fn loss_diagnostics(diagnostics: mix::MixDiagnostics, variance: f64) -> super::LossDiagnostics {
    super::LossDiagnostics {
        hold_weight: diagnostics.hold_weight,
        leverage: diagnostics
            .leverage
            .is_finite()
            .then_some(diagnostics.leverage),
        sigma_m: (variance.is_finite() && variance >= 0.0).then(|| variance.sqrt()),
    }
}

/// Rejoin at the pose after applying leg geometry when its use or branch
/// changes, including when the underlying predictor changes at this pose.
fn blend_leg(
    leg: &mut Option<Box<leg::State>>,
    input: Option<(leg::Torso, leg::Baselines)>,
    sample: &TrackerSample,
    prediction: &mut mix::Prediction,
    connected_at: u64,
) -> bool {
    let Some(leg) = leg else {
        return false;
    };
    if let Some(blend) = input.and_then(|(torso, baselines)| {
        leg.blend(
            sample,
            torso,
            baselines,
            prediction.position,
            prediction.variance,
        )
    }) {
        prediction.blend_leg(blend) || connected_at == sample.at_us
    } else {
        leg.pause()
    }
}

/// Stop the output at the last position like the reset of state 3 does, but
/// keep every fit. Its orientation is not a turn of the loss before it.
fn hold_restart(t: &mut Tracker, sample: &TrackerSample, events: &mut Vec<Event>) {
    experimental_hold(t, sample, Reason::State3, events);
    t.mix.anchor = None;
    t.loss_rotation = None;
    t.loss_turn_deg = None;
    t.turned = false;
    t.stop = None;
}
fn connect(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
    kind: EventKind,
    events: &mut Vec<Event>,
) {
    let selection = if kind == EventKind::Runaway {
        best_pair(t, refs, params)
    } else {
        choose(t, refs, params)
    }
    .map(|(id, p)| {
        (
            id,
            p.theta(),
            p.sigma(),
            p.score(),
            p.mixture().map(Box::new),
        )
    });
    if let Some((id, theta, sigma, score, joint)) = selection {
        let prediction = model::predict(
            theta,
            &refs[&id],
            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        );
        let initial = t.last_position.unwrap_or(sample.position) - prediction;
        t.active = Some(Frozen {
            reference: id,
            theta,
            joint,
            offset: Offset::new(initial, sigma, params),
            at_us: sample.at_us,
        });
        t.blend = None;
        t.phase = Phase::Estimating;
        events.push(event(
            sample.dev,
            sample.at_us,
            kind,
            Some(id),
            score,
            initial.norm(),
            None,
        ));
    } else {
        let reason = if t.active.is_some() {
            Reason::RefLost
        } else if t.pairs.values().any(|p| p.samples() > 0) {
            Reason::NoModel
        } else {
            Reason::NotReady
        };
        hold(t, sample, reason, events);
    }
}
#[allow(clippy::too_many_arguments)]
fn connect_mix(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: &Frame,
    model: ridge::Frozen,
    params: &Params,
    kind: EventKind,
    events: &mut Vec<Event>,
) -> bool {
    let active = mix::Active {
        joint: if (params.ood_mix == 1.0 && !t.mix.torso) || params.mix_joint == 1.0 {
            best_pair(t, refs, params).and_then(|(id, pair)| pair.mixture().map(|pair| (id, pair)))
        } else {
            None
        },
        anchor: t.mix.anchor,
    };
    let Some(prediction) = t.mix.predict(&active, &model, frame, sample, refs, params) else {
        return false;
    };
    let initial = t.last_position.unwrap_or(sample.position) - prediction.position;
    // Old range mixing used the ridge RMS for reconnection. Its newly
    // reported variance must not affect the old sent position.
    let sigma = if params.ood_mix == 1.0 {
        (model.sigma * model.sigma).sqrt()
    } else {
        prediction.variance.sqrt()
    };
    let offset = Offset::new(initial, sigma, params);
    let score = model.score;
    t.active = None;
    t.ridge_active = Some(FrozenRidge {
        model,
        offset,
        at_us: sample.at_us,
        leg_offset: false,
    });
    t.mix.active = Some(active);
    t.ridge_ever_used = true;
    t.blend = None;
    t.phase = Phase::Estimating;
    events.push(event(
        sample.dev,
        sample.at_us,
        kind,
        Some(ReferenceId::Ridge),
        score,
        initial.norm(),
        None,
    ));
    true
}
fn connect_ridge(
    t: &mut Tracker,
    sample: &TrackerSample,
    frame: &Frame,
    model: ridge::Frozen,
    params: &Params,
    kind: EventKind,
    events: &mut Vec<Event>,
) {
    let Some(prediction) = model.predict(frame) else {
        hold(t, sample, Reason::NoModel, events);
        return;
    };
    let initial = t.last_position.unwrap_or(sample.position) - prediction;
    let offset = Offset::new(initial, model.sigma, params);
    let score = model.score;
    t.active = None;
    t.ridge_active = Some(FrozenRidge {
        model,
        offset,
        at_us: sample.at_us,
        leg_offset: false,
    });
    t.ridge_ever_used = true;
    t.blend = None;
    t.phase = Phase::Estimating;
    events.push(event(
        sample.dev,
        sample.at_us,
        kind,
        Some(ReferenceId::Ridge),
        score,
        initial.norm(),
        None,
    ));
}
fn return_to_ridge(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: &Frame,
    model: ridge::Frozen,
    params: &Params,
    events: &mut Vec<Event>,
) -> bool {
    let selected = frame.selects_by_variance(params)
        || params.turn_select == 0.0
        || best_pair(t, refs, params).is_none_or(|(_, pair)| {
            model
                .score
                .zip(pair.score())
                .is_some_and(|(ridge, joint)| ridge < joint)
        });
    if selected {
        connect_ridge(t, sample, frame, model, params, EventKind::Switch, events);
    }
    selected
}
#[allow(clippy::too_many_arguments)]
fn connect_experimental(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    params: &Params,
    gate: Gate,
    kind: EventKind,
    events: &mut Vec<Event>,
) {
    let candidate = t
        .ridge
        .as_ref()
        .zip(frame)
        .map_or(Candidate::Unavailable, |(ridge, frame)| {
            ridge.candidate(frame, gate == Gate::Turn, params)
        });
    connect_candidate(
        t, sample, refs, frame, params, gate, kind, candidate, events,
    );
}
#[allow(clippy::too_many_arguments)]
fn connect_candidate(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    params: &Params,
    gate: Gate,
    kind: EventKind,
    candidate: Candidate,
    events: &mut Vec<Event>,
) {
    if gate == Gate::Turn
        && t.turned
        && t.mix.enabled
        && t.mix.ready()
        && let Some(frame) = frame
        && let Some(model) = t
            .ridge
            .as_ref()
            .and_then(|r| r.mix_candidate(frame, params))
        && connect_mix(t, sample, refs, frame, model, params, kind, events)
    {
        return;
    }
    t.mix.active = None;
    if gate == Gate::Turn && !t.turned {
        if !matches!(candidate, Candidate::Unavailable) || best_pair(t, refs, params).is_some() {
            experimental_hold(t, sample, Reason::Still, events);
        } else {
            connect(t, sample, refs, params, kind, events);
        }
        return;
    }
    let variance_selection = frame.is_some_and(|frame| frame.selects_by_variance(params));
    match candidate {
        Candidate::OutOfRange if gate == Gate::Turn => {
            if (params.turn_ood == 0.0 && !variance_selection)
                || best_pair(t, refs, params).is_none()
            {
                experimental_hold(t, sample, Reason::Ood, events);
                return;
            }
        }
        Candidate::Available(model) => {
            let beats_joint = best_pair(t, refs, params).is_none_or(|(_, pair)| {
                model
                    .score
                    .zip(pair.score())
                    .is_some_and(|(ridge, joint)| ridge < joint)
            });
            let beats_hold = model
                .score
                .zip(model.hold_score)
                .is_some_and(|(ridge, hold)| ridge < hold);
            let selected = match gate {
                Gate::Turn => variance_selection || params.turn_select == 0.0 || beats_joint,
                Gate::Score => beats_joint && beats_hold,
            };
            if selected && let Some(frame) = frame {
                connect_ridge(t, sample, frame, model, params, kind, events);
                if gate == Gate::Turn
                    && kind == EventKind::Resume
                    && params.resume_fix == 1.0
                    && let Some(active) = &mut t.ridge_active
                {
                    active.offset.fixing = true;
                }
                return;
            }
        }
        _ => {}
    }
    let had_ridge = t.ridge_active.take().is_some();
    if gate == Gate::Score {
        connect(t, sample, refs, params, kind, events);
        return;
    }
    // Turn gating deliberately ignores the hold score after the first turn.
    let selection = best_pair(t, refs, params).map(|(id, pair)| {
        (
            id,
            pair.theta(),
            pair.sigma(),
            pair.score(),
            pair.mixture().map(Box::new),
        )
    });
    if let Some((id, theta, sigma, score, joint)) = selection {
        let prediction = model::predict(
            theta,
            &refs[&id],
            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        );
        let initial = t.last_position.unwrap_or(sample.position) - prediction;
        let mut offset = Offset::new(initial, sigma, params);
        if kind == EventKind::Resume && params.resume_fix == 1.0 {
            offset.fixing = true;
        }
        t.active = Some(Frozen {
            reference: id,
            theta,
            joint,
            offset,
            at_us: sample.at_us,
        });
        t.blend = None;
        t.phase = Phase::Estimating;
        events.push(event(
            sample.dev,
            sample.at_us,
            kind,
            Some(id),
            score,
            initial.norm(),
            None,
        ));
    } else {
        let reason = if had_ridge || t.active.is_some() {
            Reason::RefLost
        } else if t.pairs.values().any(|pair| pair.samples() > 0) {
            Reason::NoModel
        } else {
            Reason::NotReady
        };
        hold(t, sample, reason, events);
    }
}
fn begin_blend(t: &mut Tracker, sample: &TrackerSample, params: &Params, events: &mut Vec<Event>) {
    t.mix.active = None;
    t.mix.anchor = None;
    let delta = t.last_position.unwrap_or(sample.position) - sample.position;
    t.stop = None;
    interrupt_runaway(t);
    if params.runaway_return == 1.0 {
        // Detection restarts from this pose, which already belongs to it.
        t.far_history.push_back((sample.at_us, sample.position));
    }
    if delta.norm() < 0.01 {
        t.phase = Phase::Tracking;
        t.blend = None;
        t.active = None;
        t.ridge_active = None;
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Tracked,
            None,
            None,
            0.0,
            None,
        ));
    } else {
        t.phase = Phase::Blending;
        t.blend = Some(Blend {
            at_us: sample.at_us,
            duration: (delta.norm() / params.blend_speed_m_s)
                .clamp(params.blend_min_s, params.blend_max_s),
            offset: delta,
        });
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Recover,
            t.ridge_active
                .as_ref()
                .map(|_| ReferenceId::Ridge)
                .or_else(|| t.active.as_ref().map(|a| a.reference)),
            None,
            delta.norm(),
            None,
        ));
    }
}
// Invalid/untracked input breaks the detector's continuous conditions, while
// retaining the fit and the frozen model/offset of an existing loss.
fn interrupt_runaway(t: &mut Tracker) {
    t.runaway_since = None;
    if let Some(stop) = &mut t.stop {
        stop.agreed_since = None;
        stop.near_since = None;
    }
    t.history.clear();
    t.far_history.clear();
}
// Use turn selection for a stopped runaway regardless of the loss gate, but
// preserve the gate's ridge candidate eligibility (notably the score ceiling).
#[allow(clippy::too_many_arguments)]
fn connect_runaway(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    params: &Params,
    gate: Gate,
    kind: EventKind,
    events: &mut Vec<Event>,
) {
    let candidate = t
        .ridge
        .as_ref()
        .zip(frame)
        .map_or(Candidate::Unavailable, |(ridge, frame)| {
            ridge.candidate(frame, gate == Gate::Turn, params)
        });
    t.turned = true;
    connect_candidate(
        t,
        sample,
        refs,
        frame,
        params,
        Gate::Turn,
        kind,
        candidate,
        events,
    );
}

/// Start a stop at this pose, whose own position is never sent.
#[allow(clippy::too_many_arguments)]
fn enter_runaway(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    params: &Params,
    gate: Gate,
    reason: Reason,
    events: &mut Vec<Event>,
) {
    if t.mix.enabled {
        t.mix.runaway_anchor(sample.at_us, params);
    }
    let mut stop = Stop::new(reason, sample.at_us);
    let first = events.len();
    connect_runaway(
        t,
        sample,
        refs,
        frame,
        params,
        gate,
        EventKind::Runaway,
        events,
    );
    if !events[first..].iter().any(|e| e.kind == EventKind::Runaway) {
        events.insert(
            first,
            event(
                sample.dev,
                sample.at_us,
                EventKind::Runaway,
                None,
                None,
                0.0,
                Some(reason),
            ),
        );
    } else {
        for event in &mut events[first..] {
            if event.kind == EventKind::Runaway {
                event.reason = Some(reason);
            }
        }
    }
    if t.active.is_none()
        && t.ridge_active.is_none()
        && params.runaway_back_s > 0.0
        && let Some(last) = t.last_position
    {
        let window = (params.runaway_back_s * 1_000_000.0) as u64;
        let position = t
            .sent
            .iter()
            .find(|(at, _)| sample.at_us.saturating_sub(*at) <= window)
            .map_or(last, |(_, position)| *position);
        stop.back = Some(back_to(position, last, sample.at_us));
    }
    t.stop = Some(stop);
}

/// Repair from the last sent position at `fix_speed_m_s`, however small.
fn back_to(position: Vec3, last: Vec3, at_us: u64) -> Back {
    Back {
        position,
        offset: Offset {
            initial: last - position,
            fixing: true,
        },
        at_us,
    }
}

fn remember_sent(t: &mut Tracker, at_us: u64, position: Vec3, params: &Params) {
    let window = (params.runaway_back_s * 1_000_000.0) as u64;
    while t
        .sent
        .front()
        .is_some_and(|(at, _)| at_us.saturating_sub(*at) > window)
    {
        t.sent.pop_front();
    }
    if t.sent
        .back()
        .is_none_or(|(at, _)| *at / 100_000 < at_us / 100_000)
    {
        t.sent.push_back((at_us, position));
    }
}

/// Whether the tracker itself left the reach of the body: beyond the distance
/// a worn tracker can have, and away from where it was. HMD motion alone never
/// satisfies the second part.
fn far_from_body(
    t: &Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> bool {
    let near = t
        .near_position
        .filter(|_| params.runaway_return == 1.0)
        .into_iter();
    params.runaway_rule != 2.0
        && refs
            .get(&ReferenceId::Hmd)
            .is_some_and(|hmd| (sample.position - hmd.position).norm() > params.ref_guard_hmd_m)
        && t.far_history
            .iter()
            .map(|(_, position)| *position)
            .chain(near)
            .any(|position| (sample.position - position).norm() > params.runaway_far_move_m)
}

/// Apply the far rule, then remember this tracked pose for the next ones.
fn observe_far(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> bool {
    let window = (params.runaway_far_window_s * 1_000_000.0) as u64;
    while t
        .far_history
        .front()
        .is_some_and(|(at, _)| sample.at_us.saturating_sub(*at) > window)
    {
        t.far_history.pop_front();
    }
    let far = far_from_body(t, sample, refs, params);
    // Store one pose per 10 Hz bucket, independently of model readiness and
    // residual history.
    if t.far_history
        .back()
        .is_none_or(|(at, _)| *at / 100_000 < sample.at_us / 100_000)
    {
        t.far_history.push_back((sample.at_us, sample.position));
    }
    far
}

fn runaway_detected(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    gate: Gate,
    params: &Params,
) -> Option<Reason> {
    if observe_far(t, sample, refs, params) {
        return Some(Reason::Far);
    }
    if params.runaway_rule == 1.0 {
        t.runaway_since = None;
        return None;
    }
    let ridge = t.ridge.as_ref().zip(frame).and_then(|(ridge, frame)| {
        match ridge.candidate(frame, gate == Gate::Turn, params) {
            Candidate::Available(model) => model
                .predict(frame)
                .zip(refs.get(&ReferenceId::Hmd))
                .map(|(prediction, hmd)| {
                    (
                        ReferenceId::Ridge,
                        model.mask,
                        prediction,
                        model.sigma,
                        *hmd,
                    )
                }),
            _ => None,
        }
    });
    let selection = ridge.or_else(|| {
        best_pair(t, refs, params).map(|(id, pair)| {
            let reference = refs[&id];
            (
                id,
                0,
                model::predict(
                    pair.theta(),
                    &reference,
                    sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
                ),
                pair.sigma(),
                reference,
            )
        })
    });
    let Some((id, mask, prediction, sigma, reference)) = selection else {
        t.runaway_since = None;
        t.history.clear();
        return None;
    };
    let residual = (sample.position - prediction).norm();
    let threshold = params.runaway_m.max(params.runaway_sigma * sigma);
    let earlier = t.history.iter().rev().find(|h| {
        h.reference == id && h.mask == mask && sample.at_us.saturating_sub(h.at_us) >= 500_000
    });
    // The residual also grows when the references move the model away from a
    // tracker which stays in place; only the tracker's own motion counts.
    let moved = params.runaway_resid_move_m == 0.0
        || t.far_history.iter().any(|(_, position)| {
            (sample.position - *position).norm() > params.runaway_resid_move_m
        });
    let condition = earlier.is_some_and(|old| {
        moved
            && residual > threshold
            && residual > old.residual
            && (reference.position - old.position).norm()
                / seconds(sample.at_us.saturating_sub(old.at_us))
                < params.runaway_ref_speed_m_s
    });
    // A change of reference/subset breaks the continuous residual condition.
    if t.history
        .back()
        .is_some_and(|old| old.reference != id || old.mask != mask)
    {
        t.runaway_since = None;
    }
    t.history.push_back(History {
        at_us: sample.at_us,
        reference: id,
        mask,
        position: reference.position,
        residual,
    });
    while t.history.len() > 1
        && t.history
            .get(1)
            .is_some_and(|h| sample.at_us.saturating_sub(h.at_us) >= 500_000)
    {
        t.history.pop_front();
    }
    if condition {
        let start = t.runaway_since.get_or_insert(sample.at_us);
        if seconds(sample.at_us.saturating_sub(*start)) >= params.runaway_hold_s {
            return Some(Reason::Residual);
        }
    } else {
        t.runaway_since = None;
    }
    None
}

fn runaway_ended(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    frame: Option<&Frame>,
    params: &Params,
) -> Option<Reason> {
    let continues = params.runaway_return == 1.0;
    let distance = refs
        .get(&ReferenceId::Hmd)
        .map(|hmd| (sample.position - hmd.position).norm());
    let last_position = t.last_position;
    let model = t
        .ridge_active
        .as_ref()
        .and_then(|a| {
            frame
                .and_then(|frame| a.model.predict(frame))
                .map(|p| (p, a.model.sigma))
        })
        .or_else(|| {
            t.active.as_ref().and_then(|a| {
                refs.get(&a.reference).map(|reference| {
                    (
                        model::predict(
                            a.theta,
                            reference,
                            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
                        ),
                        t.pairs.get(&a.reference).map_or(0.0, Pair::sigma),
                    )
                })
            })
        });
    let stop = t.stop.as_mut()?;
    if distance.is_some_and(|distance| distance > params.ref_guard_hmd_m) {
        stop.agreed_since = None;
        stop.near_since = None;
        if continues {
            stop.timeout_from = sample.at_us;
        }
        return None;
    }
    let estimating = model.is_some();
    let target = model.map_or_else(
        // Before LE-28 a stop without a model compared with the held position.
        || (!continues).then(|| (last_position.unwrap_or(sample.position), 0.0)),
        Some,
    );
    let agreed = target.is_some_and(|(prediction, sigma)| {
        (sample.position - prediction).norm()
            < params.runaway_m.max(params.runaway_sigma * sigma) * 0.5
    });
    if persisted(&mut stop.agreed_since, agreed, sample.at_us, params) {
        return Some(Reason::Agreed);
    }
    // Nothing disputes a position within reach of the body when no model is in
    // use, or when the camera has found the tracker again after a loss.
    let near = continues
        && (!estimating || stop.lost)
        && distance.is_some_and(|distance| distance <= params.ref_max_m);
    if persisted(&mut stop.near_since, near, sample.at_us, params) {
        return Some(Reason::Near);
    }
    (seconds(sample.at_us.saturating_sub(stop.timeout_from)) >= params.runaway_max_s)
        .then_some(Reason::Timeout)
}

fn persisted(since: &mut Option<u64>, condition: bool, at_us: u64, params: &Params) -> bool {
    if !condition {
        *since = None;
        return false;
    }
    let since = *since.get_or_insert(at_us);
    seconds(at_us.saturating_sub(since)) >= params.runaway_end_s
}
