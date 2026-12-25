use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use openut_space::Vec3;
use serde_json::Value;

use super::super::replay::Key;
use super::super::{Options, parse_args, run_with_diagnostics};
use super::masked::{Measured, RunResult, Seen};
use super::plan::{NightPlan, RunPlan, plan};
use super::*;
use crate::motion_record::{self as mr, Row};

mod counting;
mod intervals;
mod learning;
mod output;
mod standby;

const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

/// A recording in a temporary file, removed when dropped.
pub(in crate::motion_eval) struct Recording(pub(in crate::motion_eval) PathBuf);

impl Recording {
    pub(in crate::motion_eval) fn new(rows: &[Row]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-long-test-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut bytes = Vec::new();
        for row in rows {
            serde_json::to_writer(&mut bytes, row).unwrap();
            bytes.push(b'\n');
        }
        fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Clone)]
pub(in crate::motion_eval) struct Hmd {
    pub(in crate::motion_eval) p: [f32; 3],
    q: [f32; 4],
    ok: bool,
    worn: bool,
}

#[derive(Clone)]
pub(in crate::motion_eval) struct Tracked {
    slot: char,
    dev: u8,
    pub(in crate::motion_eval) p: [f32; 3],
    pub(in crate::motion_eval) q: [f32; 4],
    pub(in crate::motion_eval) st: i8,
}

/// Every row that one moment adds to a recording.
pub(in crate::motion_eval) struct Frame {
    pub(in crate::motion_eval) hmd: Option<Hmd>,
    pub(in crate::motion_eval) trackers: Vec<Tracked>,
    pub(in crate::motion_eval) extra: Vec<Row>,
}

impl Frame {
    pub(in crate::motion_eval) fn tracker(&mut self, dev: u8) -> &mut Tracked {
        self.trackers.iter_mut().find(|t| t.dev == dev).unwrap()
    }

    /// Hides a tracker's pose from the recording.
    pub(in crate::motion_eval) fn drop_pose(&mut self, dev: u8) {
        self.trackers.retain(|t| t.dev != dev);
    }

    pub(in crate::motion_eval) fn keep(&mut self, count: usize) {
        self.trackers.truncate(count);
    }
}

pub(in crate::motion_eval) fn us(seconds: f64) -> u64 {
    micros(seconds)
}

pub(in crate::motion_eval) fn space(t: u64, cause: mr::SpaceCause, x: f64) -> Row {
    Row::Space(mr::Space {
        t,
        cause,
        axis_map: "+x+y+z".to_owned(),
        calibration: Some(mr::Calibration {
            yaw_rad: 0.0,
            translation: [x, 0.0, 0.0],
            scale: 1.0,
        }),
        body_rotation: "+x+y+z".to_owned(),
        body_origin: mr::BodyOrigin::Dongle,
        origin_offset: [0.0; 3],
    })
}

pub(in crate::motion_eval) fn reconnected(t: u64, dev: u32) -> Row {
    Row::Est(mr::Est {
        t,
        dev,
        event: "reset".to_owned(),
        reference: None,
        score_mm: None,
        offset_mm: 0,
        reason: Some("reconnect".to_owned()),
    })
}

/// A standing body: a torso tracker (1) and two feet (2 and 3).
fn standing() -> Frame {
    Frame {
        hmd: Some(Hmd {
            p: [0.0, 1.65, 0.0],
            q: IDENTITY,
            ok: true,
            worn: true,
        }),
        trackers: [
            ('A', [0.0, 1.0, 0.0]),
            ('B', [-0.2, 0.15, 0.0]),
            ('C', [0.2, 0.15, 0.0]),
        ]
        .into_iter()
        .zip(1..)
        .map(|((slot, p), dev)| Tracked {
            slot,
            dev,
            p,
            q: IDENTITY,
            st: 2,
        })
        .collect(),
        extra: Vec::new(),
    }
}

/// A recording of the standing body. `edit` changes
/// the frame at each time, in seconds. The first twenty seconds always have ten
/// frames per second, because the parts are told apart only from poses that are
/// at most a tenth of a second old.
pub(in crate::motion_eval) fn rows(
    seconds: f64,
    step_ms: u64,
    edit: impl Fn(f64, &mut Frame),
) -> Vec<Row> {
    let mut rows = vec![
        Row::Header(mr::Header::new(
            "test",
            "synthetic".to_owned(),
            0,
            None,
            serde_json::from_value(serde_json::json!({
                "send_velocity": false,
                "angular_velocity": "off",
                "extra_prediction_ms": 0,
                "stop_horizon_ms": 0,
            }))
            .unwrap(),
        )),
        space(0, mr::SpaceCause::Start, 0.0),
    ];
    let (end, step) = (us(seconds), step_ms * 1000);
    let dense = (0..us(20.0)).step_by(us(0.1) as usize);
    for t in dense.chain((us(20.0)..=end).step_by(step as usize)) {
        let mut frame = standing();
        edit(t as f64 / 1e6, &mut frame);
        rows.append(&mut frame.extra);
        rows.push(Row::Vr(mr::Vr {
            t,
            dev: frame
                .hmd
                .iter()
                .map(|hmd| {
                    let mut dev = mr::VrDevice::new(
                        0,
                        mr::DeviceClass::Hmd,
                        None,
                        true,
                        hmd.ok,
                        if hmd.ok { 200 } else { 201 },
                    )
                    .with_pose(hmd.p, hmd.q);
                    dev.worn = Some(hmd.worn);
                    dev
                })
                .collect(),
        }));
        for tracker in frame.trackers {
            rows.push(Row::Pose(mr::Pose {
                t,
                slot: tracker.slot,
                dev: Some(tracker.dev),
                seq: (t / 100_000) as u8,
                st: tracker.st,
                fl: 0,
                p: Some(tracker.p),
                q: Some(tracker.q),
                v: Some([0.0; 3]),
                w: Some([0.0; 3]),
                tt: 0,
                out: None,
            }));
        }
    }
    rows
}

pub(in crate::motion_eval) fn record(
    seconds: f64,
    step_ms: u64,
    edit: impl Fn(f64, &mut Frame),
) -> Recording {
    Recording::new(&rows(seconds, step_ms, edit))
}

/// The whole body sways, so that every reference explains every tracker.
pub(in crate::motion_eval) fn sway(t: f64, frame: &mut Frame) {
    let x = 0.15 * (t * 0.9).sin();
    let z = 0.10 * (t * 0.37).sin();
    let shift = |p: &mut [f32; 3]| {
        p[0] += x as f32;
        p[2] += z as f32;
    };
    if let Some(hmd) = &mut frame.hmd {
        shift(&mut hmd.p);
    }
    for tracker in &mut frame.trackers {
        shift(&mut tracker.p);
    }
}

pub(in crate::motion_eval) fn yawed(degrees: f64) -> [f32; 4] {
    let q = openut_space::Quat::yaw(degrees.to_radians());
    [q.w as f32, q.x as f32, q.y as f32, q.z as f32]
}

fn options(paths: &[&Recording], args: &[&str]) -> Options {
    parse_args(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(std::iter::once("--long".into()))
            .chain(args.iter().map(Into::into)),
    )
    .unwrap()
    .unwrap()
}

/// The command's output, through the same entry point as the command line.
fn output(paths: &[&Recording], args: &[&str]) -> String {
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(std::iter::once("--long".into()))
            .chain(args.iter().map(Into::into)),
        &mut out,
        &mut diagnostics,
    )
    .unwrap();
    assert!(diagnostics.is_empty());
    String::from_utf8(out).unwrap()
}

/// One evaluation in all three forms, to keep the slow replays few.
struct Output {
    text: String,
    json: Value,
    lines: Vec<Value>,
}

fn evaluated(paths: &[&Recording], args: &[&str]) -> Output {
    let report = evaluate(&options(paths, args)).unwrap();
    let written = |write: &dyn Fn(&mut Vec<u8>)| {
        let mut out = Vec::new();
        write(&mut out);
        String::from_utf8(out).unwrap()
    };
    Output {
        text: written(&|out| report::write_text(&report, out).unwrap()),
        json: serde_json::from_str(&written(&|out| report::write_json(&report, out).unwrap()))
            .unwrap(),
        lines: written(&|out| report::write_intervals(&report, out).unwrap())
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
    }
}

fn json(paths: &[&Recording], args: &[&str]) -> Value {
    evaluated(paths, args).json
}

fn lines(paths: &[&Recording], args: &[&str]) -> Vec<Value> {
    evaluated(paths, args).lines
}

fn planned(recording: &Recording, args: &[&str]) -> NightPlan {
    let options = options(&[recording], args);
    plan(&recording.0, &options.long_settings).unwrap()
}

/// One pose of a hidden tracker, as the replay saw it.
#[derive(Clone, Debug)]
struct HiddenPose {
    set: HiddenSet,
    start_us: u64,
    key: Key,
    at_us: u64,
    rotation: openut_space::Quat,
    position: Vec3,
    usable: bool,
    /// The OpenUT trackers that the estimator could use as references.
    references: Vec<u32>,
}

struct Replayed {
    plan: NightPlan,
    results: Vec<RunResult>,
    poses: Vec<HiddenPose>,
    /// The unmasked estimator after the last row.
    last: openut_space::estimate::Estimator,
}

impl Replayed {
    fn measured(&self, set: HiddenSet, dev: u8) -> &Measured {
        let (run, result) = self
            .results
            .iter()
            .map(|result| (&self.plan.runs[result.run], result))
            .find(|(run, _)| run.set == set && run.hides(u32::from(dev)))
            .unwrap();
        let order = run.hidden.iter().position(|t| t.key.1 == dev).unwrap();
        &result.trackers[order]
    }

    fn poses(&self, set: HiddenSet, dev: u8) -> Vec<&HiddenPose> {
        self.poses
            .iter()
            .filter(|pose| pose.set == set && pose.key.1 == dev)
            .collect()
    }
}

/// Replays the first `--variant` over one recording.
fn replayed(recording: &Recording, args: &[&str]) -> Replayed {
    replayed_only(recording, args, |_| true)
}

fn replayed_only(
    recording: &Recording,
    args: &[&str],
    keep: impl Fn(&RunPlan) -> bool,
) -> Replayed {
    let options = options(&[recording], args);
    let variant = options
        .variants
        .first()
        .cloned()
        .unwrap_or_else(|| options.default_variant());
    let mut plan = plan(&recording.0, &options.long_settings).unwrap();
    plan.runs.retain(keep);
    let mut poses = Vec::new();
    let mut last = None;
    let results =
        masked::replay(
            &recording.0,
            &options,
            &variant,
            None,
            &plan,
            &mut |seen| match seen {
                Seen::Open { estimator } => {
                    last = Some(estimator.clone());
                }
                Seen::Hidden {
                    run,
                    key,
                    at_us,
                    references,
                    position,
                    rotation,
                    usable,
                } => poses.push(HiddenPose {
                    set: run.set,
                    start_us: run.start_us,
                    key,
                    at_us,
                    rotation,
                    position,
                    usable,
                    references: references
                        .iter()
                        .filter(|r| r.valid)
                        .filter_map(|r| match r.id {
                            openut_space::estimate::ReferenceId::Tracker(dev) => Some(dev),
                            _ => None,
                        })
                        .collect(),
                }),
            },
        )
        .unwrap();
    Replayed {
        plan,
        results,
        poses,
        last: last.unwrap(),
    }
}
