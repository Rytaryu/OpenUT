//! Standing-pose fit checks. Kept out of the default estimator path.

use std::collections::{BTreeMap, VecDeque};

use super::{Params, Part, PartStatus, Reference, ReferenceId, TrackerSample, finite};
use crate::{Quat, Vec3};

#[cfg(test)]
#[path = "fit_tests.rs"]
mod tests;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// Aggregate standing-pose signature. No device identifiers or pose history.
#[derive(Clone, Debug, PartialEq)]
pub struct FitBaseline {
    pub height_m: f64,
    pub hmd_height_m: f64,
    pub up: Vec3,
    pub forward: Vec3,
    /// MAD of absolute height, tilt, yaw, and HMD-relative height, in that order.
    pub scatter: [f64; 4],
    pub samples: u64,
}

impl FitBaseline {
    pub fn valid(&self) -> bool {
        self.height_m.is_finite()
            && self.hmd_height_m.is_finite()
            && finite(self.up)
            && finite(self.forward)
            && (self.up.norm() - 1.0).abs() < 1e-6
            && (self.forward.norm() - 1.0).abs() < 1e-6
            && self.scatter.iter().all(|v| v.is_finite() && *v >= 0.0)
            && (1..=20).contains(&self.samples)
    }

    fn limits(&self, params: &Params) -> [f64; 4] {
        let base = [
            params.fit_height_m,
            params.fit_tilt_deg,
            params.fit_yaw_deg,
            params.fit_height_m,
        ];
        std::array::from_fn(|i| {
            if self.samples == 20 {
                base[i].max(4.0 * self.scatter[i]).min(2.0 * base[i])
            } else {
                base[i]
            }
        })
    }

    pub(super) fn matches(&self, next: &Self, part: Part, params: &Params) -> bool {
        let limits = self.limits(params);
        let absolute = (self.height_m - next.height_m).abs();
        let relative =
            ((self.hmd_height_m - self.height_m) - (next.hmd_height_m - next.height_m)).abs();
        let height_matches =
            absolute <= limits[0] + 1e-12 || (part == Part::Torso && relative <= limits[3] + 1e-12);
        height_matches
            && angle(self.up, next.up) <= limits[1] + 1e-10
            && yaw(self, next).abs() <= limits[2] + 1e-10
    }
}

/// The target and exactly the tracker references used by one saved subset.
#[derive(Clone, Debug, PartialEq)]
pub struct FitSignature {
    pub target: FitBaseline,
    pub references: Vec<(Part, FitBaseline)>,
    /// All available parts at this cohort boundary, for common-face yaw only.
    pub context: Vec<(Part, FitBaseline)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitEventKind {
    Created,
    Rebuilt,
    Refit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FitEvent {
    pub at_us: u64,
    pub part: Part,
    pub kind: FitEventKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FitStatus {
    pub created: u64,
    pub rebuilt: u64,
    pub refits: u64,
    pub matched: bool,
}

/// Coordinate-free counts for one save candidate. Pending values never reach
/// a snapshot; sealed values retain the preceding verified signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FitCohortCounts {
    /// Session-local identity, stable while anatomical labels are undecided.
    pub mask: u8,
    pub references: Vec<Part>,
    pub hip: bool,
    pub confirmed: u64,
    pub pending: u64,
    pub sealed: u64,
    /// The last qualified whole-part record closed by a target-side change.
    pub closed: u64,
}

#[derive(Clone, Debug, Default)]
struct One {
    samples: VecDeque<FitBaseline>,
    candidate: Vec<FitBaseline>,
    high: Vec<FitBaseline>,
    baseline: Option<FitBaseline>,
    matches: u64,
    status: FitStatus,
}

fn rotation_angle(a: Quat, b: Quat) -> f64 {
    let dot = a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z;
    2.0 * dot.abs().clamp(0.0, 1.0).acos().to_degrees()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n.is_multiple_of(2) {
        (values[n / 2 - 1] + values[n / 2]) * 0.5
    } else {
        values[n / 2]
    }
}

fn unit(v: Vec3) -> Vec3 {
    v * v.norm().recip()
}
fn angle(a: Vec3, b: Vec3) -> f64 {
    a.dot(b).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Rotate between unit up vectors before comparing horizontal forwards.
fn aligned(vector: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    let cross = from.cross(to);
    let dot = from.dot(to).clamp(-1.0, 1.0);
    if dot < -1.0 + 1e-10 {
        return vector * -1.0;
    }
    vector + cross.cross(vector) + cross.cross(cross.cross(vector)) * (1.0 / (1.0 + dot))
}

fn yaw(base: &FitBaseline, next: &FitBaseline) -> f64 {
    let forward = aligned(next.forward, next.up, base.up);
    // Component medians are stored unchanged after normalization and need
    // not be orthogonal. Project only for this angle around the aligned up.
    let before = base.forward - base.up * base.up.dot(base.forward);
    let forward = forward - base.up * base.up.dot(forward);
    base.up
        .dot(before.cross(forward))
        .atan2(before.dot(forward))
        .to_degrees()
}

fn turn(vector: Vec3, axis: Vec3, degrees: f64) -> Vec3 {
    let (s, c) = degrees.to_radians().sin_cos();
    vector * c + axis.cross(vector) * s + axis * (axis.dot(vector) * (1.0 - c))
}

/// Compare complete sets, correcting for the common turn of the head. A part
/// whose standing heights cannot be compared does not identify a stored fit.
pub(super) fn matching_fit_parts(
    before: &[FitBaseline; 3],
    now: &[FitBaseline; 3],
    params: &Params,
) -> [bool; 3] {
    let mut differences = std::array::from_fn::<_, 3, _>(|i| yaw(&before[i], &now[i]));
    differences.sort_by(f64::total_cmp);
    std::array::from_fn(|i| {
        if (before[i].hmd_height_m - now[i].hmd_height_m).abs() > 0.05 + 1e-12 {
            return false;
        }
        let mut adjusted = now[i].clone();
        adjusted.forward = turn(adjusted.forward, adjusted.up, -differences[1]);
        before[i].matches(&adjusted, [Part::Torso, Part::Left, Part::Right][i], params)
    })
}

fn aggregate(samples: &VecDeque<FitBaseline>) -> FitBaseline {
    let component = |f: fn(&FitBaseline) -> Vec3| {
        unit(Vec3::new(
            median(samples.iter().map(|s| f(s).x).collect()),
            median(samples.iter().map(|s| f(s).y).collect()),
            median(samples.iter().map(|s| f(s).z).collect()),
        ))
    };
    let up = component(|s| s.up);
    let mut baseline = FitBaseline {
        height_m: median(samples.iter().map(|s| s.height_m).collect()),
        hmd_height_m: median(samples.iter().map(|s| s.hmd_height_m).collect()),
        up,
        forward: component(|s| s.forward),
        scatter: [0.0; 4],
        samples: samples.len() as u64,
    };
    let relative_height_m = median(
        samples
            .iter()
            .map(|s| s.hmd_height_m - s.height_m)
            .collect(),
    );
    baseline.scatter = [
        median(
            samples
                .iter()
                .map(|s| (s.height_m - baseline.height_m).abs())
                .collect(),
        ),
        median(samples.iter().map(|s| angle(baseline.up, s.up)).collect()),
        median(samples.iter().map(|s| yaw(&baseline, s).abs()).collect()),
        median(
            samples
                .iter()
                .map(|s| ((s.hmd_height_m - s.height_m) - relative_height_m).abs())
                .collect(),
        ),
    ];
    baseline
}

fn push_candidate(
    samples: &mut Vec<FitBaseline>,
    sample: FitBaseline,
    part: Part,
    params: &Params,
) {
    if samples.iter().any(|previous| {
        (previous.hmd_height_m - sample.hmd_height_m).abs() > 0.05 + 1e-12
            || !previous.matches(&sample, part, params)
    }) {
        samples.clear();
    }
    samples.push(sample);
}

impl One {
    fn observe(
        &mut self,
        sample: FitBaseline,
        part: Part,
        params: &Params,
    ) -> Option<FitEventKind> {
        let Some(baseline) = &self.baseline else {
            push_candidate(&mut self.candidate, sample, part, params);
            if self.candidate.len() < params.fit_votes as usize {
                return None;
            }
            self.samples = self.candidate.drain(..).collect();
            while self.samples.len() > 20 {
                self.samples.pop_front();
            }
            self.baseline = Some(aggregate(&self.samples));
            self.matches = 0;
            self.status.created += 1;
            return Some(FitEventKind::Created);
        };
        let delta = sample.hmd_height_m - baseline.hmd_height_m;
        if delta > 0.05 + 1e-12 {
            push_candidate(&mut self.high, sample, part, params);
            if self.high.len() < 10 {
                return None;
            }
            self.samples = self.high.drain(..).collect();
            self.baseline = Some(aggregate(&self.samples));
            self.candidate.clear();
            self.matches = 0;
            self.status.matched = false;
            self.status.rebuilt += 1;
            return Some(FitEventKind::Rebuilt);
        }
        if delta < -0.05 - 1e-12 {
            return None;
        }
        self.high.clear();
        if baseline.matches(&sample, part, params) {
            self.candidate.clear();
            self.matches = self.matches.saturating_add(1);
            self.status.matched = self.matches >= params.fit_votes;
            self.samples.push_back(sample);
            while self.samples.len() > 20 {
                self.samples.pop_front();
            }
            self.baseline = Some(aggregate(&self.samples));
            return None;
        }
        self.matches = 0;
        self.status.matched = false;
        push_candidate(&mut self.candidate, sample, part, params);
        if self.candidate.len() < params.fit_votes as usize {
            return None;
        }
        self.samples = self.candidate.drain(..).collect();
        while self.samples.len() > 20 {
            self.samples.pop_front();
        }
        self.baseline = Some(aggregate(&self.samples));
        self.status.refits += 1;
        Some(FitEventKind::Refit)
    }
}

#[derive(Clone, Debug)]
struct PoseSet {
    at_us: u64,
    poses: [(Vec3, Quat); 4],
}

#[derive(Clone, Debug, Default)]
pub(super) struct FitWatch {
    parts: BTreeMap<Part, One>,
    history: VecDeque<PoseSet>,
    last_sample: Option<u64>,
    checked_at: Option<u64>,
    events: Vec<FitEvent>,
    current_matches: BTreeMap<Part, bool>,
}

impl FitWatch {
    pub(super) fn checked(&self, at_us: u64) -> bool {
        self.checked_at == Some(at_us)
    }
    pub(super) fn status(&self, part: Part) -> FitStatus {
        self.parts
            .get(&part)
            .map_or_else(FitStatus::default, |one| one.status)
    }
    pub(super) fn take_events(&mut self) -> Vec<FitEvent> {
        std::mem::take(&mut self.events)
    }
    pub(super) fn reset(&mut self, part: Part) {
        self.parts.remove(&part);
        self.current_matches.remove(&part);
        self.history.clear();
    }
    pub(super) fn signature(&self, target: Part, references: &[Part]) -> Option<FitSignature> {
        Some(FitSignature {
            target: self.parts.get(&target)?.baseline.clone()?,
            context: self
                .parts
                .iter()
                .filter_map(|(p, s)| Some((*p, s.baseline.clone()?)))
                .collect(),
            references: references
                .iter()
                .map(|part| Some((*part, self.parts.get(part)?.baseline.clone()?)))
                .collect::<Option<_>>()?,
        })
    }
    pub(super) fn baseline(&self, part: Part) -> Option<&FitBaseline> {
        self.parts.get(&part)?.baseline.as_ref()
    }
    pub(super) fn fit_set(&self) -> Option<[FitBaseline; 3]> {
        Some([
            self.parts.get(&Part::Torso)?.baseline.clone()?,
            self.parts.get(&Part::Left)?.baseline.clone()?,
            self.parts.get(&Part::Right)?.baseline.clone()?,
        ])
    }
    pub(super) fn mismatches(&self, old: &FitSignature, target: Part, params: &Params) -> bool {
        let differences: Option<Vec<_>> = [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .map(|part| {
                let before = &old.context.iter().find(|(p, _)| *p == part)?.1;
                let now = self.parts.get(&part)?.baseline.as_ref()?;
                Some(yaw(before, now))
            })
            .collect();
        let correction = differences.map(median);
        std::iter::once((target, &old.target))
            .chain(old.references.iter().map(|(p, b)| (*p, b)))
            .any(|(part, before)| {
                let Some(now) = self.parts.get(&part).and_then(|one| one.baseline.as_ref()) else {
                    return false;
                };
                if (before.hmd_height_m - now.hmd_height_m).abs() > 0.05 + 1e-12 {
                    return false;
                }
                let mut adjusted = now.clone();
                adjusted.forward = if let Some(correction) = correction {
                    turn(now.forward, now.up, -correction)
                } else {
                    aligned(before.forward, before.up, now.up)
                };
                !before.matches(&adjusted, part, params)
            })
    }
    pub(super) fn confirmed(&self, part: Part) -> bool {
        self.current_matches.get(&part) == Some(&true) && self.status(part).matched
    }
    pub(super) fn observe(
        &mut self,
        sample: TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        status: PartStatus,
        vote_matches: bool,
        params: &Params,
    ) -> Vec<(Part, FitEventKind)> {
        self.checked_at = None;
        let Some(input) = self.input(sample, refs, status) else {
            self.history.clear();
            return Vec::new();
        };
        if self.history.back().is_some_and(|p| p.at_us >= sample.at_us) {
            return Vec::new();
        }
        self.history.push_back(input.clone());
        while self
            .history
            .get(1)
            .is_some_and(|p| sample.at_us.saturating_sub(p.at_us) >= 1_000_000)
        {
            self.history.pop_front();
        }
        if !vote_matches
            || self
                .last_sample
                .is_some_and(|at| sample.at_us.saturating_sub(at) < (params.fit_gap_s * 1e6) as u64)
        {
            return Vec::new();
        }
        if !self
            .history
            .front()
            .is_some_and(|p| sample.at_us.saturating_sub(p.at_us) >= 1_000_000)
            || self.history.iter().any(|p| {
                p.poses.iter().zip(&input.poses).any(|((a, qa), (b, qb))| {
                    (*a - *b).norm() > 0.02 + 1e-12 || rotation_angle(*qa, *qb) > 3.0 + 1e-10
                })
            })
        {
            return Vec::new();
        }
        let midpoint = (input.poses[2].0 + input.poses[3].0) * 0.5;
        let direction = input.poses[1].0 - midpoint;
        if direction.norm() < 1e-12 || angle(unit(direction), UP) > params.fit_stand_deg + 1e-10 {
            return Vec::new();
        }
        self.last_sample = Some(sample.at_us);
        let hmd = input.poses[0];
        let forward = hmd.1.rotate(Vec3::new(0.0, 0.0, -1.0));
        let horizontal = Vec3::new(forward.x, 0.0, forward.z);
        if horizontal.norm() < 1e-9 {
            return Vec::new();
        }
        self.checked_at = Some(sample.at_us);
        let mut descriptors = BTreeMap::new();
        for (i, part) in [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .enumerate()
        {
            let (position, rotation) = input.poses[i + 1];
            descriptors.insert(
                part,
                FitBaseline {
                    height_m: position.y,
                    hmd_height_m: hmd.0.y,
                    up: rotation.conjugate().rotate(UP),
                    forward: rotation.conjugate().rotate(unit(horizontal)),
                    scatter: [0.0; 4],
                    samples: 5,
                },
            );
        }
        let common_yaw: Vec<_> = descriptors
            .iter()
            .filter_map(|(part, descriptor)| {
                Some(yaw(self.parts.get(part)?.baseline.as_ref()?, descriptor))
            })
            .collect();
        let compare_yaw = common_yaw.len() == 3;
        let correction = (!common_yaw.is_empty()).then(|| median(common_yaw));
        self.current_matches.clear();
        let mut changes = Vec::new();
        for (part, mut descriptor) in descriptors {
            if let Some(correction) = correction {
                descriptor.forward = turn(descriptor.forward, descriptor.up, -correction);
            }
            let one = self.parts.entry(part).or_default();
            // Without all three baselines, yaw is deliberately not tested.
            if !compare_yaw && let Some(base) = &one.baseline {
                descriptor.forward = aligned(base.forward, base.up, descriptor.up);
            }
            let matches = one.baseline.as_ref().is_some_and(|b| {
                (b.hmd_height_m - descriptor.hmd_height_m).abs() <= 0.05 + 1e-12
                    && b.matches(&descriptor, part, params)
            });
            self.current_matches.insert(part, matches);
            if let Some(kind) = one.observe(descriptor, part, params) {
                self.events.push(FitEvent {
                    at_us: sample.at_us,
                    part,
                    kind,
                });
                changes.push((part, kind));
            }
        }
        changes
    }

    fn input(
        &self,
        sample: TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        status: PartStatus,
    ) -> Option<PoseSet> {
        let hmd = refs.get(&ReferenceId::Hmd)?;
        let ids = [status.torso?, status.left?, status.right?];
        let mut poses = [(hmd.position, hmd.rotation.normalized()?); 4];
        for (i, id) in ids.into_iter().enumerate() {
            poses[i + 1] = if id == sample.dev {
                (sample.position, sample.rotation.normalized()?)
            } else {
                let reference = refs.get(&ReferenceId::Tracker(id))?;
                (reference.position, reference.rotation.normalized()?)
            };
        }
        poses.iter().all(|p| finite(p.0)).then_some(PoseSet {
            at_us: sample.at_us,
            poses,
        })
    }
}
