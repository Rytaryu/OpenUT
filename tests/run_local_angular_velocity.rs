use std::io::Cursor;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use openut::config::{AngularVelocity, ConfigWarning, RunConfig};
use openut::report::config_summary;
use openut::run::pipeline::Pipeline;
use openut_bridge::{Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordWriter, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_space::{BodyRotation, Calibration, Vec3};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-local-angular-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pipeline(mode: AngularVelocity, body: &str) -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        "+x+y+z".parse().unwrap(),
        body.parse::<BodyRotation>().unwrap(),
    )
    .with_prediction(true, 10)
    .with_angular_velocity(mode)
}

fn sample(status: i8, angular: [f32; 3], rotation: [f32; 4]) -> PoseSample {
    PoseSample {
        sequence: 0,
        buttons_raw: 0,
        position_m: [0.125, -0.25, 0.5],
        rotation_wxyz: rotation,
        velocity_m_s: [0.25, 0.5, -0.125],
        angular_velocity_rad_s: angular,
        unknown_34_35: [0; 2],
        tracking_status: status,
        tracking_flags: 0,
        extra: Vec::new(),
    }
}

fn apply(pipeline: &mut Pipeline, at: u64, tracker: char, sample: PoseSample) -> Pose {
    let packets = pipeline.apply_event(
        at,
        at + 12,
        &DongleEvent::Pose {
            tracker: TrackerLabel(tracker),
            sample,
        },
    );
    let packet = packets.last().unwrap();
    let decoded = openut_bridge::decode(&openut_bridge::encode(packet).unwrap()).unwrap();
    assert_eq!(decoded, *packet);
    let Payload::Pose(output) = decoded.payload else {
        panic!("expected emitted pose");
    };
    output
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() <= 1e-6, "{actual} != {expected}");
    }
}

#[test]
fn local_settings_use_the_existing_default_warning_and_read_only_file_behavior() {
    let folder = Scratch::new();
    let path = folder.0.join("config.toml");
    let warning_text = ConfigWarning::BridgeMotion.message();
    for value in ["'off'", "'body'", "'local'"] {
        assert!(warning_text.contains(value));
    }
    for (settings, expected, warning) in [
        ("", AngularVelocity::Local, None),
        (
            "[bridge]\nangular_velocity = 'local'\n",
            AngularVelocity::Local,
            None,
        ),
        (
            "[bridge]\nangular_velocity = 'off'\n",
            AngularVelocity::Off,
            None,
        ),
        (
            "[bridge]\nangular_velocity = 'body'\n",
            AngularVelocity::Body,
            None,
        ),
        (
            "[bridge]\nangular_velocity = 'world'\n",
            AngularVelocity::Local,
            Some(ConfigWarning::BridgeMotion),
        ),
        (
            "[bridge]\nangular_velocity = 'synthetic-private-mode'\n",
            AngularVelocity::Local,
            Some(ConfigWarning::BridgeMotion),
        ),
        (
            "[bridge]\nangular_velocity = 42\n",
            AngularVelocity::Local,
            Some(ConfigWarning::BridgeMotion),
        ),
        (
            "[bridge]\nangular_velocity = 'local'\nsend_velocity = 'invalid'\nextra_prediction_ms = 25\n",
            AngularVelocity::Local,
            Some(ConfigWarning::BridgeMotion),
        ),
        (
            "[bridge]\nangular_velocity = 'off'\n[space]\naxis_map = 'invalid'\n",
            AngularVelocity::Off,
            Some(ConfigWarning::AxisMap),
        ),
        (
            "[bridge]\nangular_velocity = 'local'\n[space]\naxis_map = 'invalid'\n",
            AngularVelocity::Local,
            Some(ConfigWarning::AxisMap),
        ),
        (
            "[bridge]\nangular_velocity = 'body'\n[space]\naxis_map = 'invalid'\n",
            AngularVelocity::Local,
            Some(ConfigWarning::AxisMap),
        ),
    ] {
        std::fs::write(&path, settings).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let (read, actual_warning) = RunConfig::read(Some(&path));
        assert_eq!(read.bridge.angular_velocity, expected, "{settings}");
        assert_eq!(actual_warning, warning, "{settings}");
        assert!(read.bridge.send_velocity);
        assert_eq!(
            read.bridge.extra_prediction_ms,
            if settings.contains("extra_prediction_ms = 25") {
                25
            } else {
                0
            }
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        if let Some(warning) = actual_warning {
            assert!(!warning.message().contains("synthetic-private-mode"));
        }
    }
    assert_eq!(RunConfig::read(None), (RunConfig::default(), None));
}

#[test]
fn local_wire_values_follow_fixed_signed_axis_oracles_and_leave_other_pose_fields_unchanged() {
    // Each row is independently evaluated for omega=(1,2,3). The two output
    // columns apply N^T for N=+z+y-x and N=+y+z+x, including det(M).
    for (map, expected) in [
        ("+x+y+z", [[-3.0, 2.0, 1.0], [3.0, 1.0, 2.0]]),
        ("+x+z-y", [[2.0, 3.0, 1.0], [-2.0, 1.0, 3.0]]),
        ("-z+x+y", [[2.0, -1.0, 3.0], [-2.0, 3.0, -1.0]]),
        ("+x+z+y", [[2.0, -3.0, -1.0], [-2.0, -1.0, -3.0]]),
    ] {
        for (body, expected) in ["+z+y-x", "+y+z+x"].into_iter().zip(expected) {
            let mut differs_from_body = false;
            for (yaw, scale) in [(30.0_f64, 1.05), (-74.0, 7.0)] {
                let transform =
                    Calibration::new(yaw.to_radians(), Vec3::new(1.25, -2.5, 3.75), scale);
                let mut local = pipeline(AngularVelocity::Local, body);
                let mut world = pipeline(AngularVelocity::Body, body);
                let mut off = pipeline(AngularVelocity::Off, body);
                for pipeline in [&mut local, &mut world, &mut off] {
                    pipeline.set_calibration(map.parse().unwrap(), transform);
                }
                for (index, rotation) in [[0.5; 4], [1.0, 0.2, 0.3, 0.4], [0.7, 0.2, 0.3, 0.6]]
                    .into_iter()
                    .enumerate()
                {
                    let input = sample(2, [1.0, 2.0, 3.0], rotation);
                    let at = (index as u64 + 1) * 8_000;
                    let mut actual = apply(&mut local, at, 'A', input.clone());
                    let mut baseline = apply(&mut world, at, 'A', input.clone());
                    let disabled = apply(&mut off, at, 'A', input);
                    close(actual.angular_velocity, expected);
                    differs_from_body |= actual.angular_velocity != baseline.angular_velocity;
                    assert_eq!(actual.age_us, 10_012);
                    assert_eq!(actual.state, TrackingState::Tracked);
                    actual.angular_velocity = [0.0; 3];
                    baseline.angular_velocity = [0.0; 3];
                    assert_eq!(actual, baseline);
                    assert_eq!(actual, disabled);
                }
                assert_eq!(local.stats().zeroed_angular_velocity_samples, 0);
            }
            assert!(differs_from_body, "{map}, {body}");
        }
    }
}

#[test]
fn local_angular_velocity_uses_the_same_tracking_eligibility_as_body_mode() {
    let mut local = pipeline(AngularVelocity::Local, "+z+y-x");
    local.set_calibration(
        "+x+z+y".parse().unwrap(),
        Calibration::new(1.2, Vec3::new(1.0, 2.0, 3.0), 7.0),
    );
    let missing = apply(&mut local, 1, 'B', sample(3, [f32::NAN; 3], [0.5; 4]));
    assert_eq!(missing.state, TrackingState::Invalid);
    assert_eq!(missing.angular_velocity, [0.0; 3]);
    for (index, status) in [2, 3, 4, 0, 2].into_iter().enumerate() {
        let mut input = sample(status, [1.0, 2.0, 3.0], [0.5; 4]);
        if matches!(status, 3 | 4) {
            input.position_m = [f32::NAN; 3];
        }
        let output = apply(&mut local, index as u64 + 2, 'A', input);
        let (state, angular) = match status {
            2 => (TrackingState::Tracked, [2.0, -3.0, -1.0]),
            3 | 4 => (TrackingState::RotationOnly, [2.0, -3.0, -1.0]),
            _ => (TrackingState::Invalid, [0.0; 3]),
        };
        assert_eq!(output.state, state);
        close(output.angular_velocity, angular);
        assert_eq!(output.velocity, [0.0; 3]);
    }
    let invalid = apply(&mut local, 8, 'A', sample(2, [f32::NAN; 3], [0.0; 4]));
    assert_eq!(invalid.state, TrackingState::Invalid);
    assert_eq!(invalid.angular_velocity, [0.0; 3]);
    assert_eq!(local.stats().invalid_pose_samples, 1);
    assert_eq!(local.stats().zeroed_angular_velocity_samples, 0);
}

#[test]
fn local_finite_and_raw_twenty_rad_per_second_gates_count_only_eligible_rejections() {
    let mut local = pipeline(AngularVelocity::Local, "+z+y-x");
    local.set_calibration(
        "+x+z+y".parse().unwrap(),
        Calibration::new(1.2, Vec3::new(1.0, 2.0, 3.0), 7.0),
    );
    for (index, angular) in [
        [f32::NAN, 0.0, 0.0],
        [f32::INFINITY, 0.0, 0.0],
        [f32::NEG_INFINITY, 0.0, 0.0],
        [20.01, 0.0, 0.0],
        [15.0, 15.0, 0.0],
    ]
    .into_iter()
    .enumerate()
    {
        let output = apply(
            &mut local,
            index as u64 + 1,
            'A',
            sample(2, angular, [0.5; 4]),
        );
        assert_eq!(output.angular_velocity, [0.0; 3]);
    }
    assert_eq!(local.stats().zeroed_angular_velocity_samples, 5);
    for (index, angular) in [[20.0, 0.0, 0.0], [-20.0, 0.0, 0.0], [12.0, 16.0, 0.0]]
        .into_iter()
        .enumerate()
    {
        let output = apply(
            &mut local,
            index as u64 + 6,
            'A',
            sample(2, angular, [0.5; 4]),
        );
        close(
            output.angular_velocity,
            [angular[1], -angular[2], -angular[0]],
        );
        let [x, y, z] = output.angular_velocity.map(f64::from);
        assert!((Vec3::new(x, y, z).norm() - 20.0).abs() <= 1e-6);
    }
    apply(&mut local, 9, 'A', sample(0, [f32::NAN; 3], [0.5; 4]));
    apply(&mut local, 10, 'B', sample(3, [f32::NAN; 3], [0.5; 4]));
    assert_eq!(local.stats().zeroed_angular_velocity_samples, 5);
}

#[test]
fn saved_synthetic_reports_replay_local_angular_velocity_through_the_existing_wire_format() {
    let header = Header {
        tool: "synthetic local angular replay".into(),
        mode: Mode::Record,
        started_wall_ms: 0,
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut recording = RecordWriter::new(Vec::new(), &header).unwrap();
    for (sequence, status) in [18_u8, 18, 19, 20, 0, 18].into_iter().enumerate() {
        let mut pose = [0_u8; 37];
        pose[0] = sequence as u8;
        for index in 0..4 {
            pose[14 + index * 2..16 + index * 2].copy_from_slice(&0x3800_u16.to_le_bytes());
        }
        for (index, half) in [0x3c00_u16, 0x4000, 0x4200].into_iter().enumerate() {
            pose[22 + index * 2..24 + index * 2].copy_from_slice(&half.to_le_bytes());
            pose[28 + index * 2..30 + index * 2].copy_from_slice(&half.to_le_bytes());
        }
        pose[36] = status;
        let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
        bytes.extend(pose); // Entirely synthetic endpoint and received data.
        recording
            .write_record(&Record::Input(RawReport {
                mono_us: sequence as u64 * 8_000,
                wall_ms: 0,
                bytes,
            }))
            .unwrap();
    }
    let recording = recording.into_inner();
    let mut replay = Replay::new(Cursor::new(&recording)).unwrap();
    let mut local = pipeline(AngularVelocity::Local, "+z+y-x");
    local.set_calibration(
        "+x+z+y".parse().unwrap(),
        Calibration::new(0.52, Vec3::new(1.0, 2.0, 3.0), 1.05),
    );
    let mut outputs = Vec::new();
    while let Some(step) = replay.read_step().unwrap() {
        if let Some(event) = step.event {
            for packet in local.apply_event(step.mono_us, step.mono_us + 12, &event) {
                let decoded =
                    openut_bridge::decode(&openut_bridge::encode(&packet).unwrap()).unwrap();
                assert_eq!(decoded, packet);
                if let Payload::Pose(pose) = decoded.payload {
                    outputs.push(pose);
                }
            }
        }
    }
    assert_eq!(outputs.len(), 6);
    for (index, output) in outputs.into_iter().enumerate() {
        assert_eq!(output.age_us, 10_012);
        close(
            output.angular_velocity,
            if index == 4 {
                [0.0; 3]
            } else {
                [2.0, -3.0, -1.0]
            },
        );
        assert_eq!(
            output.state,
            match index {
                2 | 3 => TrackingState::RotationOnly,
                4 => TrackingState::Invalid,
                _ => TrackingState::Tracked,
            }
        );
        if index != 1 {
            assert_eq!(output.velocity, [0.0; 3]);
        }
    }
    assert_eq!(local.stats().zeroed_angular_velocity_samples, 0);
}

#[test]
fn report_summary_includes_legacy_modes_as_public_nondefault_settings() {
    for mode in ["body", "off"] {
        let summary = config_summary(&format!("[bridge]\nangular_velocity = '{mode}'\n"));
        assert!(
            summary.contains(&format!("bridge.angular_velocity = \"{mode}\"")),
            "{summary}"
        );
    }
    assert!(
        !config_summary("[bridge]\nangular_velocity = 'local'\n")
            .contains("bridge.angular_velocity")
    );
    let unknown = config_summary("[bridge]\nangular_velocity = 'synthetic-private-mode'\n");
    assert!(!unknown.contains("synthetic-private-mode"));
}
