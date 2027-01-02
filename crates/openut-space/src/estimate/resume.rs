//! Coordinate-free diagnostics for tracked positions that disagree after a loss.
//! Neither the suspicion nor its confirmation substitutes an outgoing position.

use std::collections::{BTreeMap, VecDeque};

use super::{Params, Reference, ReferenceId, TrackerSample, base_status, seconds};
use crate::{Quat, Vec3};

const SECOND_US: u64 = 1_000_000;
const MAX_LOSS_US: u64 = 60 * SECOND_US;
const BEFORE_US: u64 = 10 * SECOND_US;
const SAMPLE_US: u64 = SECOND_US / 10;
const TURN_DEG: f64 = 10.0;
const STILL_M: f64 = 0.10;
const AGREED_M: f64 = 0.10;
const RECOVER_M: f64 = 0.20;
const JUMP_END_US: u64 = 5 * SECOND_US;
const CHECK_SAMPLES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeKind {
    Loss,
    Gap,
}

impl ResumeKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Loss => "loss",
            Self::Gap => "gap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeSide {
    Misplaced,
    WasWrong,
    Undecided,
    NoModel,
}

impl ResumeSide {
    pub fn name(self) -> &'static str {
        match self {
            Self::Misplaced => "misplaced",
            Self::WasWrong => "was_wrong",
            Self::Undecided => "undecided",
            Self::NoModel => "no_model",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeEnd {
    Agreed,
    Returned,
    Jumped,
    NoModel,
    Reconnect,
    Reset,
    Timeout,
    End,
}

impl ResumeEnd {
    pub fn name(self) -> &'static str {
        match self {
            Self::Agreed => "agreed",
            Self::Returned => "returned",
            Self::Jumped => "jumped",
            Self::NoModel => "no_model",
            Self::Reconnect => "reconnect",
            Self::Reset => "reset",
            Self::Timeout => "timeout",
            Self::End => "end",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumePart {
    Torso,
    Foot,
    Unknown,
}
impl ResumePart {
    pub(super) fn of(torso: Option<u32>, dev: u32) -> Self {
        match torso {
            Some(id) if id == dev => Self::Torso,
            Some(_) => Self::Foot,
            None => Self::Unknown,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Torso => "torso",
            Self::Foot => "foot",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WrongResume {
    pub at_us: u64,
    pub dev: u32,
    pub part: ResumePart,
    pub kind: ResumeKind,
    pub length_s: f64,
    pub jump_m: f64,
    pub turn_loss_deg: Option<f64>,
    pub turn_return_deg: f64,
    pub moved_m: f64,
    pub side: ResumeSide,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResumeReport {
    pub entry: WrongResume,
    pub before_m: Option<f64>,
    pub after_m: Option<f64>,
    pub limit_m: Option<f64>,
    pub suspect_s: f64,
    pub misplaced_s: f64,
    pub ended: ResumeEnd,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ModelCheck {
    NoModel,
    Unknown,
    Error { distance: f64, sigma: f64 },
}

/// Tracked input as it was available before the disruption. The report never
/// contains these poses. Scores are computed using the model at suspicion.
#[derive(Clone, Debug)]
pub(super) struct ModelSample {
    pub sample: TrackerSample,
    pub refs: BTreeMap<ReferenceId, Reference>,
    pub ridge_refs: BTreeMap<ReferenceId, Reference>,
}

#[derive(Clone, Debug)]
struct Before {
    at_us: u64,
    position: Vec3,
    rotation: Quat,
    others: Vec<(ReferenceId, Vec3)>,
}

impl Before {
    fn other_movement(&self, others: &[(ReferenceId, Vec3)]) -> Option<f64> {
        others
            .iter()
            .filter_map(|(id, p)| {
                let (_, saved) = self.others.iter().find(|(other, _)| other == id)?;
                let distance = (*p - *saved).norm();
                Some(if distance.is_finite() {
                    distance
                } else {
                    f64::INFINITY
                })
            })
            .reduce(f64::max)
    }
}

#[derive(Clone, Copy, Debug)]
struct Disruption {
    at_us: u64,
    kind: ResumeKind,
    loss_rotation: Option<Quat>,
    turn_loss_deg: Option<f64>,
    turn_return_deg: Option<f64>,
}

impl Disruption {
    fn new(at_us: u64, kind: ResumeKind) -> Self {
        Self {
            at_us,
            kind,
            loss_rotation: None,
            turn_loss_deg: None,
            turn_return_deg: None,
        }
    }
}

#[derive(Clone, Debug)]
struct Suspect {
    entry: WrongResume,
    started_us: u64,
    misplaced_us: Option<u64>,
    last_check: Option<u64>,
    before_m: Option<f64>,
    after: Vec<f64>,
    after_m: Option<f64>,
    limit_m: Option<f64>,
    saw_model: bool,
    agreed: usize,
    jumped_end_us: Option<u64>,
}

impl Suspect {
    fn new(entry: WrongResume, started_us: u64) -> Self {
        Self {
            entry,
            started_us,
            misplaced_us: None,
            last_check: None,
            before_m: None,
            after: Vec::new(),
            after_m: None,
            limit_m: None,
            saw_model: false,
            agreed: 0,
            jumped_end_us: None,
        }
    }

    fn finish(mut self, at_us: u64, ended: ResumeEnd) -> ResumeReport {
        if self.entry.side == ResumeSide::Undecided && !self.saw_model {
            self.entry.side = ResumeSide::NoModel;
        }
        let misplaced_us = self.misplaced_us.unwrap_or(at_us);
        ResumeReport {
            entry: self.entry,
            before_m: self.before_m,
            after_m: self.after_m,
            limit_m: self.limit_m,
            suspect_s: seconds(misplaced_us.saturating_sub(self.started_us)),
            misplaced_s: seconds(at_us.saturating_sub(misplaced_us)),
            ended,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ResumeWatch {
    before: Option<Before>,
    recent: VecDeque<ModelSample>,
    disruption: Option<Disruption>,
    tracked_since: Option<u64>,
    last_pose_at: Option<u64>,
    last_tracked: Option<(u64, Vec3)>,
    settled_at: Option<u64>,
    settled: bool,
    suspect: Option<Suspect>,
    completed: Option<ResumeReport>,
}

impl ResumeWatch {
    pub(super) fn excludes(&self) -> bool {
        self.suspect.is_some()
    }

    pub(super) fn settling(&self) -> bool {
        !self.settled
    }

    pub(super) fn interrupt(&mut self, at_us: u64) {
        let at = self.last_pose_at.unwrap_or(at_us);
        self.disrupt(at, ResumeKind::Gap);
    }

    pub(super) fn reconnect(&mut self, at_us: u64) {
        if self
            .suspect
            .as_ref()
            .is_some_and(|s| s.misplaced_us.is_some())
        {
            self.finish(at_us, ResumeEnd::Reconnect);
            let completed = self.take_completed();
            *self = Self {
                completed,
                ..Self::default()
            };
        } else {
            self.interrupt(at_us);
        }
    }

    fn disrupt(&mut self, at_us: u64, kind: ResumeKind) -> &mut Disruption {
        self.tracked_since = None;
        self.last_tracked = None;
        self.settled = false;
        if let Some(s) = &mut self.suspect {
            s.agreed = 0;
        }
        let d = self
            .disruption
            .get_or_insert_with(|| Disruption::new(at_us, kind));
        d.turn_return_deg = None;
        d
    }

    /// Tracks the beginning of a disruption and checks the first settled pose.
    /// The anchor is updated separately, only after model checking this pose.
    pub(super) fn observe(
        &mut self,
        sample: &TrackerSample,
        usable: bool,
        refs: &BTreeMap<ReferenceId, Reference>,
        part: ResumePart,
        params: &Params,
    ) -> Option<WrongResume> {
        let at_us = sample.at_us;
        if self.last_pose_at.is_some_and(|last| at_us < last) {
            return None;
        }
        let was_active = self.excludes();
        if let Some(s) = &self.suspect {
            let elapsed = at_us.saturating_sub(s.started_us);
            let reason = if seconds(elapsed) >= params.resume_hold_s {
                Some(ResumeEnd::Timeout)
            } else if !s.saw_model && elapsed >= MAX_LOSS_US {
                Some(ResumeEnd::NoModel)
            } else {
                None
            };
            if let Some(reason) = reason {
                self.finish(at_us, reason);
                if base_status(sample.status) != 2 {
                    // An ongoing loss started within the finished episode.
                    // Do not reuse its old anchor for another suspicion.
                    self.before = None;
                    self.recent.clear();
                }
            }
        }
        if let Some(last) = self.last_pose_at.replace(at_us)
            && at_us.saturating_sub(last) >= SECOND_US
        {
            self.disrupt(last, ResumeKind::Gap);
        }
        let rotation = sample.rotation.normalized();
        if base_status(sample.status) != 2 {
            let before = self.before.as_ref().map(|p| p.rotation);
            let kind = if base_status(sample.status) == 4 {
                ResumeKind::Loss
            } else {
                ResumeKind::Gap
            };
            let d = self.disrupt(at_us, kind);
            if kind == ResumeKind::Loss
                && let (Some(before), Some(rotation)) = (before, rotation)
            {
                d.loss_rotation = Some(rotation);
                d.turn_loss_deg = Some(d.turn_loss_deg.unwrap_or(0.0).max(turn(before, rotation)));
            }
            return None;
        }
        let rotation = rotation?;
        let is_new_run = self.tracked_since.is_none();
        let first = *self.tracked_since.get_or_insert(at_us);
        if is_new_run && let (Some(d), Some(before)) = (&mut self.disruption, &self.before) {
            d.turn_return_deg = Some(turn(d.loss_rotation.unwrap_or(before.rotation), rotation));
        }
        if !usable || seconds(at_us.saturating_sub(first)) < params.settle_s {
            return None;
        }
        let returned = !std::mem::replace(&mut self.settled, true);
        self.settled_at = Some(at_us);
        let previous = self.last_tracked.replace((at_us, sample.position));
        if !returned {
            if let Some(s) = &mut self.suspect
                && s.misplaced_us.is_none()
                && previous.is_some_and(|(t, p)| {
                    at_us.saturating_sub(t) <= SAMPLE_US && (sample.position - p).norm() > RECOVER_M
                })
            {
                s.jumped_end_us = Some(at_us.saturating_add(JUMP_END_US));
            }
            return None;
        }
        let d = self.disruption.take()?;
        let before = self.before.as_ref()?;
        let length_us = first.saturating_sub(d.at_us);
        let comparable =
            length_us <= MAX_LOSS_US && (d.kind == ResumeKind::Loss || length_us >= SECOND_US);
        let turn_return_deg = d
            .turn_return_deg
            .unwrap_or_else(|| turn(before.rotation, rotation));
        let turned = d.turn_loss_deg.unwrap_or(turn_return_deg) >= TURN_DEG - 1e-9;
        let others = peer_positions(refs);
        let moved = before.other_movement(&others);
        let jump = (sample.position - before.position).norm();
        if !comparable || turned || moved.is_none_or(|d| d >= STILL_M) || !jump.is_finite() {
            return None;
        }
        if was_active {
            if jump <= RECOVER_M {
                self.finish(at_us, ResumeEnd::Returned);
            }
            return None;
        }
        if jump <= params.resume_jump_m {
            return None;
        }
        let entry = WrongResume {
            at_us: d.at_us,
            dev: sample.dev,
            part,
            kind: d.kind,
            length_s: seconds(length_us),
            jump_m: jump,
            turn_loss_deg: d.turn_loss_deg,
            turn_return_deg,
            moved_m: moved?,
            side: ResumeSide::Undecided,
        };
        self.suspect = Some(Suspect::new(entry, at_us));
        Some(entry)
    }

    pub(super) fn take_before_samples(&mut self) -> VecDeque<ModelSample> {
        if let Some(before) = &self.before {
            self.trim_before(before.at_us);
        }
        std::mem::take(&mut self.recent)
    }

    fn trim_before(&mut self, at_us: u64) {
        while self
            .recent
            .front()
            .is_some_and(|p| at_us.saturating_sub(p.sample.at_us) > BEFORE_US)
        {
            self.recent.pop_front();
        }
    }

    pub(super) fn remember(
        &mut self,
        sample: TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        ridge_refs: impl FnOnce() -> BTreeMap<ReferenceId, Reference>,
    ) {
        if self.excludes() || !self.settled || self.settled_at != Some(sample.at_us) {
            return;
        }
        let Some(rotation) = sample.rotation.normalized() else {
            return;
        };
        self.before = Some(Before {
            at_us: sample.at_us,
            position: sample.position,
            rotation,
            others: peer_positions(refs),
        });
        self.trim_before(sample.at_us);
        if self
            .recent
            .back()
            .is_none_or(|p| p.sample.at_us / SAMPLE_US < sample.at_us / SAMPLE_US)
        {
            self.recent.push_back(ModelSample {
                sample,
                refs: refs.clone(),
                ridge_refs: ridge_refs(),
            });
        }
    }

    pub(super) fn set_before_model(&mut self, checks: impl Iterator<Item = ModelCheck>) {
        if let Some(s) = &mut self.suspect {
            let mut distances: Vec<_> = checks
                .filter_map(|check| {
                    s.saw_model |= check != ModelCheck::NoModel;
                    distance(check)
                })
                .collect();
            s.before_m = median(&mut distances);
        }
    }

    pub(super) fn needs_check(&mut self, at_us: u64) -> bool {
        let Some(s) = self
            .suspect
            .as_mut()
            .filter(|_| self.settled_at == Some(at_us) && self.settled)
        else {
            return false;
        };
        let bucket = at_us / SAMPLE_US;
        if s.last_check.is_some_and(|last| last >= bucket) {
            return false;
        }
        s.last_check = Some(bucket);
        true
    }

    /// Returns a coordinate-free application-log update only if the side
    /// changes. The episode report itself is emitted exactly once, on finish.
    pub(super) fn check(
        &mut self,
        at_us: u64,
        check: ModelCheck,
        params: &Params,
    ) -> Option<WrongResume> {
        let s = self.suspect.as_mut()?;
        let mut end = None;
        let mut update = None;
        match check {
            ModelCheck::NoModel => {
                s.agreed = 0;
            }
            ModelCheck::Unknown => {
                s.saw_model = true;
                s.agreed = 0;
            }
            ModelCheck::Error { distance, sigma } if distance.is_finite() && sigma.is_finite() => {
                s.saw_model = true;
                if s.after.len() < CHECK_SAMPLES {
                    s.after.push(distance);
                    if s.after.len() == CHECK_SAMPLES {
                        let limit = params.resume_side_m.max(3.0 * sigma);
                        s.after_m = median(&mut s.after);
                        s.limit_m = Some(limit);
                        if let (Some(before), Some(after)) = (s.before_m, s.after_m) {
                            if after >= limit && before < after / 2.0 {
                                s.misplaced_us = Some(at_us);
                                s.jumped_end_us = None;
                                s.entry.side = ResumeSide::Misplaced;
                                update = Some(s.entry);
                            } else if before >= limit && after < before / 2.0 {
                                s.entry.side = ResumeSide::WasWrong;
                                update = Some(s.entry);
                                end = Some(ResumeEnd::Agreed);
                            }
                        }
                    }
                }
                if distance <= AGREED_M.max(2.0 * sigma) {
                    s.agreed += 1;
                    if s.agreed >= CHECK_SAMPLES {
                        end = Some(ResumeEnd::Agreed);
                    }
                } else {
                    s.agreed = 0;
                }
            }
            ModelCheck::Error { .. } => s.agreed = 0,
        }
        if let Some(end) = end {
            self.finish(at_us, end);
        }
        update
    }

    pub(super) fn end_due_jump(&mut self, at_us: u64) {
        if self
            .suspect
            .as_ref()
            .and_then(|s| s.jumped_end_us)
            .is_some_and(|t| at_us >= t)
        {
            self.finish(at_us, ResumeEnd::Jumped);
        }
    }

    pub(super) fn finish(&mut self, at_us: u64, reason: ResumeEnd) {
        if let Some(s) = self.suspect.take() {
            self.completed = Some(s.finish(at_us, reason));
        }
    }

    pub(super) fn take_completed(&mut self) -> Option<ResumeReport> {
        self.completed.take()
    }
}

fn peer_positions(refs: &BTreeMap<ReferenceId, Reference>) -> Vec<(ReferenceId, Vec3)> {
    refs.values()
        .filter(|r| matches!(r.id, ReferenceId::Hmd | ReferenceId::Tracker(_)))
        .map(|r| (r.id, r.position))
        .collect()
}

fn turn(a: Quat, b: Quat) -> f64 {
    let dot = (a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z).abs();
    2.0 * dot.clamp(0.0, 1.0).acos().to_degrees()
}

fn distance(result: ModelCheck) -> Option<f64> {
    match result {
        ModelCheck::Error { distance, .. } if distance.is_finite() => Some(distance),
        _ => None,
    }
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
