//! Recorded variations in setup: delayed turns, extra swings, and tracking recovery.

use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_space::Quat;

use super::{AreaQuality, ScanHeight, ScanSettings, ScanUpdate, Scanner, TurnDirection};
use crate::setup::{AreaOutcome, SetupConfig};

const POSES: &str =
    include_str!("../../../../../tests/fixtures/dongle/hub-setup-2026-12-05-varied/host-pose.csv");
const AREAS: &str =
    include_str!("../../../../../tests/fixtures/dongle/hub-setup-2026-12-05-varied/areas.csv");
const MARKS: &str =
    include_str!("../../../../../tests/fixtures/dongle/hub-setup-2026-12-05-varied/marks.csv");
const EVENTS: &str =
    include_str!("../../../../../tests/fixtures/dongle/hub-setup-2026-12-05-varied/events.csv");

#[derive(Clone, Copy)]
struct Pose {
    at_ms: u64,
    orientation: Quat,
    status: PoseStatus,
}

#[derive(Clone, Copy, Debug)]
struct Area {
    attempt: u8,
    index: u8,
    dots_ms: u64,
    end_ms: u64,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at_ms: u64,
    attempt: u8,
    area: u8,
    direction: usize,
    count: u8,
    at_recovery: bool,
}

fn milliseconds(seconds: &str) -> u64 {
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    assert!(
        fraction.len() <= 3,
        "fixture times have millisecond precision"
    );
    whole.parse::<u64>().unwrap() * 1_000 + format!("{fraction:0<3}").parse::<u64>().unwrap()
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

struct Fixture {
    poses: Vec<Pose>,
    areas: Vec<Area>,
    marks: Vec<Mark>,
    centers_ms: [u64; 2],
}

impl Fixture {
    fn read() -> Self {
        let poses: Vec<_> = POSES
            .lines()
            .skip(1)
            .map(|line| {
                let columns: Vec<_> = line.split(',').collect();
                assert_eq!(columns.len(), 9);
                let value = |index: usize| columns[index].parse::<f64>().unwrap();
                Pose {
                    at_ms: milliseconds(columns[0]),
                    orientation: Quat::new(value(2), value(3), value(4), value(5))
                        .normalized()
                        .unwrap(),
                    status: match columns[1].parse::<u8>().unwrap() & 15 {
                        2 => PoseStatus::Ok,
                        3 => PoseStatus::Lost,
                        4 => PoseStatus::RecentlyLost,
                        other => PoseStatus::Other(i64::from(other)),
                    },
                }
            })
            .collect();
        assert_eq!(poses.len(), 24_147);
        assert!(poses.windows(2).all(|pair| pair[0].at_ms <= pair[1].at_ms));
        let areas: Vec<_> = AREAS
            .lines()
            .skip(1)
            .map(|line| {
                let columns: Vec<_> = line.split(',').collect();
                assert_eq!(columns.len(), 7);
                Area {
                    attempt: columns[0].parse().unwrap(),
                    index: columns[1].parse().unwrap(),
                    dots_ms: milliseconds(columns[3]),
                    end_ms: milliseconds(columns[4]),
                }
            })
            .collect();
        assert_eq!(areas.len(), 10);
        let marks: Vec<_> = MARKS
            .lines()
            .skip(1)
            .map(|line| {
                let columns: Vec<_> = line.split(',').collect();
                assert_eq!(columns.len(), 8);
                Mark {
                    at_ms: milliseconds(columns[0]),
                    attempt: columns[1].parse().unwrap(),
                    area: columns[2].parse().unwrap(),
                    direction: ["up", "down", "left", "right"]
                        .iter()
                        .position(|direction| *direction == columns[3])
                        .unwrap(),
                    count: columns[4].parse().unwrap(),
                    at_recovery: columns[7] == "at_recovery",
                }
            })
            .collect();
        assert_eq!(marks.len(), 79);
        let buttons: Vec<_> = EVENTS
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut columns = line.splitn(3, ',');
                let at = columns.next().unwrap();
                (columns.next() == Some("host_button")).then(|| milliseconds(at))
            })
            .collect();
        assert_eq!(buttons.len(), 4);
        Self {
            poses,
            areas,
            marks,
            centers_ms: [buttons[1], buttons[3]],
        }
    }

    fn center(&self, attempt: u8) -> Quat {
        self.poses
            .iter()
            .find(|pose| pose.at_ms >= self.centers_ms[usize::from(attempt - 1)])
            .unwrap()
            .orientation
    }

    fn isolated_area(&self, area: Area) -> Trace {
        // Each requested area is an independent scan, as specified in #607.
        // Its front comes from the center-button pose and exact quarter turns;
        // neither the PM's measured front_yaw nor the first swing is a calibration.
        let center = Quat::yaw(-f64::from(area.index % 4) * std::f64::consts::FRAC_PI_2)
            * self.center(area.attempt);
        let mut scanner = Scanner::new(SetupConfig::default().scan, Some(center)).unwrap();
        // A fresh Scanner admits only Low; High requires a completed low scan.
        // Use the shared counter's local area 0 for every independent window,
        // including high recordings, rather than manufacturing earlier marks.
        assert!(scanner.start_height(ScanHeight::Low, ms(area.dots_ms)));
        let mut trace = Trace::default();
        let mut previous = PoseStatus::Ok;
        for pose in self
            .poses
            .iter()
            .filter(|pose| (area.dots_ms..=area.end_ms).contains(&pose.at_ms))
        {
            trace.observe(&mut scanner, *pose);
            if previous != PoseStatus::Ok && pose.status == PoseStatus::Ok {
                trace.recoveries.push(Recovery {
                    at_ms: pose.at_ms,
                    armed: scanner.view().unwrap().armed,
                });
            }
            previous = pose.status;
        }
        trace.outcomes = scanner.outcomes();
        trace
    }

    fn second_attempt(&self) -> Trace {
        let config = SetupConfig::default();
        let center_ms = self.centers_ms[1];
        let mut scanner = Scanner::new(config.scan, Some(self.center(2))).unwrap();
        assert!(scanner.start_height_after(ScanHeight::Low, ms(center_ms), ms(config.intro_ms),));
        let mut trace = Trace::default();
        let mut high_queued = false;
        for pose in self.poses.iter().filter(|pose| pose.at_ms >= center_ms) {
            trace.observe(&mut scanner, *pose);
            if !high_queued
                && scanner
                    .view()
                    .is_some_and(|view| view.area == 3 && view.area_done)
            {
                assert!(scanner.start_height_after(
                    ScanHeight::High,
                    ms(pose.at_ms),
                    config.scan.high_next_delay(),
                ));
                high_queued = true;
            }
        }
        assert_eq!(
            trace.supplied,
            self.poses
                .iter()
                .filter(|pose| pose.at_ms >= center_ms)
                .count()
        );
        trace.outcomes = scanner.outcomes();
        trace
    }

    fn independent_transition(&self, next: u8, direction: Option<TurnDirection>) -> Admission {
        let config = SetupConfig::default().scan;
        let previous = next - 1;
        let previous_marks: Vec<_> = self
            .marks
            .iter()
            .filter(|mark| mark.attempt == 2 && mark.area == previous)
            .collect();
        assert_eq!(previous_marks.len(), 8);
        // #610: each independent transition assumes the previous area finished
        // at its last Hub mark, including any recovery artifact. This is not a
        // counted swing or an injected completion in the continuous replay.
        let finished_ms = previous_marks.iter().map(|mark| mark.at_ms).max().unwrap();
        let at = ms(finished_ms);
        let mut scanner = Scanner::new(config, Some(self.center(2))).unwrap();
        let mut forward = scanner.center.unwrap().forward;
        for _ in 0..previous % 4 {
            forward = config.left(forward)
                * match direction.unwrap() {
                    TurnDirection::Left => 1.0,
                    TurnDirection::Right => -1.0,
                };
        }
        scanner.now = at;
        scanner.turn_direction = direction;
        scanner.start_area(previous, at, Some(forward));
        scanner.area.as_mut().unwrap().marks = [2; 4];
        scanner.finish_area(
            at,
            AreaQuality::Good,
            AreaOutcome::Done,
            &mut ScanUpdate::default(),
        );
        let minimum = if next == 4 {
            assert!(scanner.start_height_after(ScanHeight::High, at, config.high_next_delay()));
            config.high_next_delay()
        } else {
            config.next_area_delay()
        };
        assert!(!scanner.view().unwrap().armed);
        let delayed_turn = next == 1 || next == 5;
        let mut waiting_after_minimum = 0;
        let mut last_under_sixty_ms = None;
        let mut supplied = 0;
        for pose in self.poses.iter().filter(|pose| pose.at_ms >= finished_ms) {
            supplied += 1;
            let update = scanner.observe(ms(pose.at_ms), Some(pose.orientation), pose.status);
            // Project onto the horizontal plane without applying the admission
            // level tolerance. The last swing may itself briefly exceed 60°;
            // checking every return below 60° also covers the later waiting.
            let facing = config.facing(pose.orientation);
            let horizontal = facing - config.up() * facing.dot(config.up());
            let still_previous = horizontal.norm() > f64::EPSILON
                && forward.dot(horizontal * horizontal.norm().recip()) >= 0.5;
            if delayed_turn && still_previous {
                assert!(
                    !update.next_area_started,
                    "area {next} started before turning"
                );
                last_under_sixty_ms = Some(pose.at_ms);
                if ms(pose.at_ms) >= at + minimum {
                    waiting_after_minimum += 1;
                }
            }
            if update.next_area_started {
                assert_eq!(scanner.view().unwrap().area, next);
                assert!(ms(pose.at_ms) >= at + minimum);
                assert_eq!(
                    supplied,
                    self.poses
                        .iter()
                        .filter(|item| (finished_ms..=pose.at_ms).contains(&item.at_ms))
                        .count(),
                    "every recorded pose from T through admission is supplied"
                );
                return Admission {
                    finished_ms,
                    started_ms: pose.at_ms,
                    direction: scanner.turn_direction().unwrap(),
                    waiting_after_minimum,
                    last_under_sixty_ms,
                };
            }
            assert_eq!(
                update.marks_added, 0,
                "a finished area cannot count more marks"
            );
        }
        panic!("area {next} was never admitted after T={finished_ms}");
    }
}

#[derive(Debug)]
struct Admission {
    finished_ms: u64,
    started_ms: u64,
    direction: TurnDirection,
    waiting_after_minimum: usize,
    last_under_sixty_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct Counted {
    at_ms: u64,
    area: u8,
    direction: usize,
    count: u8,
}

#[derive(Debug)]
struct Recovery {
    at_ms: u64,
    armed: bool,
}

#[derive(Default)]
struct Trace {
    marks: Vec<Counted>,
    starts: Vec<(u8, u64)>,
    finished: Vec<(u8, u64, [u8; 4])>,
    recoveries: Vec<Recovery>,
    outcomes: [AreaOutcome; 8],
    supplied: usize,
}

impl Trace {
    fn observe(&mut self, scanner: &mut Scanner, pose: Pose) {
        let before = scanner.view();
        let update = scanner.observe(ms(pose.at_ms), Some(pose.orientation), pose.status);
        self.supplied += 1;
        if let Some(after) = scanner.view() {
            if update.next_area_started {
                self.starts.push((after.area, pose.at_ms));
            }
            let previous = before
                .filter(|before| before.area == after.area)
                .map_or([0; 4], |before| before.marks);
            let mut added = 0;
            for (direction, previous) in previous.into_iter().enumerate() {
                for count in previous + 1..=after.marks[direction] {
                    self.marks.push(Counted {
                        at_ms: pose.at_ms,
                        area: after.area,
                        direction,
                        count,
                    });
                    added += 1;
                }
            }
            assert_eq!(added, update.marks_added, "all mark pulses are recorded");
            if update.area_finished.is_some() {
                self.finished.push((after.area, pose.at_ms, after.marks));
            }
        }
    }
}

#[test]
fn unlost_areas_count_each_recorded_direction_by_its_deadline() {
    let fixture = Fixture::read();
    let mut checked = 0;
    for area in fixture.areas.iter().copied().filter(|area| {
        (area.attempt == 1 && area.index == 0)
            || (area.attempt == 2 && [0, 1, 2, 5, 7].contains(&area.index))
    }) {
        let actual = fixture.isolated_area(area);
        let expected: Vec<_> = fixture
            .marks
            .iter()
            .filter(|mark| mark.attempt == area.attempt && mark.area == area.index)
            .collect();
        assert_eq!(expected.len(), 8);
        assert!(expected.iter().all(|mark| !mark.at_recovery));
        for expected in expected {
            // A half-return may legitimately count a swing VIVE Hub ignored.
            // Match the per-direction count; do not demand Hub's whole ordering.
            let counted = actual
                .marks
                .iter()
                .find(|mark| mark.direction == expected.direction && mark.count == expected.count)
                .unwrap_or_else(|| panic!("missing {expected:?}; actual {:?}", actual.marks));
            assert!(
                counted.at_ms <= expected.at_ms + 500,
                "late {expected:?}: {counted:?}"
            );
            checked += 1;
        }
        assert_eq!(actual.outcomes[0], AreaOutcome::Done, "{area:?}");
        println!("isolated {area:?}: {:?}", actual.marks);
    }
    assert_eq!(checked, 48);
}

#[test]
fn the_five_recovery_artifacts_do_not_count_as_new_swings() {
    let fixture = Fixture::read();
    let artifacts: Vec<_> = fixture
        .marks
        .iter()
        .filter(|mark| mark.at_recovery)
        .collect();
    assert_eq!(artifacts.len(), 5);
    for artifact in artifacts {
        let area = fixture
            .areas
            .iter()
            .find(|area| area.attempt == artifact.attempt && area.index == artifact.area)
            .unwrap();
        let actual = fixture.isolated_area(*area);
        let recovered = actual
            .recoveries
            .iter()
            .rev()
            .find(|recovery| recovery.at_ms <= artifact.at_ms)
            .unwrap();
        assert!(artifact.at_ms - recovered.at_ms <= 500, "{recovered:?}");
        assert!(!recovered.armed, "the recovery is still away from neutral");
        assert!(
            actual
                .marks
                .iter()
                .all(|mark| { !(recovered.at_ms..=artifact.at_ms + 500).contains(&mark.at_ms) }),
            "recovery artifact {artifact:?}: {:?}",
            actual.marks
        );
        println!("rejected {artifact:?}; recovered {recovered:?}");
    }
}

#[test]
fn seven_independent_transitions_wait_for_the_recorded_turns() {
    let fixture = Fixture::read();
    let mut direction = None;
    for next in 1..=7 {
        // None deliberately leaves both first-turn candidates active. Later
        // transitions use the direction the real first admission selected.
        let actual = fixture.independent_transition(next, direction);
        direction = Some(actual.direction);
        let target = fixture
            .areas
            .iter()
            .find(|area| area.attempt == 2 && area.index == next)
            .unwrap();
        if next != 4 {
            assert!(
                actual.started_ms <= target.dots_ms + 500,
                "area {next} late: {actual:?}; Hub dots {}ms",
                target.dots_ms
            );
        }
        if next == 1 || next == 5 {
            assert!(
                actual.waiting_after_minimum > 0,
                "recorded turn was delayed"
            );
            assert!(actual.started_ms > actual.last_under_sixty_ms.unwrap());
        }
        assert_eq!(
            actual.finished_ms,
            [
                216_970, 253_940, 281_770, 317_940, 353_340, 380_240, 436_540
            ][usize::from(next - 1)]
        );
        println!(
            "independent {} -> {next}: {actual:?}; Hub dots {}ms",
            next - 1,
            target.dots_ms
        );
    }
}

#[test]
fn widening_and_lengthening_the_dwell_rejects_the_recorded_unfinished_turns() {
    let fixture = Fixture::read();
    for legacy in [false, true] {
        let settings = if legacy {
            ScanSettings {
                turn_tol_deg: 20.0,
                turn_hold: Duration::from_secs(1),
                ..ScanSettings::default()
            }
        } else {
            ScanSettings::default()
        };
        let config = settings.try_into().unwrap();
        let mut started = Vec::new();
        for next in [1, 2, 3, 5, 6, 7] {
            let previous = next - 1;
            let last_mark = |area| {
                fixture
                    .marks
                    .iter()
                    .filter(|mark| mark.attempt == 2 && mark.area == area)
                    .map(|mark| mark.at_ms)
                    .max()
                    .unwrap()
            };
            let finished = last_mark(previous);
            let end = last_mark(next);
            let mut scanner = Scanner::new(config, Some(fixture.center(2))).unwrap();
            let mut forward = scanner.center.unwrap().forward;
            for _ in 0..previous % 4 {
                forward = config.left(forward) * -1.0;
            }
            scanner.now = ms(finished);
            scanner.turn_direction = (next != 1).then_some(TurnDirection::Right);
            scanner.start_area(previous, ms(finished), Some(forward));
            scanner.area.as_mut().unwrap().marks = [2; 4];
            scanner.finish_area(
                ms(finished),
                AreaQuality::Good,
                AreaOutcome::Done,
                &mut ScanUpdate::default(),
            );
            for pose in fixture
                .poses
                .iter()
                .filter(|pose| (finished..=end).contains(&pose.at_ms))
            {
                let rotate = match next {
                    1 => pose.at_ms >= 223_000,
                    5 => pose.at_ms >= 361_000,
                    _ => true,
                };
                // Do not manufacture a next-area heading by rotating the
                // computer-facing orientation used for tracking recovery.
                let orientation = (pose.status == PoseStatus::Ok).then(|| {
                    if rotate {
                        Quat::yaw(std::f64::consts::FRAC_PI_2) * pose.orientation
                    } else {
                        pose.orientation
                    }
                });
                let update = scanner.observe(ms(pose.at_ms), orientation, pose.status);
                if update.next_area_started {
                    started.push((next, scanner.turn_direction().unwrap()));
                    break;
                }
            }
        }
        assert_eq!(
            started,
            if legacy {
                vec![(1, TurnDirection::Left), (3, TurnDirection::Right)]
            } else {
                Vec::new()
            },
            "legacy={legacy}"
        );
    }
}

#[test]
fn continuous_second_attempt_preserves_scan_invariants() {
    let fixture = Fixture::read();
    let actual = fixture.second_attempt();
    assert_eq!(actual.starts.first().map(|start| start.0), Some(0));
    assert!(
        actual
            .starts
            .windows(2)
            .all(|pair| pair[0].0 + 1 == pair[1].0)
    );
    let mut counts = [[0; 4]; 8];
    for mark in &actual.marks {
        let start = actual
            .starts
            .iter()
            .find(|start| start.0 == mark.area)
            .unwrap();
        assert!(mark.at_ms >= start.1, "no mark before admission: {mark:?}");
        let count = &mut counts[usize::from(mark.area)][mark.direction];
        *count += 1;
        assert_eq!(*count, mark.count, "per-direction counts stay consecutive");
        assert!(*count <= 2, "one direction cannot count three times");
    }
    for artifact in fixture
        .marks
        .iter()
        .filter(|mark| mark.attempt == 2 && mark.at_recovery)
    {
        let recovered_ms = fixture
            .poses
            .windows(2)
            .filter(|pair| pair[0].status != PoseStatus::Ok && pair[1].status == PoseStatus::Ok)
            .map(|pair| pair[1].at_ms)
            .rfind(|at| *at <= artifact.at_ms)
            .unwrap();
        assert!(artifact.at_ms - recovered_ms <= 500);
        assert!(
            actual
                .marks
                .iter()
                .all(|mark| { !(recovered_ms..=artifact.at_ms + 500).contains(&mark.at_ms) }),
            "no recovery artifact in continuous progress: {artifact:?}"
        );
    }
    // #610: this record follows Hub's different recovery counts. Report the
    // uninterrupted result, but never impose Hub's phase times on this flow.
    println!(
        "continuous second attempt: {} poses; starts {:?}; finished {:?}; outcomes {:?}; counts {:?}",
        actual.supplied, actual.starts, actual.finished, actual.outcomes, counts
    );
    for area in fixture.areas.iter().filter(|area| area.attempt == 2) {
        println!(
            "area {}: Hub dots {}ms; OpenUT start {:?}",
            area.index,
            area.dots_ms,
            actual.starts.iter().find(|start| start.0 == area.index)
        );
    }
}
