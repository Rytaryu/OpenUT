use std::cell::Cell;
use std::io::{self, Cursor};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use openut::pose_compare::{self, csv, sample::*};
use openut_space::{Quat, Vec3};

#[derive(Default)]
struct Properties {
    calls: Vec<(u32, u32)>,
}

impl DeviceProperties for Properties {
    fn is_tracker(&mut self, index: u32) -> bool {
        index != 0
    }
    fn string_property(&mut self, index: u32, property: StringProperty) -> Option<String> {
        self.calls.push((index, property as u32));
        match (index, property) {
            (1, StringProperty::TrackingSystemName) => Some("openut".to_owned()),
            (1, StringProperty::SerialNumber) => Some("OpenUT-tracker-7".to_owned()),
            (2, StringProperty::TrackingSystemName) => Some("synthetic-other-driver".to_owned()),
            (_, StringProperty::SerialNumber) => Some("SYNTHETIC-SERIAL-0001".to_owned()),
            _ => None,
        }
    }
}

#[test]
fn actual_discovery_never_requests_the_other_driver_serial_property() {
    let mut properties = Properties::default();
    let devices = discover_devices(&mut properties, 4);
    assert_eq!(
        devices,
        vec![
            Device {
                index: 1,
                driver: Driver::OpenUt,
                name_number: Some(7)
            },
            Device {
                index: 2,
                driver: Driver::Other,
                name_number: None
            },
            Device {
                index: 3,
                driver: Driver::Other,
                name_number: None
            }
        ]
    );
    assert_eq!(
        properties.calls,
        vec![(1, 1000), (1, 1002), (2, 1000), (3, 1000)]
    );
    assert!(!format!("{devices:?}").contains("synthetic-other-driver"));
}

struct FakeClock {
    at: Rc<Cell<u64>>,
    gap: bool,
}
impl Clock for FakeClock {
    fn elapsed_us(&self) -> u64 {
        self.at.get()
    }
    fn wait_until(&mut self, at: u64) {
        self.at.set(if self.gap && at == 200_000 {
            self.gap = false;
            at + 12_000
        } else {
            at
        });
    }
}

struct FakeBackend {
    at: Rc<Cell<u64>>,
    display: Option<DisplayTiming>,
    invalid_h: bool,
    display_reads: usize,
    discovery: Vec<u64>,
    predictions: Vec<f32>,
}

impl Backend for FakeBackend {
    fn display_timing(&mut self) -> Option<DisplayTiming> {
        self.display_reads += 1;
        self.display
    }
    fn tracker_devices(&mut self) -> Vec<Device> {
        self.discovery.push(self.at.get());
        let mut devices = vec![Device {
            index: 2,
            driver: Driver::Other,
            name_number: None,
        }];
        if self.at.get() >= 2_000_000 {
            devices.push(Device {
                index: 4,
                driver: Driver::OpenUt,
                name_number: Some(1),
            });
        }
        devices
    }
    fn vsync(&mut self) -> Option<(f64, u64)> {
        Some((
            if self.invalid_h { 0.5 } else { 0.0 },
            self.at.get() / 11_111,
        ))
    }
    fn poses(&mut self, prediction_s: f32) -> Vec<DevicePose> {
        self.predictions.push(prediction_s);
        [2, 4]
            .map(|device| {
                let time = self.at.get() as f64 / 1e6 - if device == 4 { 0.04 } else { 0.0 };
                let mut position = Vec3::new(
                    0.4 * (3.0 * time).sin(),
                    0.2 * (2.0 * time).cos(),
                    0.1 * (4.0 * time).sin(),
                );
                let mut velocity = Vec3::new(
                    1.2 * (3.0 * time).cos(),
                    -0.4 * (2.0 * time).sin(),
                    0.4 * (4.0 * time).cos(),
                );
                let rotation = if device == 4 {
                    Quat::yaw(0.17)
                } else {
                    Quat::IDENTITY
                };
                if device == 4 {
                    position = rotation.rotate(position) * 1.02 + Vec3::new(0.7, -0.5, 0.9);
                    velocity = rotation.rotate(velocity) * 1.02;
                }
                DevicePose {
                    device,
                    connected: true,
                    valid: true,
                    result: 200,
                    position: position + velocity * f64::from(prediction_s),
                    rotation,
                    velocity,
                    angular_velocity: Vec3::ZERO,
                }
            })
            .into_iter()
            .collect()
    }
}

fn capture(display: Option<DisplayTiming>, invalid_h: bool, gap: bool) -> (Capture, FakeBackend) {
    let at = Rc::new(Cell::new(0));
    let mut backend = FakeBackend {
        at: at.clone(),
        display,
        invalid_h,
        display_reads: 0,
        discovery: Vec::new(),
        predictions: Vec::new(),
    };
    let result = collect(&mut backend, 5, &mut FakeClock { at, gap });
    (result, backend)
}

#[test]
fn two_ms_sampling_revisits_discovery_and_reads_both_poses_only_with_valid_h() {
    let timing = Some(DisplayTiming {
        frequency_hz: 100.0,
        seconds_to_photons: 0.04,
    });
    let (captured, backend) = capture(timing, false, false);
    assert_eq!(captured.reads, 2500);
    assert_eq!(captured.long_gaps, 0);
    assert_eq!(backend.display_reads, 1);
    assert_eq!(
        backend.discovery,
        vec![0, 1_000_000, 2_000_000, 3_000_000, 4_000_000]
    );
    assert_eq!(backend.predictions.len(), 5000);
    assert!(
        backend
            .predictions
            .as_chunks::<2>()
            .0
            .iter()
            .all(|pair| *pair == [0.0, 0.05])
    );
    assert!(
        captured
            .rows
            .iter()
            .filter(|row| row.device.index == 4)
            .all(|row| row.t_us >= 2_000_000)
    );
    assert_eq!(
        captured
            .rows
            .iter()
            .filter(|row| row.device.index == 4)
            .count(),
        1500
    );
    for (display, invalid) in [(None, false), (timing, true)] {
        let (captured, backend) = capture(display, invalid, false);
        assert_eq!(backend.predictions.len(), 2500);
        assert!(backend.predictions.iter().all(|value| *value == 0.0));
        assert!(
            captured
                .rows
                .iter()
                .all(|row| row.h_s.is_none() && row.predicted.is_none())
        );
    }
    let (captured, _) = capture(timing, false, true);
    assert_eq!(captured.long_gaps, 1);
    for since in [-0.1, f64::NAN, f64::INFINITY, 0.3] {
        assert_eq!(prediction_horizon(timing, since), None);
    }
    assert_eq!(
        prediction_horizon(
            Some(DisplayTiming {
                frequency_hz: 1000.0,
                seconds_to_photons: 0.0
            }),
            0.001
        ),
        Some(0.0)
    );
    assert_eq!(
        prediction_horizon(
            Some(DisplayTiming {
                frequency_hz: 10.0,
                seconds_to_photons: 0.1
            }),
            0.0
        ),
        Some(0.2)
    );
}

struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-pose-compare-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create synthetic capture directory");
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn saves_anonymous_numeric_capture_and_replays_the_exact_analysis_without_overwrite()
-> io::Result<()> {
    let (capture, _) = capture(
        Some(DisplayTiming {
            frequency_hz: 100.0,
            seconds_to_photons: 0.04,
        }),
        false,
        false,
    );
    let analysis = pose_compare::analyze_capture(&capture);
    assert_eq!(analysis.pairs.len(), 1);
    assert!((analysis.pairs[0].delay_0_ms.unwrap() - 40.0).abs() < 1.0);
    let text = pose_compare::summary::format_summary(&capture, &analysis);
    let directory = Directory::new();
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_800_000_000_123);
    pose_compare::save(&capture, &text, &directory.0, at)?;
    let paths: Vec<_> = std::fs::read_dir(&directory.0)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<_>>()?;
    assert_eq!(paths.len(), 2);
    let csv_path = paths
        .iter()
        .find(|path| path.extension().is_some_and(|extension| extension == "csv"))
        .unwrap();
    let csv = std::fs::read_to_string(csv_path)?;
    assert_eq!(csv.lines().next(), Some(csv::HEADER));
    assert!(!csv.contains("SYNTHETIC-SERIAL-0001"));
    assert!(!text.contains("SYNTHETIC-SERIAL-0001"));
    assert!(!csv.contains("synthetic-other-driver"));
    assert!(!text.contains("synthetic-other-driver"));
    let rows = csv::read_csv(Cursor::new(csv.as_bytes()))?;
    assert_eq!(capture.rows, rows);
    let replay = Capture {
        rows,
        ..capture.clone()
    };
    assert_eq!(
        format!("{:?}", analysis),
        format!("{:?}", pose_compare::analyze_capture(&replay))
    );
    assert_eq!(
        text,
        pose_compare::summary::format_summary(&replay, &pose_compare::analyze_capture(&replay))
    );
    assert!(text.contains("ドライバーが渡した回数の下限"));
    assert!(pose_compare::save(&capture, &text, &directory.0, at).is_err());
    assert_eq!(std::fs::read_to_string(csv_path)?, csv);
    let malformed = format!("{}\nSYNTHETIC-SERIAL-0001\n", csv::HEADER);
    let error = csv::read_csv(Cursor::new(malformed)).unwrap_err();
    assert_eq!(error.to_string(), "invalid pose comparison capture");
    Ok(())
}

#[test]
fn capture_folder_is_below_existing_local_log_root() {
    let directory = Directory::new();
    let paths = openut::paths::AppPaths::resolve(None, Some(&directory.0));
    assert_eq!(
        paths.pose_compare_dir(),
        Some(directory.0.join("logs/pose-compare"))
    );
}

#[test]
fn display_horizon_is_reported_even_when_no_generic_tracker_is_present() {
    struct Empty;
    impl Backend for Empty {
        fn display_timing(&mut self) -> Option<DisplayTiming> {
            Some(DisplayTiming {
                frequency_hz: 100.0,
                seconds_to_photons: 0.04,
            })
        }
        fn tracker_devices(&mut self) -> Vec<Device> {
            Vec::new()
        }
        fn vsync(&mut self) -> Option<(f64, u64)> {
            Some((0.0, 1))
        }
        fn poses(&mut self, _prediction: f32) -> Vec<DevicePose> {
            Vec::new()
        }
    }
    let mut clock = FakeClock {
        at: Rc::new(Cell::new(0)),
        gap: false,
    };
    let capture = collect(&mut Empty, 5, &mut clock);
    assert!(capture.rows.is_empty());
    assert_eq!(capture.horizons_s.len(), 2500);
    let analysis = pose_compare::analyze_capture(&capture);
    assert_eq!(analysis.h_ms.unwrap().median, 50.0);
    assert!(pose_compare::summary::format_summary(&capture, &analysis).contains("中央値 50.0"));
}
