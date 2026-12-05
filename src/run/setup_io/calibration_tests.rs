use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_core::event::PoseStatus;
use openut_runtime::{ConnId, Target};
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3, fingerprint::SpaceFingerprint};

use crate::calib_file::{self, SetupInvalidation};
use crate::calib_flow::CalibrationRecord;

use super::*;

fn staged_start() -> SetupRuntime {
    let (sender, console) = mpsc::sync_channel(1);
    let mut setup = SetupRuntime::with_console(SetupConfig::default(), console);
    let slot = Slot::new(0).unwrap();
    let connection = SetupConnection {
        target: Target {
            slot,
            label: TrackerLabel('A'),
        },
        conn: ConnId(1),
    };
    setup.connections[slot.index()] = Some(connection);
    setup.set_gate(
        0,
        SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        },
    );
    setup.apply(0, SetupInput::Connected(connection));
    setup.apply(
        0,
        SetupInput::Pose {
            connection,
            status: PoseStatus::Ok,
            orientation: Some(Quat::IDENTITY),
        },
    );
    setup.apply(1, SetupInput::Start);
    setup.take_sends();
    sender.send(Control::Select(slot)).unwrap();
    assert_eq!(setup.poll_control(2), Some(connection));
    assert_eq!(setup.flow().view().start_sent, StartSent::Pending);
    setup
}

#[test]
fn a_failed_invalidation_keeps_every_start_command_out_of_transport() {
    let mut setup = staged_start();
    let denied = setup.prepare_selected_host(2, || Err(io::ErrorKind::PermissionDenied.into()));
    assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(setup.take_sends().is_empty());
    assert!(setup.pending_host.is_none());
    assert_eq!(setup.flow().view().start_sent, StartSent::No);
    assert!(setup.flow().view().failure.is_some());
    assert!(
        !setup
            .take_effects()
            .contains(&SetupOutput::ClearCalibration)
    );
}

#[test]
fn restores_the_saved_transform_after_all_three_starts_are_dropped() {
    let directory = TempDirectory::new();
    let path = directory.0.join("calibration.json");
    let record = CalibrationRecord {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.0, Vec3::new(1.0, -0.5, 0.25), 1.0),
        position_rms_m: 0.0,
        sample_count: 32,
        offset_ms: 0,
        created_at_unix_s: 7,
        fingerprint: SpaceFingerprint::new(
            1,
            Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            None,
        )
        .unwrap(),
    };
    calib_file::write(&path, &record).unwrap();
    let previous = fs::read(&path).unwrap();

    rollback_after_all_starts_are_dropped(&path);
    assert_eq!(fs::read(&path).unwrap(), previous);
    assert_eq!(calib_file::read(&path).unwrap(), Some(record));
}

#[test]
fn restores_the_exact_bytes_of_an_unsupported_calibration_version() {
    let directory = TempDirectory::new();
    let path = directory.0.join("calibration.json");
    let previous = b"{ \"version\": 999, \"future_payload\": [3, 1, 2] }\r\n";
    fs::write(&path, previous).unwrap();
    assert_eq!(calib_file::read(&path).unwrap(), None);

    rollback_after_all_starts_are_dropped(&path);
    assert_eq!(fs::read(&path).unwrap(), previous);
}

#[test]
fn removes_the_marker_if_calibration_did_not_exist_before_setup() {
    let directory = TempDirectory::new();
    let path = directory.0.join("calibration.json");

    rollback_after_all_starts_are_dropped(&path);
    assert_eq!(
        fs::metadata(&path).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

fn rollback_after_all_starts_are_dropped(path: &Path) {
    let mut setup = staged_start();
    let mut invalidation = None;
    setup
        .prepare_selected_host(2, || {
            invalidation = Some(SetupInvalidation::prepare(path)?);
            Ok(())
        })
        .unwrap();
    let [first, second, third] = setup.take_sends().try_into().ok().unwrap();
    let marker = fs::read(path).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&marker).unwrap()["needs_recalibration"],
        true
    );
    assert_eq!(calib_file::read(path).unwrap(), None);
    for send in [first, second] {
        setup.outcome(3, send.seq, SendOutcome::Dropped(DropReason::Stopped));
        assert_eq!(setup.flow().view().start_sent, StartSent::Pending);
        assert_eq!(fs::read(path).unwrap(), marker);
    }
    setup.outcome(4, third.seq, SendOutcome::Dropped(DropReason::Stopped));
    assert_eq!(setup.flow().view().start_sent, StartSent::No);
    assert!(
        !setup
            .take_effects()
            .contains(&SetupOutput::ClearCalibration)
    );
    invalidation.unwrap().restore().unwrap();
}

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new() -> Self {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-setup-calibration-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
