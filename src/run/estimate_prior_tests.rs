//! Runtime replay checks at the file and outgoing datagram boundaries.

use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use crate::config::{EstimateMethod, EstimateMode, EstimateSettings, RunConfig};
use crate::motion_record::{DeviceClass, Est, Vr, VrDevice};
use openut_bridge::{Payload, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::TrackerLabel;
use openut_space::estimate::{Part, PartPrior, PriorSnapshot, SubsetPrior};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

use super::estimate_prior::EstimatePrior;
use super::pipeline::Pipeline;

fn settings() -> EstimateSettings {
    EstimateSettings {
        method: EstimateMethod::Ridge,
        ..EstimateSettings::default()
    }
}

fn pipeline(estimate: EstimateSettings) -> Pipeline {
    let mut config = RunConfig {
        body_origin: BodyOrigin::Dongle,
        body_rotation: BodyRotation::IDENTITY,
        estimate,
        ..RunConfig::default()
    };
    config.bridge.identify_wait_ms = 0;
    let mut pipeline = Pipeline::from_config(NonZeroU32::new(29).unwrap(), 0, config);
    pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
    pipeline
}

fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

fn body(t: f64) -> (Pose, [Pose; 3]) {
    let yaw = Quat::yaw(0.8 * (t * 0.12).sin());
    let torso = yaw * rx(std::f64::consts::PI / 12.0 * (1.0 + (t * 0.23).sin()));
    let head = torso * Quat::yaw(0.9 * (t * 0.31).sin()) * rx(0.65 * (t * 0.19).sin());
    let p = Vec3::new(
        0.4 * (t * 0.18).sin(),
        1.65 + 0.2 * (t * 0.11).sin(),
        0.3 * (t * 0.15).sin(),
    );
    (
        Pose {
            position: p,
            rotation: head,
        },
        [
            Pose {
                position: p
                    + head.rotate(Vec3::new(0.0, -0.10, 0.08))
                    + torso.rotate(Vec3::new(0.0, -0.25, 0.10)),
                rotation: torso,
            },
            Pose {
                position: p + yaw.rotate(Vec3::new(-0.18, -1.5, 0.05)),
                rotation: yaw * rx(0.5 * (t * 0.27).sin()),
            },
            Pose {
                position: p + yaw.rotate(Vec3::new(0.18, -1.5, 0.05)),
                rotation: yaw * rx(0.5 * (t * 0.33).sin()),
            },
        ],
    )
}

fn reference(at_us: u64, pose: Pose) -> Vr {
    let mut hmd = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200).with_pose(
        [pose.position.x, pose.position.y, pose.position.z].map(|v| v as f32),
        [
            pose.rotation.w,
            pose.rotation.x,
            pose.rotation.y,
            pose.rotation.z,
        ]
        .map(|v| v as f32),
    );
    hmd.worn = Some(true);
    Vr {
        t: at_us,
        dev: vec![hmd],
    }
}

fn event(device: u8, sequence: u8, status: i8, pose: Pose) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel(char::from(b'A' + device)),
        sample: PoseSample {
            sequence,
            tracking_status: status,
            position_m: [pose.position.x, pose.position.y, pose.position.z].map(|v| v as f32),
            rotation_wxyz: [
                pose.rotation.w,
                pose.rotation.x,
                pose.rotation.y,
                pose.rotation.z,
            ]
            .map(|v| v as f32),
            buttons_raw: 0,
            velocity_m_s: [0.04, -0.0, 0.0],
            angular_velocity_rad_s: [0.25, -0.5, 1.0],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

#[derive(Default)]
struct Trace {
    packets: Vec<Vec<u8>>,
    events: Vec<Est>,
    part_logs: Vec<String>,
    loss_poses: usize,
}

// Every encoded packet is the actual datagram accepted by the fake sink. Only
// after all sends do we permit learning, matching the production capture loop.
fn replay(pipeline: &mut Pipeline, start_us: u64, frames: u64, loss_from: u64) -> Trace {
    let mut trace = Trace::default();
    for frame in 0..frames {
        let at = start_us + frame * 100_000;
        let (hmd, trackers) = body(frame as f64 * 0.1);
        pipeline.observe_vr_references(reference(at, hmd));
        for (device, mut pose) in trackers.into_iter().enumerate() {
            let loss = device == 0 && (loss_from..loss_from + 200).contains(&frame);
            if device == 0 && frame >= loss_from + 200 {
                // A changed relocalized position exercises the recovery blend;
                // an accurate synthetic prediction can return straight to tracked.
                pose.position.x += 0.5;
            }
            let at = at + device as u64 * 1_000;
            let input = event(device as u8, frame as u8, if loss { 4 } else { 2 }, pose);
            let packets = pipeline.apply_event(at, at + 31, &input);
            for packet in packets {
                let bytes = openut_bridge::encode(&packet).unwrap();
                assert_eq!(openut_bridge::decode(&bytes).unwrap(), packet);
                trace.packets.push(bytes);
                if let Payload::Pose(pose) = packet.payload {
                    if loss && pose.state != TrackingState::Invalid {
                        trace.loss_poses += 1;
                    }
                    pipeline.note_pose_delivered(&pose);
                }
            }
            pipeline.learn_estimate_after_send();
            trace.events.extend(pipeline.take_estimate_events());
            trace.part_logs.extend(pipeline.take_estimate_part_logs());
        }
    }
    trace
}

fn directory_entries(path: &Path) -> Vec<std::ffi::OsString> {
    let mut entries = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

#[test]
fn disabled_history_joint_and_hold_preserve_files_without_read_or_write_notices() {
    for estimate in [
        EstimateSettings {
            history: false,
            ..settings()
        },
        EstimateSettings {
            method: EstimateMethod::Joint,
            gate: crate::config::EstimateGate::Score,
            ..settings()
        },
        EstimateSettings {
            mode: EstimateMode::Hold,
            ..settings()
        },
    ] {
        for clean in [false, true] {
            let directory = crate::paths::TestDirectory::new().unwrap();
            let existing = directory.0.join("estimate-prior.json");
            let sentinel = b"invalid prior: a disabled feature must never read this";
            fs::write(&existing, sentinel).unwrap();
            let before = directory_entries(&directory.0);
            for path in [
                existing.clone(),
                directory.0.join("missing/estimate-prior.json"),
            ] {
                let (store, snapshot, notice) = EstimatePrior::start(estimate, Some(path), 0);
                assert!(snapshot.is_none());
                assert!(
                    notice.is_none(),
                    "disabled settings must not attempt to decode"
                );
                let mut pipeline = pipeline(estimate).with_estimate_prior(store, snapshot);
                replay(&mut pipeline, 0, 32, 20);
                // Cross the periodic-save boundary as well as orderly shutdown.
                replay(&mut pipeline, 601_000_000, 32, 20);
                assert!(pipeline.take_estimate_prior_logs().is_empty());
                assert!(pipeline.finish_estimate_prior(clean).is_empty());
                assert_eq!(fs::read(&existing).unwrap(), sentinel);
                assert_eq!(directory_entries(&directory.0), before);
            }
        }
    }
}

#[test]
fn history_false_preserves_every_outgoing_packet_through_learning_loss_and_recovery() {
    let directory = crate::paths::TestDirectory::new().unwrap();
    let path = directory.0.join("estimate-prior.json");
    fs::write(&path, b"disabled history sentinel").unwrap();
    let disabled = EstimateSettings {
        history: false,
        ..settings()
    };
    let (store, prior, notice) = EstimatePrior::start(disabled, Some(path.clone()), 0);
    assert!(notice.is_none());
    let mut disabled = pipeline(disabled).with_estimate_prior(store, prior);
    // This public constructor is pure: it has no path or storage adapter.
    let mut absent = pipeline(settings());
    let expected = replay(&mut absent, 0, 3_220, 3_000);
    let actual = replay(&mut disabled, 0, 3_220, 3_000);
    assert!(expected.packets.len() >= 9_660);
    assert_eq!(expected.loss_poses, 200);
    assert!(
        expected
            .events
            .iter()
            .any(|event| { event.event == "hold" && event.reason.as_deref() == Some("still") })
    );
    assert!(expected.events.iter().any(|event| event.event == "resume"));
    assert!(expected.events.iter().any(|event| event.event == "recover"));
    assert_eq!(actual.packets, expected.packets);
    assert_eq!(actual.events, expected.events);
    assert_eq!(actual.part_logs, expected.part_logs);
    assert!(disabled.take_estimate_prior_logs().is_empty());
    assert!(disabled.finish_estimate_prior(true).is_empty());
    assert_eq!(fs::read(path).unwrap(), b"disabled history sentinel");
}

fn incompatible_prior() -> PriorSnapshot {
    PriorSnapshot {
        parts: [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .map(|part| {
                let others = [Part::Torso, Part::Left, Part::Right]
                    .into_iter()
                    .filter(|candidate| *candidate != part)
                    .collect::<Vec<_>>();
                let mut subsets = Vec::new();
                for mask in 0..4_u8 {
                    let references = others
                        .iter()
                        .enumerate()
                        .filter_map(|(slot, &other)| (mask & (1 << slot) != 0).then_some(other))
                        .collect::<Vec<_>>();
                    for hip in [false, true] {
                        if hip && (part == Part::Torso || !references.contains(&Part::Torso)) {
                            continue;
                        }
                        let dimension = 20 + 12 * references.len() + 21 * usize::from(hip);
                        let mut gram = vec![0.0; dimension * (dimension + 1) / 2];
                        for row in 0..dimension {
                            gram[row * (row + 1) / 2 + row] = 1.0;
                        }
                        subsets.push(SubsetPrior {
                            fit: None,
                            references: references.clone(),
                            hip,
                            samples: 18_000,
                            gram,
                            // A well-formed but unsuitable previous body predicts
                            // the frame origin, far from each body-mounted sensor.
                            rhs: vec![[0.0; 3]; dimension],
                            min: vec![-10.0; dimension],
                            max: vec![10.0; dimension],
                        });
                    }
                }
                PartPrior {
                    part,
                    samples: 18_000,
                    subsets,
                }
            })
            .collect(),
    }
}

fn save_prior_fixture(path: &Path, snapshot: &PriorSnapshot) {
    let parts = snapshot
        .parts
        .iter()
        .map(|part| {
            let subsets = part
                .subsets
                .iter()
                .map(|subset| {
                    serde_json::json!({
                        "references": subset.references.iter().map(|part| part.name()).collect::<Vec<_>>(),
                        "hip": subset.hip, "length": subset.dimension(),
                        "samples": subset.samples, "gram": subset.gram,
                        "rhs": subset.rhs, "min": subset.min, "max": subset.max,
                    })
                })
                .collect::<Vec<_>>();
            serde_json::json!({
                "part": part.part.name(),
                "written_at": "1970-01-01T00:00:00Z",
                "samples": part.samples,
                "subsets": subsets,
            })
        })
        .collect::<Vec<_>>();
    let saved = serde_json::json!({
        "version": 1, "feature_version": 1, "ridge_refs": 0, "ridge_hip": 1,
        "parts": parts,
    });
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[test]
fn ui_and_estimator_replacements_recheck_the_original_snapshot_without_rereading() {
    let directory = crate::paths::TestDirectory::new().unwrap();
    let path = directory.0.join("estimate-prior.json");
    let expected = incompatible_prior();
    expected.validate().unwrap();
    save_prior_fixture(&path, &expected);
    let (store, prior, notice) = EstimatePrior::start(settings(), Some(path.clone()), 0);
    assert!(notice.is_none());
    assert_eq!(prior.as_ref(), Some(&expected));
    let mut pipeline = pipeline(settings()).with_estimate_prior(store, prior);
    for epoch in 0..3_u64 {
        if epoch == 1 {
            fs::write(&path, b"changed after the one startup read").unwrap();
            assert!(pipeline.set_estimate_mode(EstimateMode::Hold, 60_000_000));
            assert!(pipeline.set_estimate_mode(EstimateMode::Estimate, 60_100_000));
        } else if epoch == 2 {
            pipeline = pipeline.with_estimation(settings());
            pipeline.set_recorded_calibration(AxisMap::IDENTITY, None);
            pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        }
        let trace = replay(&mut pipeline, epoch * 100_000_000, 500, u64::MAX - 200);
        let decisions = pipeline.take_estimate_prior_logs();
        assert_eq!(
            decisions.len(),
            3,
            "all three previous parts must be checked in epoch {epoch}: {:?}",
            trace.part_logs
        );
        assert!(decisions.iter().all(|line| line.ends_with("使いません。")));
        // Replacement adapters can start checking on a neighboring sample;
        // the anatomical decisions, rather than rounded RMSE text, prove that
        // the cached data was rechecked despite the now-invalid file.
        assert_eq!(
            decisions
                .iter()
                .map(|line| line.split_once('（').unwrap().0)
                .collect::<Vec<_>>(),
            [
                "過去の推定の記録: 胴",
                "過去の推定の記録: 左足",
                "過去の推定の記録: 右足",
            ]
        );
    }
    assert!(pipeline.finish_estimate_prior(true).is_empty());
    assert_eq!(
        fs::read(path).unwrap(),
        b"changed after the one startup read"
    );
}

#[test]
fn startup_hold_then_enable_keeps_history_inert_and_matches_a_pure_ridge_runtime() {
    let directory = crate::paths::TestDirectory::new().unwrap();
    let path = directory.0.join("estimate-prior.json");
    let sentinel = b"invalid prior: enabling after startup hold must not read this";
    fs::write(&path, sentinel).unwrap();
    let before = directory_entries(&directory.0);
    let hold = EstimateSettings {
        mode: EstimateMode::Hold,
        ..settings()
    };
    let (store, prior, notice) = EstimatePrior::start(hold, Some(path.clone()), 0);
    assert!(prior.is_none());
    assert!(notice.is_none());
    let mut actual = pipeline(hold).with_estimate_prior(store, prior);
    let mut expected = pipeline(hold);
    assert!(actual.set_estimate_mode(EstimateMode::Estimate, 0));
    assert!(expected.set_estimate_mode(EstimateMode::Estimate, 0));

    for (epoch, start_us) in [0, 601_000_000].into_iter().enumerate() {
        let loss_from = if epoch == 0 { u64::MAX - 200 } else { 100 };
        let expected_trace = replay(&mut expected, start_us, 200, loss_from);
        let actual_trace = replay(&mut actual, start_us, 200, loss_from);
        assert_eq!(actual_trace.packets, expected_trace.packets);
        assert_eq!(actual_trace.events, expected_trace.events);
        assert_eq!(actual_trace.part_logs, expected_trace.part_logs);
        let parts = actual.estimate_counts().unwrap().parts.unwrap();
        assert_eq!(
            (parts.torso, parts.left, parts.right),
            (Some(0), Some(1), Some(2))
        );
        assert!(actual.take_estimate_prior_logs().is_empty());
        assert_eq!(fs::read(&path).unwrap(), sentinel);
        assert_eq!(directory_entries(&directory.0), before);
    }
    assert!(actual.finish_estimate_prior(true).is_empty());
    assert_eq!(fs::read(path).unwrap(), sentinel);
    assert_eq!(directory_entries(&directory.0), before);
}
