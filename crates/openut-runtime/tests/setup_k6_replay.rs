//! Every sampled pose from the failed next-area transition, without oracle starts.

use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_runtime::setup::SetupConfig;
use openut_runtime::setup::scan::{
    AreaStartTrigger, ScanHeight, ScanSettings, Scanner, TurnDirection,
};
use openut_space::Quat;

const POSES: &str =
    include_str!("../../../tests/fixtures/dongle/k6-setup-2026-12-06/host-pose.csv");
const EVENTS: &str = include_str!("../../../tests/fixtures/dongle/k6-setup-2026-12-06/events.csv");

#[derive(Clone, Copy)]
struct Pose {
    at_ms: u64,
    status: PoseStatus,
    orientation: Quat,
}

fn milliseconds(seconds: &str) -> u64 {
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    assert!(fraction.len() <= 3, "fixture clock uses milliseconds");
    whole.parse::<u64>().unwrap() * 1_000 + format!("{fraction:0<3}").parse::<u64>().unwrap()
}

fn poses() -> Vec<Pose> {
    POSES
        .lines()
        .skip(1)
        .map(|line| {
            let columns: Vec<_> = line.split(',').collect();
            let value = |index: usize| columns[index].parse::<f64>().unwrap();
            Pose {
                at_ms: milliseconds(columns[0]),
                status: match columns[1].parse::<u8>().unwrap() & 15 {
                    2 => PoseStatus::Ok,
                    3 => PoseStatus::Lost,
                    4 => PoseStatus::RecentlyLost,
                    other => PoseStatus::Other(i64::from(other)),
                },
                orientation: Quat::new(value(2), value(3), value(4), value(5))
                    .normalized()
                    .unwrap(),
            }
        })
        .collect()
}

#[test]
fn a_heading_kept_during_the_recorded_loss_starts_area_two_on_recovery() {
    let poses = poses();
    assert!(poses.windows(2).all(|rows| rows[0].at_ms <= rows[1].at_ms));
    let center = poses
        .iter()
        .find(|pose| pose.at_ms == 116_725)
        .unwrap()
        .orientation;
    let expected: Vec<_> = EVENTS
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut columns = line.splitn(3, ',');
            let at = columns.next().unwrap();
            let kind = columns.next().unwrap();
            let words: Vec<_> = columns
                .next()
                .unwrap()
                .trim_matches('"')
                .split(' ')
                .collect();
            (kind == "mark").then(|| {
                (
                    milliseconds(at),
                    words[1].parse::<u8>().unwrap(),
                    ["up", "down", "left", "right"]
                        .iter()
                        .position(|d| *d == words[2])
                        .unwrap(),
                    words[3].parse::<u8>().unwrap(),
                )
            })
        })
        .collect();
    assert_eq!(expected.len(), 16);
    for settings in [
        ScanSettings::default(),
        ScanSettings {
            turn_tol_deg: 20.0,
            turn_hold: Duration::from_secs(1),
            ..ScanSettings::default()
        },
    ] {
        let mut scanner = Scanner::new(settings.try_into().unwrap(), Some(center)).unwrap();
        assert!(scanner.start_height_after(
            ScanHeight::Low,
            Duration::from_millis(116_729),
            Duration::from_millis(SetupConfig::default().intro_ms),
        ));
        let mut actual = Vec::new();
        let mut kept = Vec::new();
        let mut area_two_start = None;
        let mut area_one_finish = None;
        for pose in poses
            .iter()
            .filter(|pose| (116_729..=208_928).contains(&pose.at_ms))
        {
            let before = scanner.view();
            let update = scanner.observe(
                Duration::from_millis(pose.at_ms),
                Some(pose.orientation),
                pose.status,
            );
            kept.extend(
                update
                    .turns_kept
                    .into_iter()
                    .flatten()
                    .filter(|kept| kept.area == 2),
            );
            if let Some(after) = scanner.view() {
                let previous = before
                    .filter(|before| before.area == after.area)
                    .map_or([0; 4], |view| view.marks);
                for (direction, previous) in previous.into_iter().enumerate() {
                    for count in previous + 1..=after.marks[direction] {
                        actual.push((pose.at_ms, after.area, direction, count));
                    }
                }
                if after.area == 1 && update.area_finished.is_some() {
                    area_one_finish = Some(pose.at_ms);
                }
                if update.next_area_started && after.area == 2 {
                    assert_eq!(area_two_start.replace(pose.at_ms), None);
                    assert_eq!(pose.status, PoseStatus::Ok);
                    assert_eq!(update.entry_trigger, Some(AreaStartTrigger::Kept));
                    assert_eq!(scanner.turn_direction(), Some(TurnDirection::Right));
                    assert!(!after.armed);
                }
                if after.area == 2 {
                    assert_eq!(after.marks, [0; 4], "no swing was performed after recovery");
                }
            }
        }
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.into_iter().zip(&expected) {
            assert_eq!(
                (actual.1, actual.2, actual.3),
                (expected.1, expected.2, expected.3)
            );
            assert!(
                actual.0.abs_diff(expected.0) <= 50,
                "{actual:?} != {expected:?}"
            );
        }
        assert!(area_one_finish.unwrap().abs_diff(174_533) <= 50);
        assert_eq!(area_two_start, Some(182_341));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].candidate, Some(TurnDirection::Right));
        if settings.turn_tol_deg == 25.0 {
            assert!(kept[0].dwell_ms.abs_diff(2_910) <= 50, "{:?}", kept[0]);
            assert!(kept[0].lost_ms.abs_diff(2_500) <= 50, "{:?}", kept[0]);
        }
    }
}
