//! Runtime adapter for the pure estimator; preparation and learning are separated.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use openut_bridge::{Pose as BridgePose, TrackingState};
use openut_space::estimate::{
    BinnedPrior, Estimator, Event, EventKind, FitBaseline, LearningGuardStatistics,
    LearningRuleStatistics, ModelSwapCounter, Params, PartEvent, PartEventKind, PartStatus, Phase,
    PriorArchive, PriorSnapshot, Reason, Reference, ReferenceId, ResumeSide, RoleRestart,
    TrackerSample, WrongResume,
};
use openut_space::{Quat, Vec3};

use crate::config::{EstimateReport, EstimateSettings};
use crate::motion_record::{DeviceClass, Hand, Vr};

const HISTORY: usize = 64;
const PENDING_UPDATES: usize = 128;

enum Update {
    Snapshot(Vr),
    Reset(u64),
}
impl Update {
    fn at_us(&self) -> u64 {
        match self {
            Self::Snapshot(vr) => vr.t,
            Self::Reset(at_us) => *at_us,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub starts: u64,
    pub holds: u64,
    pub runaways: u64,
    pub runaway_far: u64,
    pub runaway_residual: u64,
    pub runaway_return: u64,
    pub runaway_agreed: u64,
    pub runaway_near: u64,
    pub runaway_timeout: u64,
    /// Losses which began during a stop. They do not end it.
    pub runaway_loss: u64,
    pub guarded_starts: u64,
    pub recoveries: u64,
    pub resets: BTreeMap<&'static str, u64>,
    pub ready_pairs: u64,
    pub ready_ridge_trackers: u64,
    pub ridge_starts: u64,
    pub ridge_switches: u64,
    pub model_swaps: u64,
    pub still_holds: u64,
    pub still_resumes: u64,
    pub ood_holds: u64,
    pub reference_guard_jump: u64,
    pub reference_guard_hmd: u64,
    pub ignored_ridge_references: u64,
    pub learning_guard: LearningGuardStatistics,
    pub learning_rules: LearningRuleStatistics,
    pub parts: Option<PartStatus>,
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "推定開始 {} 回、固定 {} 回、走り出し {} 回、復帰補間 {} 回、学習リセット {:?}、利用可能な組 {} 個 / リッジ準備完了 {} 台、リッジ回帰での推定開始 {} 回、組み合わせ変更 {} 回、静止による固定 {} 回、静止による固定からの推定開始 {} 回、学習範囲外による固定 {} 回、走り出しの検知（急な移動）{} 姿勢、走り出しの検知（HMD からの距離）{} 姿勢、学習から外す期間の開始 {} 回、学習から外した見本 {} 件、参照の枠の超過 {} 件",
            self.starts,
            self.holds,
            self.runaways,
            self.recoveries,
            self.resets,
            self.ready_pairs,
            self.ready_ridge_trackers,
            self.ridge_starts,
            self.ridge_switches,
            self.still_holds,
            self.still_resumes,
            self.ood_holds,
            self.learning_guard.jump,
            self.learning_guard.hmd,
            self.learning_guard.starts,
            self.learning_guard.samples,
            self.ignored_ridge_references
        )?;
        write!(
            f,
            "、走り出しの止め（HMD からの距離）{} 回、走り出しの止め（残差）{} 回、走り出しの止め（戻った位置）{} 回、走り出しの止めの終わり（位置が戻った {} 回 / 近くに戻った {} 回 / 時間切れ {} 回）、走り出しの止めのあいだの喪失 {} 回、走り出しのあとの喪失で推定 {} 回、モデルの行き来 {} 回",
            self.runaway_far,
            self.runaway_residual,
            self.runaway_return,
            self.runaway_agreed,
            self.runaway_near,
            self.runaway_timeout,
            self.runaway_loss,
            self.guarded_starts,
            self.model_swaps,
        )?;
        write!(
            f,
            "、外れの継続 {} 回、使い始めてから外した過去の記録 {} 件、HMD が胴から離れていた時間 {:.1} 秒、誤った位置への復帰の疑い {} 回",
            self.learning_rules.long_outliers,
            self.learning_rules.removed_priors,
            self.learning_rules.torso_far_us as f64 / 1_000_000.0,
            self.learning_rules.wrong_resumes,
        )?;
        if let Some(parts) = self.parts {
            let state = if parts.torso.is_some() && parts.left.is_some() && parts.right.is_some() {
                "決定"
            } else if parts.torso.is_some() {
                "胴のみ"
            } else {
                "未決"
            };
            write!(
                f,
                "、部位 {}（胴の票 {}、左右の票 {}）",
                state, parts.torso_votes, parts.side_votes
            )?;
        }
        Ok(())
    }
}

/// Render only the public OpenUT number supplied by the pipeline's identity join.
pub(super) fn part_log(event: PartEvent, number: impl Fn(u32) -> Option<u64>) -> String {
    let name = |dev: Option<u32>| {
        dev.and_then(&number)
            .map_or_else(|| "-".to_owned(), |number| format!("#{number}"))
    };
    let action = match event.kind {
        PartEventKind::Decided => "決定",
        PartEventKind::Changed => "変更",
        PartEventKind::Reset => "やり直し",
    };
    format!(
        "部位: 胴={} 左足={} 右足={}（{}。票 {}）",
        name(event.status.torso),
        name(event.status.left),
        name(event.status.right),
        action,
        event.status.torso_votes
    )
}

/// The number is the same one as in the part line above.
pub(super) fn wrong_resume_log(resume: WrongResume, number: Option<u64>) -> String {
    let number = number.map_or_else(|| "-".to_owned(), |number| format!("#{number}"));
    let note = match resume.side {
        ResumeSide::Undecided => {
            "追跡が途切れる前と違う位置で復帰した疑いがあります。学習と、ほかのトラッカーの推定に使いません。"
        }
        ResumeSide::Misplaced => {
            "復帰したあとの位置がずれています。学習と、ほかのトラッカーの推定に使いません。"
        }
        ResumeSide::WasWrong => {
            "復帰する前の位置がずれていました。復帰した位置で学習を再開します。"
        }
        ResumeSide::NoModel => "復帰した位置を確認できるモデルがありません。",
    };
    format!(
        "位置の推定: トラッカー {number}: {note} 飛び={:.1} cm 途切れ={:.2} 秒 side={}",
        resume.jump_m * 100.0,
        resume.length_s,
        resume.side.name(),
    )
}

/// The number is the same one as in the part line above.
pub(super) fn role_restart_log(
    restart: RoleRestart,
    number: Option<u64>,
    repeated: bool,
) -> String {
    let number = number.map_or_else(|| "-".to_owned(), |number| format!("#{number}"));
    let start = if repeated {
        "開始の命令の送り直し"
    } else {
        "ホストへの切り替え"
    };
    format!(
        "位置の推定: トラッカー {number} が{start}から {:.1} 秒後に状態 3 になりました。学習を残します。",
        restart.since_us as f64 / 1_000_000.0
    )
}

pub(super) struct RuntimeEstimate {
    engine: Estimator,
    references: BTreeMap<ReferenceId, VecDeque<Reference>>,
    devices: BTreeMap<u32, ReferenceId>,
    updates: VecDeque<Update>,
    trackers: BTreeMap<u32, Phase>,
    pending: Option<(TrackerSample, Vec<Reference>, Phase)>,
    events: Vec<Event>,
    counts: Counts,
    swaps: ModelSwapCounter,
    still_holding: BTreeSet<u32>,
    report_parts: bool,
    #[cfg(test)]
    pub(super) learn_probe: Option<Box<dyn FnMut() + Send>>,
}

impl RuntimeEstimate {
    pub(super) fn new(settings: EstimateSettings) -> Self {
        Self::with_params(settings, Params::tracking_defaults())
    }

    pub(super) fn with_params(settings: EstimateSettings, params: Params) -> Self {
        let mut engine = Estimator::new(Params {
            turn_torso_deg: f64::from(settings.turn_torso_deg),
            turn_foot_deg: f64::from(settings.turn_foot_deg),
            turn_undecided_deg: f64::from(settings.turn_undecided_deg),
            ..params
        })
        // File settings have already passed the integer/range validation.
        // Retain safe defaults for an invalid programmatic settings value.
        .unwrap_or_default();
        engine.set_report_tracked(settings.report == EstimateReport::Tracked);
        engine.set_runaway(settings.runaway);
        engine.set_method(settings.method.into());
        engine.set_gate(settings.gate.into());
        Self {
            engine,
            references: BTreeMap::new(),
            devices: BTreeMap::new(),
            updates: VecDeque::new(),
            trackers: BTreeMap::new(),
            pending: None,
            events: Vec::new(),
            counts: Counts::default(),
            swaps: ModelSwapCounter::default(),
            still_holding: BTreeSet::new(),
            report_parts: settings.method == crate::config::EstimateMethod::Ridge,
            #[cfg(test)]
            learn_probe: None,
        }
    }

    fn events(&mut self, events: Vec<Event>) {
        for event in &events {
            self.swaps.observe(event);
            let count = match (event.kind, event.reason) {
                (EventKind::Runaway, Some(Reason::Far)) => Some(&mut self.counts.runaway_far),
                (EventKind::Runaway, Some(Reason::Residual)) => {
                    Some(&mut self.counts.runaway_residual)
                }
                (EventKind::Runaway, Some(Reason::Return)) => Some(&mut self.counts.runaway_return),
                (EventKind::Recover, Some(Reason::Agreed)) => Some(&mut self.counts.runaway_agreed),
                (EventKind::Recover, Some(Reason::Near)) => Some(&mut self.counts.runaway_near),
                (EventKind::Recover, Some(Reason::Timeout)) => {
                    Some(&mut self.counts.runaway_timeout)
                }
                (EventKind::Start, Some(Reason::Guarded)) => Some(&mut self.counts.guarded_starts),
                _ => None,
            };
            if let Some(count) = count {
                *count = count.saturating_add(1);
            }
            match event.kind {
                EventKind::Hold => {
                    if event.reason == Some(Reason::Still) {
                        self.counts.still_holds = self.counts.still_holds.saturating_add(1);
                        self.still_holding.insert(event.dev);
                    } else {
                        self.still_holding.remove(&event.dev);
                    }
                    if event.reason == Some(Reason::Ood) {
                        self.counts.ood_holds = self.counts.ood_holds.saturating_add(1);
                    }
                }
                EventKind::Start | EventKind::Resume | EventKind::Switch => {
                    if self.still_holding.remove(&event.dev) {
                        self.counts.still_resumes = self.counts.still_resumes.saturating_add(1);
                    }
                    if event.reference == Some(ReferenceId::Ridge) {
                        if event.kind == EventKind::Switch {
                            self.counts.ridge_switches =
                                self.counts.ridge_switches.saturating_add(1);
                        } else {
                            self.counts.ridge_starts = self.counts.ridge_starts.saturating_add(1);
                        }
                    }
                }
                EventKind::Reset | EventKind::Recover | EventKind::Tracked => {
                    self.still_holding.remove(&event.dev);
                }
                _ => {}
            }
            match event.kind {
                EventKind::Start => self.counts.starts = self.counts.starts.saturating_add(1),
                EventKind::Hold => self.counts.holds = self.counts.holds.saturating_add(1),
                // The same stop goes on after a loss: this is not another one.
                EventKind::Runaway if event.reason == Some(Reason::Continued) => {}
                EventKind::Runaway => self.counts.runaways = self.counts.runaways.saturating_add(1),
                EventKind::Recover => {
                    self.counts.recoveries = self.counts.recoveries.saturating_add(1)
                }
                EventKind::Reset => {
                    let reason = reason_name(event.reason.unwrap_or(Reason::NotReady));
                    let count = self.counts.resets.entry(reason).or_default();
                    *count = count.saturating_add(1);
                }
                _ => {}
            }
        }
        self.events.extend(events);
    }

    /// No setting reaches the evaluation values, so tests bring an estimator.
    #[cfg(test)]
    pub(super) fn replace_engine(&mut self, engine: Estimator) {
        self.engine = engine;
    }

    pub(super) fn calibrated(&mut self, available: bool, at_us: u64) {
        let events = self.engine.set_calibrated(available, at_us);
        self.events(events);
    }

    pub(super) fn seed_position(&mut self, dev: u32, [x, y, z]: [f32; 3], lost: bool) {
        self.engine
            .seed_position(dev, Vec3::new(f64::from(x), f64::from(y), f64::from(z)));
        if lost {
            // Preserve a pending loss across multiple UI choices before a pose.
            self.trackers.insert(dev, Phase::Holding);
        }
    }

    pub(super) fn lost(&self, dev: u32) -> bool {
        self.trackers.get(&dev).is_some_and(|phase| {
            matches!(phase, Phase::Estimating | Phase::Holding | Phase::Runaway)
        })
    }

    #[cfg(any(windows, test))]
    pub(super) fn estimating(&self, dev: u32) -> bool {
        matches!(
            self.trackers.get(&dev),
            Some(Phase::Estimating | Phase::Runaway)
        )
    }

    #[cfg(any(windows, test))]
    pub(super) fn runaway_active(&self, dev: u32) -> bool {
        self.engine.runaway_active(dev)
    }

    pub(super) fn reset_all(&mut self, reason: Reason, at_us: u64) {
        let events = self.engine.reset_all(reason, at_us);
        self.events(events);
        self.pending = None;
        self.trackers.clear();
        self.references.clear();
        self.devices.clear();
    }

    pub(super) fn reset_tracker(&mut self, dev: u32, at_us: u64) {
        let events = self.engine.reset_tracker(dev, Reason::Reconnect, at_us);
        self.events(events);
        self.clear_tracker_state(dev);
    }

    pub(super) fn disconnect_tracker(&mut self, dev: u32, at_us: u64) {
        let events = self.engine.disconnect_tracker(dev, at_us);
        self.events(events);
        self.clear_tracker_state(dev);
    }

    pub(super) fn host_changed(&mut self, dev: u32, at_us: u64) {
        self.engine.host_changed(dev, at_us);
    }

    pub(super) fn take_role_restarts(&mut self) -> Vec<RoleRestart> {
        self.engine.take_role_restarts()
    }

    fn clear_tracker_state(&mut self, dev: u32) {
        self.references.remove(&ReferenceId::Tracker(dev));
        self.trackers.remove(&dev);
        if self
            .pending
            .as_ref()
            .is_some_and(|(sample, _, _)| sample.dev == dev)
        {
            self.pending = None;
        }
    }

    pub(super) fn reference_snapshot(&mut self, vr: Vr) {
        self.queue_update(Update::Snapshot(vr));
    }

    pub(super) fn reference_reset(&mut self, at_us: u64) {
        self.queue_update(Update::Reset(at_us));
    }

    fn queue_update(&mut self, update: Update) {
        if self.updates.len() == PENDING_UPDATES {
            // Never wait on the client. Retain a pending reset before dropping a
            // redundant newest pose. Resets are rare and coalesce safely when
            // no snapshot exists between them.
            if let Some(index) = self
                .updates
                .iter()
                .rposition(|entry| matches!(entry, Update::Snapshot(_)))
            {
                self.updates.remove(index);
            } else {
                self.updates.pop_back();
            }
        }
        let index = self
            .updates
            .iter()
            .position(|old| old.at_us() > update.at_us())
            .unwrap_or(self.updates.len());
        self.updates.insert(index, update);
    }

    fn apply_updates(&mut self, at_us: u64) {
        while self
            .updates
            .front()
            .is_some_and(|update| update.at_us() <= at_us)
        {
            match self.updates.pop_front() {
                Some(Update::Snapshot(vr)) => self.apply_snapshot(vr),
                Some(Update::Reset(at)) => self.reset_all(Reason::SpaceChange, at),
                None => break,
            }
        }
    }

    fn apply_snapshot(&mut self, vr: Vr) {
        let devices: BTreeMap<_, _> = vr
            .dev
            .iter()
            .filter_map(|device| reference_id(device).map(|id| (device.i, id)))
            .collect();
        let lost: Vec<_> = self
            .devices
            .iter()
            .filter(|(i, id)| devices.get(i) != Some(id))
            .map(|(i, id)| (*id, vr.dev.iter().any(|device| device.i == *i)))
            .collect();
        for (id, changed) in lost {
            let events = if changed {
                self.engine.forget_reference(id, vr.t)
            } else {
                self.engine.disconnect_reference(id, vr.t)
            };
            self.events(events);
            self.references.remove(&id);
        }
        // Forget old role/index ownership before inserting the replacement
        // sample, so a left/right swap cannot erase the new valid snapshot.
        for device in vr.dev {
            let Some(id) = reference_id(&device) else {
                continue;
            };
            let position = device.p.map_or(Vec3::ZERO, |[x, y, z]| {
                Vec3::new(f64::from(x), f64::from(y), f64::from(z))
            });
            let rotation = device.q.map_or(Quat::IDENTITY, |[w, x, y, z]| {
                Quat::new(f64::from(w), f64::from(x), f64::from(y), f64::from(z))
            });
            if !device.on {
                // Connectivity is independent of pose validity: an invalid
                // frame immediately before disconnect must still discard fit.
                let events = self.engine.disconnect_reference(id, vr.t);
                self.events(events);
            }
            self.insert_reference(Reference {
                id,
                at_us: vr.t,
                position,
                rotation,
                valid: device.on
                    && device.ok
                    && device.r == 200
                    && device.p.is_some()
                    && device.q.is_some(),
                worn: device.worn,
            });
        }
        self.devices = devices;
    }

    fn insert_reference(&mut self, reference: Reference) {
        let history = self.references.entry(reference.id).or_default();
        // Client and main sources are each monotonic. Late client reads cannot
        // supersede newer values or make a future read available to an old pose.
        if history
            .back()
            .is_some_and(|old| reference.at_us < old.at_us)
        {
            return;
        }
        if history
            .back()
            .is_some_and(|old| reference.at_us == old.at_us)
        {
            history.pop_back();
        }
        history.push_back(reference);
        while history.len() > HISTORY {
            history.pop_front();
        }
    }

    pub(super) fn prepare(&mut self, at_us: u64, status: i8, pose: &mut BridgePose) {
        self.apply_updates(at_us);
        // Invalid reports retain the existing bridge placeholder but must not
        // teach that placeholder as if the camera had observed it.
        let status = if pose.state == TrackingState::Invalid {
            -1
        } else {
            status
        };
        let vector = |[x, y, z]: [f32; 3]| Vec3::new(f64::from(x), f64::from(y), f64::from(z));
        let [w, x, y, z] = pose.rotation;
        let sample = TrackerSample {
            dev: u32::from(pose.device),
            at_us,
            status,
            position: vector(pose.position),
            rotation: Quat::new(f64::from(w), f64::from(x), f64::from(y), f64::from(z)),
            velocity: vector(pose.velocity),
            state: pose.state as u8,
        };
        let references: Vec<_> = self
            .references
            .values()
            .filter_map(|history| history.iter().rev().find(|r| r.at_us <= at_us))
            .copied()
            .collect();
        let output = self.engine.prepare(sample, &references);
        // Normal tracking must retain every outgoing f32 bit, including -0.
        if output.phase != Phase::Tracking && matches!(status, 2..=4) {
            pose.position = [
                output.position.x as f32,
                output.position.y as f32,
                output.position.z as f32,
            ];
            pose.velocity = [
                output.velocity.x as f32,
                output.velocity.y as f32,
                output.velocity.z as f32,
            ];
            pose.state = match output.state {
                0 => TrackingState::Tracked,
                1 => TrackingState::RotationOnly,
                _ => TrackingState::Invalid,
            };
        }
        self.events(output.events);
        self.trackers.insert(sample.dev, output.phase);
        self.pending = Some((sample, references, output.phase));
    }

    #[cfg(any(windows, test))]
    pub(super) fn learn_for_device(&mut self, dev: u8) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(sample, _, _)| sample.dev == u32::from(dev))
        {
            self.learn_after_send();
        }
    }

    /// The runtime calls this only after its bridge send attempt has returned.
    pub(super) fn learn_after_send(&mut self) {
        let Some((sample, references, phase)) = self.pending.take() else {
            return;
        };
        #[cfg(test)]
        if let Some(probe) = &mut self.learn_probe {
            probe();
        }
        let events = self.engine.learn(sample, &references);
        self.events(events);
        if phase == Phase::Tracking && sample.state == 0 && sample.status == 2 {
            self.insert_reference(Reference {
                id: ReferenceId::Tracker(sample.dev),
                at_us: sample.at_us,
                position: sample.position,
                rotation: sample.rotation,
                valid: true,
                worn: None,
            });
        } else {
            // Retain timestamp history, but prevent an estimate from becoming a
            // reference even when a caller selected report="tracked".
            self.insert_reference(Reference {
                id: ReferenceId::Tracker(sample.dev),
                at_us: sample.at_us,
                position: sample.position,
                rotation: sample.rotation,
                valid: false,
                worn: None,
            });
        }
    }

    pub(super) fn take_events(&mut self) -> Vec<crate::motion_record::Est> {
        std::mem::take(&mut self.events)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub(super) fn take_part_events(&mut self) -> Vec<PartEvent> {
        self.engine.take_part_events()
    }

    pub(super) fn take_wrong_resumes(&mut self) -> Vec<WrongResume> {
        self.engine.take_resume_log_updates()
    }

    pub(super) fn set_prior(&mut self, prior: PriorSnapshot) {
        // The persistence boundary already validates the immutable startup data.
        // A rejected snapshot is equivalent to starting without a prior.
        let _ = self.engine.set_prior(prior);
    }

    pub(super) fn prior_snapshot(&self) -> PriorSnapshot {
        self.engine.prior_snapshot()
    }

    pub(super) fn set_prior_archive(&mut self, legacy: PriorSnapshot, archive: PriorArchive) {
        let _ = self.engine.set_prior_archive(legacy, archive);
    }

    pub(super) fn binned_prior_snapshot(&self) -> Vec<BinnedPrior> {
        self.engine.binned_prior_snapshot()
    }

    pub(super) fn used_prior_fits(&self) -> Vec<[FitBaseline; 3]> {
        self.engine.used_prior_fits()
    }

    pub(super) fn take_prior_logs(&mut self) -> Vec<String> {
        self.engine
            .take_prior_events()
            .into_iter()
            .map(|event| {
                let part = match event.part {
                    openut_space::estimate::Part::Torso => "胴",
                    openut_space::estimate::Part::Left => "左足",
                    openut_space::estimate::Part::Right => "右足",
                };
                let decision = if event.accepted {
                    "使います"
                } else {
                    "使いません"
                };
                format!(
                    "過去の推定の記録: {part}（誤差 {:.1} cm）。{decision}。",
                    event.error_m * 100.0
                )
            })
            .collect()
    }

    pub(super) fn take_part_events_for_replacement(&mut self, at_us: u64) -> Vec<PartEvent> {
        let mut events = self.take_part_events();
        let previous = self.engine.parts_status();
        if self.report_parts && previous != PartStatus::default() {
            // Replacing the adapter drops the classifier without changing the
            // legacy estimator events or motion-record format.
            events.push(PartEvent {
                at_us,
                kind: PartEventKind::Reset,
                status: PartStatus {
                    changes: previous.changes,
                    ..PartStatus::default()
                },
            });
        }
        events
    }

    pub(super) fn model_swaps(&self) -> u64 {
        self.swaps.total()
    }

    pub(super) fn counts(&self) -> Counts {
        let mut counts = self.counts.clone();
        counts.ready_pairs = self
            .trackers
            .keys()
            .flat_map(|&dev| self.references.keys().map(move |&id| (dev, id)))
            .filter(|&(dev, id)| {
                self.engine
                    .pair_status(dev, id)
                    .is_some_and(|pair| pair.ready)
            })
            .count() as u64;
        counts.ready_ridge_trackers = self
            .trackers
            .keys()
            .filter(|&&dev| {
                self.engine.ridge_status(dev).is_some_and(|ridge| {
                    self.engine
                        .diagnostics(dev)
                        .and_then(|status| status.ridge_available_mask)
                        .is_some_and(|mask| {
                            ridge
                                .subsets
                                .iter()
                                .any(|subset| subset.mask == mask && subset.ready)
                        })
                })
            })
            .count() as u64;
        counts.model_swaps = self.model_swaps();
        let statistics = self.engine.statistics();
        counts.reference_guard_jump = statistics.reference_guard_jump;
        counts.reference_guard_hmd = statistics.reference_guard_hmd;
        counts.ignored_ridge_references = statistics.ignored_ridge_references;
        counts.learning_guard = statistics.learning_guard;
        counts.learning_rules = self.engine.learning_rule_totals();
        // A stop holding without a model has no event when it loses tracking.
        counts.runaway_loss = statistics.runaway_losses;
        counts.parts = self.report_parts.then(|| self.engine.parts_status());
        counts
    }
}

fn reference_id(device: &crate::motion_record::VrDevice) -> Option<ReferenceId> {
    match (device.c, device.hand) {
        (DeviceClass::Hmd, _) => Some(ReferenceId::Hmd),
        (DeviceClass::Controller, Some(Hand::Left)) => Some(ReferenceId::Left),
        (DeviceClass::Controller, Some(Hand::Right)) => Some(ReferenceId::Right),
        (DeviceClass::Tracker, _) => Some(ReferenceId::Vr(device.i)),
        _ => None,
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Calibration => "calibration",
        Reason::SpaceChange => "space_change",
        Reason::Reconnect => "reconnect",
        Reason::State3 => "state3",
        Reason::Outlier => "outlier",
        Reason::RefLost => "ref_lost",
        Reason::NoModel => "no_model",
        Reason::NotReady => "not_ready",
        Reason::Still => "still",
        Reason::Ood => "ood",
        Reason::Far => "far",
        Reason::Residual => "residual",
        Reason::Agreed => "agreed",
        Reason::Timeout => "timeout",
        Reason::Runaway => "runaway",
        Reason::Guarded => "guarded",
        Reason::Return => "return",
        Reason::Continued => "continued",
        Reason::Near => "near",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_record::VrDevice;

    fn pose() -> BridgePose {
        BridgePose {
            device: 0,
            state: TrackingState::Tracked,
            age_us: 0,
            position: [0.2, 1.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
    }
    fn snapshot(t: u64, on: bool, ok: bool) -> Vr {
        Vr {
            t,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, on, ok, 200)
                    .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        }
    }
    fn trained() -> RuntimeEstimate {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter.calibrated(true, 0);
        for at_us in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(snapshot(at_us, true, true));
            adapter.prepare(at_us, 2, &mut pose());
            adapter.learn_after_send();
        }
        assert!(
            adapter
                .engine
                .pair_status(0, ReferenceId::Hmd)
                .unwrap()
                .samples
                > 0
        );
        adapter.take_events();
        adapter
    }

    #[test]
    fn learning_guard_counters_follow_post_send_learning_for_both_methods() {
        for method in [
            openut_space::estimate::Method::Joint,
            openut_space::estimate::Method::Ridge,
        ] {
            // A runaway stop does not learn from the pose, so the guard alone
            // is only seen without it.
            let mut adapter = RuntimeEstimate::new(EstimateSettings {
                runaway: false,
                ..EstimateSettings::default()
            });
            adapter.engine.set_method(method);
            adapter.calibrated(true, 0);
            for at_us in (0..=8_000_000).step_by(100_000) {
                let mut input = pose();
                if at_us == 2_000_000 {
                    input.position[0] += 3.0;
                }
                let tracked = input;
                adapter.reference_snapshot(snapshot(at_us, true, true));
                adapter.prepare(at_us, 2, &mut input);
                assert_eq!(input, tracked);
                if at_us == 2_000_000 {
                    assert_eq!(adapter.counts().learning_guard.hmd, 0);
                }
                adapter.learn_after_send();
            }
            let counts = adapter.counts();
            assert_eq!(
                counts.learning_guard,
                LearningGuardStatistics {
                    hmd: 1,
                    jump: 2,
                    starts: 1,
                    samples: 51,
                }
            );
            let line = counts.to_string();
            for expected in [
                "走り出しの検知（急な移動）2 姿勢",
                "走り出しの検知（HMD からの距離）1 姿勢",
                "学習から外す期間の開始 1 回",
                "学習から外した見本 51 件",
            ] {
                assert!(line.contains(expected), "{line}");
            }
        }
    }

    #[test]
    fn learning_rule_counts_reach_the_log_without_coordinates() {
        let counts = Counts {
            learning_rules: LearningRuleStatistics {
                long_outliers: 3,
                removed_priors: 1,
                torso_far_us: 12_340_000,
                wrong_resumes: 2,
            },
            ..Counts::default()
        };
        let line = counts.to_string();
        for expected in [
            "外れの継続 3 回",
            "使い始めてから外した過去の記録 1 件",
            "HMD が胴から離れていた時間 12.3 秒",
            "誤った位置への復帰の疑い 2 回",
        ] {
            assert!(line.contains(expected), "{line}");
        }

        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter.replace_engine(
            Estimator::new(openut_space::estimate::Params {
                resume_guard: 1.0,
                ..openut_space::estimate::Params::default()
            })
            .unwrap(),
        );
        adapter.calibrated(true, 0);
        for at_us in (0..=9_000_000).step_by(100_000) {
            adapter.reference_snapshot(snapshot(at_us, true, true));
            let mut input = pose();
            let lost = (3_000_000..5_000_000).contains(&at_us);
            if lost {
                input.state = TrackingState::RotationOnly;
            } else if at_us >= 5_000_000 {
                input.position[0] = 0.734_567;
            }
            adapter.prepare(at_us, if lost { 4 } else { 2 }, &mut input);
            adapter.learn_after_send();
        }
        let counts = adapter.counts();
        assert_eq!(counts.learning_rules.wrong_resumes, 1);
        assert!(counts.to_string().contains("誤った位置への復帰の疑い 1 回"));
        let resume = adapter.take_wrong_resumes().into_iter().next().unwrap();
        let line = wrong_resume_log(resume, Some(7));
        assert!(line.contains("トラッカー #7:"), "{line}");
        for text in [
            line,
            counts.to_string(),
            format!("{:?}", adapter.take_events()),
        ] {
            assert!(!text.contains("734567") && !text.contains("0.73"), "{text}");
        }
        assert!(adapter.take_wrong_resumes().is_empty());
    }

    #[test]
    fn disconnect_after_an_invalid_frame_discards_the_previous_fit() {
        let mut adapter = trained();
        adapter.reference_snapshot(snapshot(2_100_000, true, false));
        adapter.prepare(2_100_000, 2, &mut pose());
        adapter.learn_after_send();
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_some());
        adapter.reference_snapshot(snapshot(2_200_000, false, false));
        adapter.prepare(2_200_000, 2, &mut pose());
        adapter.learn_after_send();
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
        adapter.reference_snapshot(snapshot(2_300_000, true, true));
        adapter.prepare(2_300_000, 2, &mut pose());
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
        assert_eq!(
            adapter
                .take_events()
                .iter()
                .filter(|e| e.event == "reset" && e.reason.as_deref() == Some("ref_lost"))
                .count(),
            1
        );
    }

    #[test]
    fn future_disconnect_and_space_events_do_not_erase_a_past_captures_model() {
        for reset in [false, true] {
            let mut adapter = trained();
            if reset {
                adapter.reference_reset(2_200_000);
            } else {
                adapter.reference_snapshot(snapshot(2_200_000, false, false));
            }
            adapter.prepare(2_050_000, 2, &mut pose());
            assert!(
                adapter.engine.pair_status(0, ReferenceId::Hmd).is_some(),
                "future event cannot reset an older captured report"
            );
            assert!(adapter.take_events().iter().all(|e| e.event != "reset"));
            adapter.learn_after_send();
            adapter.prepare(2_200_000, 2, &mut pose());
            assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
            assert!(adapter.take_events().iter().any(|e| e.event == "reset"));
        }
    }
}

#[cfg(test)]
mod roster_tests {
    use super::*;
    use crate::motion_record::VrDevice;

    #[test]
    fn tracker_departure_keeps_dependent_ridge_learning_until_reconnect() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter
            .engine
            .set_method(openut_space::estimate::Method::Ridge);
        adapter.calibrated(true, 0);
        for t in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(Vr {
                t,
                dev: vec![
                    VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                        .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                ],
            });
            for device in [1, 0] {
                let mut pose = BridgePose {
                    device,
                    state: TrackingState::Tracked,
                    age_us: 0,
                    position: [if device == 0 { 0.2 } else { -0.2 }, 1.0, 0.0],
                    rotation: [1.0, 0.0, 0.0, 0.0],
                    velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                };
                adapter.prepare(t, 2, &mut pose);
                adapter.learn_after_send();
            }
        }
        let before = adapter.engine.ridge_status(0).unwrap();
        let bit = 1
            << before
                .slots
                .iter()
                .position(|id| *id == ReferenceId::Tracker(1))
                .unwrap();
        assert!(
            before
                .subsets
                .iter()
                .any(|subset| subset.mask & bit != 0 && subset.samples > 0)
        );
        assert!(adapter.engine.ridge_status(1).is_some());
        adapter.disconnect_tracker(1, 2_100_000);
        assert!(adapter.engine.ridge_status(1).is_none());
        assert_eq!(adapter.engine.ridge_status(0).unwrap(), before);
        assert!(!adapter.references.contains_key(&ReferenceId::Tracker(1)));
        adapter.reset_tracker(1, 2_200_000);
        let reconnected = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(reconnected.slots, before.slots);
        for (old, new) in before.subsets.iter().zip(&reconnected.subsets) {
            if old.mask & bit == 0 {
                assert_eq!(new, old);
            } else {
                assert_eq!(new.samples, 0);
            }
        }
    }

    #[test]
    fn disconnect_retains_ridge_learning_but_kind_change_resets_dependent_subsets() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        // Keep this roster regression on the pre-LE-17 reference/model path.
        adapter.engine = Estimator::new(openut_space::estimate::Params {
            ridge_refs: 1.0,
            ridge_hip: 0.0,
            ridge_mu: 0.001,
            turn_ood: 0.0,
            ..openut_space::estimate::Params::default()
        })
        .unwrap();
        adapter.engine.set_report_tracked(true);
        adapter
            .engine
            .set_method(openut_space::estimate::Method::Ridge);
        adapter.calibrated(true, 0);
        let snapshot = |t, left_class, right_on| Vr {
            t,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(1, left_class, Some(Hand::Left), true, true, 200)
                    .with_pose([-0.3, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(
                    2,
                    DeviceClass::Controller,
                    Some(Hand::Right),
                    right_on,
                    true,
                    200,
                )
                .with_pose([0.3, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        };
        let mut pose = BridgePose {
            device: 0,
            state: TrackingState::Tracked,
            age_us: 0,
            position: [0.2, 1.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        };
        for t in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(snapshot(t, DeviceClass::Controller, true));
            adapter.prepare(t, 2, &mut pose);
            adapter.learn_after_send();
        }
        let before = adapter.engine.ridge_status(0).unwrap();
        assert!(
            before
                .subsets
                .iter()
                .filter(|subset| usize::from(subset.mask) < 1 << before.slots.len())
                .all(|subset| subset.samples > 0)
        );
        adapter.reference_snapshot(snapshot(2_100_000, DeviceClass::Controller, false));
        adapter.prepare(2_100_000, 2, &mut pose);
        let disconnected = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(disconnected.subsets, before.subsets);
        assert_eq!(disconnected.slots, before.slots);
        assert!(adapter.engine.pair_status(0, ReferenceId::Right).is_none());

        adapter.reference_snapshot(snapshot(2_200_000, DeviceClass::Tracker, false));
        adapter.prepare(2_200_000, 2, &mut pose);
        let changed = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(&changed.slots[..before.slots.len()], before.slots);
        let left_bit = 1
            << before
                .slots
                .iter()
                .position(|id| *id == ReferenceId::Left)
                .unwrap();
        for (old, new) in before.subsets.iter().zip(&changed.subsets) {
            if old.mask & left_bit == 0 {
                assert_eq!(new, old);
            } else {
                assert_eq!(new.samples, 0);
                assert!(new.coefficients.is_empty());
            }
        }
    }

    #[test]
    fn role_changes_keep_the_new_snapshot_after_forgetting_old_owners() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        let controller = |i, hand, x| {
            VrDevice::new(i, DeviceClass::Controller, Some(hand), true, true, 200)
                .with_pose([x, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0])
        };
        adapter.reference_snapshot(Vr {
            t: 10,
            dev: vec![
                controller(1, Hand::Left, 0.1),
                controller(2, Hand::Right, 0.2),
            ],
        });
        adapter.apply_updates(10);
        adapter.reference_snapshot(Vr {
            t: 20,
            dev: vec![
                controller(1, Hand::Right, 0.3),
                controller(2, Hand::Left, 0.4),
            ],
        });
        adapter.apply_updates(20);
        assert_eq!(
            adapter.references[&ReferenceId::Left].back().unwrap().at_us,
            20
        );
        assert_eq!(
            adapter.references[&ReferenceId::Right]
                .back()
                .unwrap()
                .at_us,
            20
        );
        assert_eq!(
            adapter.references[&ReferenceId::Left]
                .back()
                .unwrap()
                .position
                .x,
            f64::from(0.4_f32)
        );
        assert_eq!(
            adapter.references[&ReferenceId::Right]
                .back()
                .unwrap()
                .position
                .x,
            f64::from(0.3_f32)
        );
    }
}

#[cfg(test)]
mod variant_tests {
    use super::*;
    use crate::config::{EstimateGate, EstimateMethod};
    use crate::motion_record::VrDevice;

    fn reference(t: u64) -> Vr {
        Vr {
            t,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        }
    }
    fn sample() -> BridgePose {
        BridgePose {
            device: 0,
            state: TrackingState::Tracked,
            age_us: 0,
            position: [0.2, 1.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
    }

    #[test]
    fn runtime_enables_only_the_six_loss_learning_rules() {
        let settings = EstimateSettings::default();
        let runtime = RuntimeEstimate::new(settings);
        let baseline = RuntimeEstimate::with_params(settings, Params::default());
        assert_eq!(
            *runtime.engine.params(),
            Params {
                outlier_keep: 1.0,
                loss_solve: 1.0,
                prior_early: 1.0,
                torso_far: 1.0,
                floor_self: 1.0,
                resume_guard: 1.0,
                ..baseline.engine.params().clone()
            }
        );
    }

    #[test]
    fn all_configured_method_and_gate_pairs_reach_the_pure_estimator() {
        for method in [EstimateMethod::Joint, EstimateMethod::Ridge] {
            for gate in [EstimateGate::Score, EstimateGate::Turn] {
                let mut runtime = RuntimeEstimate::new(EstimateSettings {
                    method,
                    gate,
                    ..EstimateSettings::default()
                });
                runtime.calibrated(true, 0);
                for tick in 0..1_200 {
                    let at = tick * 100_000;
                    runtime.reference_snapshot(reference(at));
                    runtime.prepare(at, 2, &mut sample());
                    runtime.learn_after_send();
                }
                assert!(runtime.counts().ready_pairs > 0);
                assert_eq!(
                    runtime.engine.ridge_status(0).is_some(),
                    method == EstimateMethod::Ridge
                );
                assert_eq!(
                    runtime.counts().ready_ridge_trackers,
                    u64::from(method == EstimateMethod::Ridge)
                );
                runtime.take_events();
                runtime.reference_snapshot(reference(120_000_000));
                runtime.prepare(120_000_000, 4, &mut sample());
                let events = runtime.take_events();
                assert_eq!(
                    events
                        .iter()
                        .any(|event| event.reason.as_deref() == Some("still")),
                    gate == EstimateGate::Turn
                );
                if gate == EstimateGate::Turn {
                    assert_eq!(runtime.counts().still_holds, 1);
                }
            }
        }
    }

    #[test]
    fn ridge_counters_follow_transitions_and_only_format_aggregate_values() {
        let mut runtime = RuntimeEstimate::new(EstimateSettings::default());
        let make = |kind, reason, reference| Event {
            at_us: 1,
            dev: 7,
            kind,
            reason,
            reference,
            score_mm: Some(123),
            offset_mm: 1_234_567,
        };
        runtime.events(vec![
            make(EventKind::Hold, Some(Reason::Still), None),
            make(EventKind::Resume, None, Some(ReferenceId::Ridge)),
            make(EventKind::Switch, None, Some(ReferenceId::Ridge)),
            make(EventKind::Hold, Some(Reason::Ood), Some(ReferenceId::Ridge)),
            make(EventKind::Resume, None, Some(ReferenceId::Ridge)),
        ]);
        let counts = runtime.counts();
        assert_eq!(counts.still_holds, 1);
        assert_eq!(counts.still_resumes, 1);
        assert_eq!(counts.ridge_starts, 2);
        assert_eq!(counts.ridge_switches, 1);
        assert_eq!(counts.ood_holds, 1);
        let line = counts.to_string();
        for expected in [
            "リッジ準備完了 0 台",
            "リッジ回帰での推定開始 2 回",
            "組み合わせ変更 1 回",
            "静止による固定 1 回",
            "静止による固定からの推定開始 1 回",
            "学習範囲外による固定 1 回",
            "走り出しの検知（急な移動）0 姿勢",
            "走り出しの検知（HMD からの距離）0 姿勢",
            "学習から外す期間の開始 0 回",
            "学習から外した見本 0 件",
            "参照の枠の超過 0 件",
        ] {
            assert!(line.contains(expected), "{line}");
        }
        assert!(!line.contains("1234567"));
        assert!(!line.contains("tracker:7"));
        assert!(!line.contains("position"));
        assert!(!line.contains("rotation"));
    }

    #[test]
    fn model_swaps_are_totalled_over_trackers_and_survive_their_disconnect() {
        let mut runtime = RuntimeEstimate::new(EstimateSettings::default());
        // Make both devices known to the estimator, so that a disconnect emits
        // the same reset event as in the running application.
        for (at_us, device) in [(1, 0), (2, 1)] {
            runtime.prepare(at_us, 2, &mut BridgePose { device, ..sample() });
        }
        let event = |dev, kind, reference| Event {
            at_us: 3,
            dev,
            kind,
            reason: None,
            reference,
            score_mm: None,
            offset_mm: 1_234_567,
        };
        let hmd = Some(ReferenceId::Hmd);
        let ridge = Some(ReferenceId::Ridge);
        runtime.events(vec![
            event(0, EventKind::Start, hmd),
            event(1, EventKind::Start, ridge),
            event(0, EventKind::Switch, ridge),
            event(1, EventKind::Switch, ridge),
            event(0, EventKind::Hold, None),
            event(0, EventKind::Resume, hmd),
            event(1, EventKind::Switch, hmd),
        ]);
        let before = runtime.counts();
        assert_eq!(before.model_swaps, 3);
        // The existing count includes both returns and subset changes.
        assert_eq!(before.ridge_switches, 2);
        assert_eq!(before.starts, 2);
        assert_eq!(before.holds, 1);
        let line = before.to_string();
        assert!(line.contains("、モデルの行き来 3 回"), "{line}");
        assert!(line.contains("組み合わせ変更 2 回"), "{line}");
        assert!(!line.contains("1234567"), "{line}");

        runtime.disconnect_tracker(0, 4);
        assert_eq!(runtime.counts().model_swaps, 3);
        // The same device starts its next loss from zero with another kind.
        runtime.events(vec![event(0, EventKind::Start, ridge)]);
        assert_eq!(runtime.counts().model_swaps, 3);
        runtime.events(vec![event(1, EventKind::Switch, ridge)]);
        assert_eq!(runtime.counts().model_swaps, 4);
    }

    #[test]
    fn runaway_event_counts_classify_without_logging_coordinates() {
        let mut runtime = RuntimeEstimate::new(EstimateSettings::default());
        let cases = [
            (EventKind::Runaway, Reason::Far),
            (EventKind::Runaway, Reason::Residual),
            (EventKind::Start, Reason::Runaway),
            (EventKind::Recover, Reason::Agreed),
            (EventKind::Recover, Reason::Timeout),
            (EventKind::Start, Reason::Guarded),
            (EventKind::Runaway, Reason::Return),
            (EventKind::Runaway, Reason::Continued),
            (EventKind::Recover, Reason::Near),
        ];
        for (kind, reason) in cases {
            runtime.events(vec![Event {
                at_us: 123_456_789,
                dev: 7,
                kind,
                reference: Some(ReferenceId::Ridge),
                score_mm: Some(234_567),
                offset_mm: 345_678,
                reason: Some(reason),
            }]);
        }
        let counts = runtime.counts();
        assert_eq!(counts.runaways, 3, "a continued stop is not another one");
        assert_eq!(counts.starts, 2);
        assert_eq!(counts.recoveries, 3);
        assert_eq!(
            [
                counts.runaway_far,
                counts.runaway_residual,
                counts.runaway_return,
                counts.runaway_agreed,
                counts.runaway_near,
                counts.runaway_timeout,
                counts.runaway_loss,
                counts.guarded_starts
            ],
            [1, 1, 1, 1, 1, 1, 0, 1]
        );
        let line = counts.to_string();
        for text in [
            "走り出しの止め（HMD からの距離）1 回",
            "走り出しの止め（残差）1 回",
            "走り出しの止め（戻った位置）1 回",
            "走り出しの止めの終わり（位置が戻った 1 回 / 近くに戻った 1 回 / 時間切れ 1 回）",
            "走り出しの止めのあいだの喪失 0 回",
            "走り出しのあとの喪失で推定 1 回",
        ] {
            assert!(line.contains(text), "{line}");
        }
        for private in [
            "123456789",
            "234567",
            "345678",
            "tracker:7",
            "position",
            "rotation",
        ] {
            assert!(!line.contains(private), "{line}");
        }
        let rows = runtime.take_events();
        assert_eq!(rows.len(), cases.len());
        for (row, (_, reason)) in rows.iter().zip(cases) {
            assert_eq!(row.reason.as_deref(), Some(reason_name(reason)));
        }
    }
}

#[cfg(test)]
mod part_reporting_tests {
    use super::*;
    use crate::config::EstimateMethod;
    use crate::motion_record::VrDevice;

    #[test]
    fn periodic_part_status_is_optional_and_preserves_the_joint_log_bytes() {
        let legacy = "推定開始 0 回、固定 0 回、走り出し 0 回、復帰補間 0 回、学習リセット {}、利用可能な組 0 個 / リッジ準備完了 0 台、リッジ回帰での推定開始 0 回、組み合わせ変更 0 回、静止による固定 0 回、静止による固定からの推定開始 0 回、学習範囲外による固定 0 回、走り出しの検知（急な移動）0 姿勢、走り出しの検知（HMD からの距離）0 姿勢、学習から外す期間の開始 0 回、学習から外した見本 0 件、参照の枠の超過 0 件、走り出しの止め（HMD からの距離）0 回、走り出しの止め（残差）0 回、走り出しの止め（戻った位置）0 回、走り出しの止めの終わり（位置が戻った 0 回 / 近くに戻った 0 回 / 時間切れ 0 回）、走り出しの止めのあいだの喪失 0 回、走り出しのあとの喪失で推定 0 回";
        // LE-24 appends one item and leaves every byte before it unchanged.
        let swaps = "、モデルの行き来 0 回";
        // LE-31 does the same with the learning rules.
        let swaps = &format!(
            "{swaps}、外れの継続 0 回、使い始めてから外した過去の記録 0 件、HMD が胴から離れていた時間 0.0 秒、誤った位置への復帰の疑い 0 回"
        );
        assert_eq!(Counts::default().to_string(), format!("{legacy}{swaps}"));
        let joint = RuntimeEstimate::new(EstimateSettings {
            method: EstimateMethod::Joint,
            gate: crate::config::EstimateGate::Score,
            ..EstimateSettings::default()
        });
        assert_eq!(joint.counts().parts, None);
        assert_eq!(joint.counts().to_string(), format!("{legacy}{swaps}"));
        let legacy = &format!("{legacy}{swaps}");
        for (torso, left, right, state) in [
            (None, None, None, "未決"),
            (Some(2), None, None, "胴のみ"),
            (Some(2), Some(1), Some(3), "決定"),
        ] {
            let counts = Counts {
                parts: Some(PartStatus {
                    torso,
                    left,
                    right,
                    torso_votes: 14,
                    side_votes: 12,
                    changes: 0,
                }),
                ..Counts::default()
            };
            assert_eq!(
                counts.to_string(),
                format!("{legacy}、部位 {state}（胴の票 14、左右の票 12）")
            );
        }
    }

    #[test]
    fn part_event_lines_use_joined_openut_numbers_and_no_internal_identifiers() {
        for (kind, action) in [
            (PartEventKind::Decided, "決定"),
            (PartEventKind::Changed, "変更"),
            (PartEventKind::Reset, "やり直し"),
        ] {
            let event = PartEvent {
                at_us: 1_234_567,
                kind,
                status: PartStatus {
                    torso: Some(100),
                    left: Some(101),
                    right: Some(102),
                    torso_votes: 14,
                    side_votes: 12,
                    changes: 1,
                },
            };
            let line = part_log(event, |dev| match dev {
                100 => Some(2),
                101 => Some(1),
                102 => Some(3),
                _ => None,
            });
            assert_eq!(
                line,
                format!("部位: 胴=#2 左足=#1 右足=#3（{action}。票 14）")
            );
            for private in ["100", "101", "102", "1234567", "position", "serial"] {
                assert!(!line.contains(private));
            }
            assert_eq!(
                part_log(event, |_| None),
                format!("部位: 胴=- 左足=- 右足=-（{action}。票 14）")
            );
        }
    }

    fn recognize(method: EstimateMethod) -> RuntimeEstimate {
        let mut runtime = RuntimeEstimate::new(EstimateSettings {
            method,
            ..EstimateSettings::default()
        });
        runtime.calibrated(true, 0);
        for tick in 0..=130 {
            let at_us = tick * 100_000;
            runtime.reference_snapshot(Vr {
                t: at_us,
                dev: vec![
                    VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                        .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                ],
            });
            for (device, position) in [
                (1, [0.0, 1.0, 0.0]),
                (2, [-0.2, 0.1, 0.0]),
                (3, [0.2, 0.1, 0.0]),
            ] {
                let before = runtime.counts().parts;
                let mut pose = BridgePose {
                    device,
                    state: TrackingState::Tracked,
                    age_us: 0,
                    position,
                    rotation: [1.0, 0.0, 0.0, 0.0],
                    velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                };
                let tracked = pose;
                runtime.prepare(at_us, 2, &mut pose);
                assert_eq!(pose, tracked);
                assert_eq!(runtime.counts().parts, before);
                runtime.learn_after_send();
            }
        }
        runtime
    }

    #[test]
    fn post_send_classification_is_separate_from_est_rows_and_survives_replacement() {
        let mut ridge = recognize(EstimateMethod::Ridge);
        let mut joint = recognize(EstimateMethod::Joint);
        let status = ridge.counts().parts.unwrap();
        assert_eq!(status.torso, Some(1));
        assert_eq!(status.left, Some(2));
        assert_eq!(status.right, Some(3));
        assert!(status.torso_votes >= 10);
        assert!(status.side_votes >= 10);
        assert_eq!(joint.counts().parts, None);
        // Parts never become motion-record events or alter tracked output rows.
        assert_eq!(ridge.take_events(), joint.take_events());
        assert!(joint.take_part_events().is_empty());
        let events = ridge.take_part_events_for_replacement(14_000_000);
        assert!(events.iter().any(|event| {
            event.kind == PartEventKind::Decided
                && event.status.torso == Some(1)
                && event.status.left == Some(2)
                && event.status.right == Some(3)
        }));
        assert_eq!(events.last().unwrap().kind, PartEventKind::Reset);
        assert_eq!(events.last().unwrap().status, PartStatus::default());
        assert!(ridge.take_events().is_empty());
        ridge.calibrated(false, 15_000_000);
        assert!(
            ridge
                .take_part_events()
                .iter()
                .any(|event| event.kind == PartEventKind::Reset)
        );
        assert_eq!(ridge.counts().parts, Some(PartStatus::default()));
    }
}

#[cfg(test)]
mod turn_settings_tests {
    use super::*;

    #[test]
    fn runtime_uses_startup_part_turn_values_until_it_is_rebuilt() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let path = directory.0.join("config.toml");
        std::fs::write(
            &path,
            "[estimate]\nturn_torso_deg=0\nturn_foot_deg=180\nturn_undecided_deg=7\n",
        )
        .unwrap();
        let (config, warning) = crate::config::RunConfig::read(Some(&path));
        assert_eq!(warning, None);
        let runtime = RuntimeEstimate::new(config.estimate);
        let angles = |runtime: &RuntimeEstimate| {
            let p = runtime.engine.params();
            [p.turn_torso_deg, p.turn_foot_deg, p.turn_undecided_deg]
        };
        assert_eq!(angles(&runtime), [0.0, 180.0, 7.0]);
        std::fs::write(
            &path,
            "[estimate]\nturn_torso_deg=3\nturn_foot_deg=4\nturn_undecided_deg=9\n",
        )
        .unwrap();
        assert_eq!(angles(&runtime), [0.0, 180.0, 7.0]);
        let restarted =
            RuntimeEstimate::new(crate::config::RunConfig::read(Some(&path)).0.estimate);
        assert_eq!(angles(&restarted), [3.0, 4.0, 9.0]);
        assert_eq!(
            angles(&RuntimeEstimate::new(EstimateSettings::default())),
            [5.0, 10.0, 10.0]
        );
    }

    #[test]
    fn recorded_ridge_turn_without_angle_fields_replays_all_ten_not_runtime_five() {
        let recorded: crate::motion_record::Settings = serde_json::from_value(serde_json::json!({
            "send_velocity": false,
            "angular_velocity": "off",
            "extra_prediction_ms": 0,
            "stop_horizon_ms": 0,
            "estimate_mode": "estimate",
            "estimate_report": "tracked",
            "estimate_method": "ridge",
            "estimate_gate": "turn"
        }))
        .unwrap();
        let runtime = RuntimeEstimate::new(EstimateSettings {
            method: recorded.estimate_method,
            gate: recorded.estimate_gate,
            turn_torso_deg: recorded.estimate_turn_torso_deg,
            turn_foot_deg: recorded.estimate_turn_foot_deg,
            turn_undecided_deg: recorded.estimate_turn_undecided_deg,
            ..EstimateSettings::default()
        });
        let p = runtime.engine.params();
        assert_eq!(
            [p.turn_torso_deg, p.turn_foot_deg, p.turn_undecided_deg],
            [10.0; 3]
        );
        assert_eq!(
            recorded.estimate_method,
            crate::config::EstimateMethod::Ridge
        );
        assert_eq!(recorded.estimate_gate, crate::config::EstimateGate::Turn);
        assert_eq!(
            RuntimeEstimate::new(EstimateSettings::default())
                .engine
                .params()
                .turn_torso_deg,
            5.0
        );
    }
}
