//! Acceptance replay of every sampled pose in the completed VIVE Hub setup.

use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_runtime::setup::scan::{ScanHeight, Scanner};
use openut_runtime::setup::{AreaOutcome, SetupConfig};
use openut_space::Quat;

const POSES: &str =
    include_str!("../../../tests/fixtures/dongle/hub-setup-2026-12-05/host-pose.csv");
const MARKS: &str = include_str!("../../../tests/fixtures/dongle/hub-setup-2026-12-05/marks.csv");
const EVENTS: &str = include_str!("../../../tests/fixtures/dongle/hub-setup-2026-12-05/events.csv");
const CENTER_MS: u64 = 48_990;

#[derive(Clone, Copy)]
struct Pose {
    at_ms: u64,
    orientation: Quat,
    status: PoseStatus,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at_ms: u64,
    area: u8,
    direction: usize,
    count: u8,
}

fn milliseconds(seconds: &str) -> u64 {
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    assert!(
        fraction.len() <= 3,
        "fixture timestamps have millisecond precision"
    );
    whole.parse::<u64>().unwrap() * 1_000 + format!("{fraction:0<3}").parse::<u64>().unwrap()
}

fn poses() -> Vec<Pose> {
    POSES
        .lines()
        .skip(1)
        .map(|line| {
            let columns: Vec<_> = line.split(',').collect();
            assert_eq!(columns.len(), 9);
            let value = |index: usize| columns[index].parse::<f64>().unwrap();
            let raw = columns[1].parse::<u8>().unwrap() & 15;
            Pose {
                at_ms: milliseconds(columns[0]),
                orientation: Quat::new(value(2), value(3), value(4), value(5))
                    .normalized()
                    .unwrap(),
                status: match raw {
                    2 => PoseStatus::Ok,
                    3 => PoseStatus::Lost,
                    4 => PoseStatus::RecentlyLost,
                    other => PoseStatus::Other(i64::from(other)),
                },
            }
        })
        .collect()
}

fn expected_marks() -> Vec<Mark> {
    MARKS
        .lines()
        .skip(1)
        .map(|line| {
            let columns: Vec<_> = line.split(',').collect();
            assert_eq!(columns.len(), 6);
            Mark {
                at_ms: milliseconds(columns[0]),
                area: columns[1].parse().unwrap(),
                direction: ["up", "down", "left", "right"]
                    .iter()
                    .position(|direction| *direction == columns[2])
                    .unwrap(),
                count: columns[3].parse().unwrap(),
            }
        })
        .collect()
}

fn expected_starts() -> Vec<(u8, u64)> {
    EVENTS
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut columns = line.splitn(3, ',');
            let time = columns.next().unwrap();
            (columns.next() == Some("area_shown")).then(|| {
                (
                    columns.next().unwrap().trim_matches('"').parse().unwrap(),
                    milliseconds(time),
                )
            })
        })
        .collect()
}

struct Replayed {
    marks: Vec<Mark>,
    starts: Vec<(u8, u64)>,
    height_ready: Vec<(u8, u64)>,
    outcomes: [AreaOutcome; 8],
    supplied: usize,
}

fn replay(turn_later_poses_left: bool) -> Replayed {
    let config = SetupConfig::default();
    let poses = poses();
    assert_eq!(poses.len(), 13_433);
    assert!(poses.windows(2).all(|pair| pair[0].at_ms <= pair[1].at_ms));
    let center = poses.iter().find(|pose| pose.at_ms >= CENTER_MS).unwrap();
    let mut scanner = Scanner::new(config.scan, Some(center.orientation)).unwrap();
    // The only external phase time is the documented center/low-intro instant.
    assert!(scanner.start_height_after(
        ScanHeight::Low,
        Duration::from_millis(CENTER_MS),
        Duration::from_millis(config.intro_ms),
    ));
    let mut result = Replayed {
        marks: Vec::new(),
        starts: Vec::new(),
        height_ready: Vec::new(),
        outcomes: [AreaOutcome::Todo; 8],
        supplied: 0,
    };
    let mut high_queued = false;
    let mut rotated = false;
    for pose in poses {
        // The record starts before setup; no pose is selected by a mark or area oracle.
        if pose.at_ms < CENTER_MS {
            continue;
        }
        let at = Duration::from_millis(pose.at_ms);
        let before = scanner.view();
        let orientation = if rotated {
            Quat::yaw(std::f64::consts::FRAC_PI_2) * pose.orientation
        } else {
            pose.orientation
        };
        let update = scanner.observe(at, Some(orientation), pose.status);
        result.supplied += 1;
        if let Some(after) = scanner.view() {
            if update.next_area_started {
                result.starts.push((after.area, pose.at_ms));
            }
            let previous = before
                .filter(|before| before.area == after.area)
                .map_or([0; 4], |before| before.marks);
            let mut added = 0;
            for (direction, previous) in previous.into_iter().enumerate() {
                for count in previous + 1..=after.marks[direction] {
                    result.marks.push(Mark {
                        at_ms: pose.at_ms,
                        area: after.area,
                        direction,
                        count,
                    });
                    added += 1;
                }
            }
            assert_eq!(
                added, update.marks_added,
                "all production mark pulses are recorded"
            );
            if update.height_ready {
                result.height_ready.push((after.area, pose.at_ms));
            }
            if after.area == 0 && after.area_done && turn_later_poses_left {
                rotated = true;
            }
            if after.area == 3 && after.area_done && !high_queued {
                assert!(scanner.start_height_after(
                    ScanHeight::High,
                    at,
                    config.scan.high_next_delay(),
                ));
                high_queued = true;
            }
        }
    }
    assert_eq!(
        result.supplied,
        POSES
            .lines()
            .skip(1)
            .filter(|line| { milliseconds(line.split(',').next().unwrap()) >= CENTER_MS })
            .count()
    );
    result.outcomes = scanner.outcomes();
    result
}

#[test]
fn recorded_hub_poses_complete_all_marks_and_start_each_area_without_oracle_times() {
    let actual = replay(false);
    let expected = expected_marks();
    assert_eq!(expected.len(), 64);
    assert_eq!(actual.marks.len(), 64, "actual marks: {:?}", actual.marks);
    assert_eq!(actual.outcomes, [AreaOutcome::Done; 8]);
    for (index, (actual, expected_mark)) in actual.marks.iter().zip(&expected).enumerate() {
        assert_eq!(
            (actual.area, actual.direction, actual.count),
            (
                expected_mark.area,
                expected_mark.direction,
                expected_mark.count
            ),
            "mark {index}: {actual:?} vs {expected_mark:?}"
        );
        assert!(
            actual.at_ms <= expected_mark.at_ms + 500,
            "mark {index}: {actual:?} vs {expected_mark:?}"
        );
        if index > 0 {
            assert!(
                actual.at_ms > expected[index - 1].at_ms,
                "mark {index} must be in its own recorded swing: {actual:?}"
            );
        }
    }
    let expected_starts = expected_starts();
    assert_eq!(expected_starts.len(), 8);
    assert_eq!(actual.starts.len(), 8, "{:?}", actual.starts);
    for (actual, expected) in actual.starts.iter().zip(expected_starts) {
        assert_eq!(actual.0, expected.0);
        assert!(
            actual.1.abs_diff(expected.1) <= 500,
            "area {}: {} vs {}",
            actual.0,
            actual.1,
            expected.1
        );
    }
    assert_eq!(actual.height_ready.len(), 2);
    assert!(matches!(actual.height_ready[0], (0, 61_200..=62_200)));
    assert!(matches!(actual.height_ready[1], (4, 158_100..=159_100)));
    println!(
        "{} poses after centering; area starts {:?}; first-direction sets {:?}; mark times {:?}",
        actual.supplied,
        actual.starts,
        actual.height_ready,
        actual
            .marks
            .iter()
            .map(|mark| mark.at_ms)
            .collect::<Vec<_>>()
    );
}

#[test]
fn continuing_the_recorded_swings_without_turning_does_not_start_the_next_area() {
    let actual = replay(true);
    assert_eq!(actual.starts.first().map(|entry| entry.0), Some(0));
    let started = actual.starts.iter().find(|entry| entry.0 == 1).unwrap();
    assert!((96_200..=97_200).contains(&started.1), "{started:?}");
    assert!(
        actual
            .marks
            .iter()
            .filter(|mark| mark.area > 0)
            .all(|mark| mark.at_ms >= 96_000)
    );
    let first = actual.marks.iter().find(|mark| mark.area == 1).unwrap();
    assert_eq!(
        first.direction, 0,
        "the first new swing is up, not a turn mistaken for a mark"
    );
    println!(
        "without turning: area 1 starts {}ms; first mark {first:?}",
        started.1
    );
}
