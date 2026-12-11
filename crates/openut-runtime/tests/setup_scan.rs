use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_runtime::setup::scan::{
    Aim, AreaQuality, ProgressMode, ScanConfig, ScanConfigError, ScanHeight, ScanHint,
    ScanSettings, ScanUpdate, ScanView, Scanner, TurnDirection, reached_direction,
};
use openut_space::{Handedness, Mat3, Quat, SignedAxis, Vec3};

const FRONT: Quat = Quat::IDENTITY;
const UP: usize = 0;
const DOWN: usize = 1;
const LEFT: usize = 2;
const RIGHT: usize = 3;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn assert_vector(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).norm() < 1e-9,
        "{actual:?} != {expected:?}"
    );
}

fn assert_rotation(actual: Quat, expected: Quat) {
    for axis in [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    ] {
        assert_vector(actual.rotate(axis), expected.rotate(axis));
    }
}

// Keep the geometry fixtures explicit about their synthetic camera axis.
fn positive_z_config() -> ScanConfig {
    ScanConfig::try_from(ScanSettings {
        camera_axis: SignedAxis::PosZ,
        ..ScanSettings::default()
    })
    .unwrap()
}

/// A camera looking from +Z toward +X (left) and +Y (up).
fn looking(left_deg: f64, up_deg: f64) -> Quat {
    let (sin, cos) = (-up_deg.to_radians() * 0.5).sin_cos();
    Quat::yaw(left_deg.to_radians()) * Quat::new(cos, sin, 0.0, 0.0)
}

fn aim(heading: f64, direction: usize) -> Quat {
    let (left, up) = [(0.0, 90.0), (0.0, -90.0), (90.0, 0.0), (-90.0, 0.0)][direction];
    looking(heading + left, up)
}

/// Quaternion whose mapped aim is exactly (left, up), including beyond the pole.
fn point(left: f64, up: f64) -> Quat {
    let amplitude = left.hypot(up);
    if amplitude == 0.0 {
        return FRONT;
    }
    let (sin, cos) = (amplitude.to_radians() / 2.0).sin_cos();
    Quat::new(cos, -up / amplitude * sin, left / amplitude * sin, 0.0)
}

struct Trace {
    scan: Scanner,
    at: Duration,
}

impl Trace {
    fn low() -> Self {
        Self::start(positive_z_config(), Some(FRONT))
    }

    fn start(config: ScanConfig, center: Option<Quat>) -> Self {
        let mut scan = Scanner::new(config, center).expect("valid center and settings");
        assert!(scan.start_height(ScanHeight::Low, Duration::ZERO));
        Self {
            scan,
            at: Duration::ZERO,
        }
    }

    fn view(&self) -> ScanView {
        self.scan.view().expect("an area has started")
    }

    fn observe(&mut self, elapsed_ms: u64, orientation: Quat) -> ScanUpdate {
        self.at += ms(elapsed_ms);
        self.scan
            .observe(self.at, Some(orientation), PoseStatus::Ok)
    }

    fn face(&mut self, orientation: Quat) -> ScanUpdate {
        // Allow a half turn without exceeding the default limit of 180°/s.
        self.observe(2_000, orientation)
    }

    fn swing(&mut self, heading: f64, direction: usize) -> ScanUpdate {
        self.face(looking(heading, 0.0));
        let target = aim(heading, direction);
        self.face(target);
        self.observe(200, target)
    }

    fn turn(&mut self, heading: f64) -> ScanUpdate {
        assert!(!self.observe(2_900, looking(heading, 0.0)).next_area_started);
        self.observe(1_500, looking(heading, 0.0))
    }

    fn report(
        &mut self,
        elapsed_ms: u64,
        orientation: Option<Quat>,
        status: PoseStatus,
    ) -> ScanUpdate {
        self.at += ms(elapsed_ms);
        self.scan.observe(self.at, orientation, status)
    }

    fn fill_area(&mut self, heading: f64, last_direction: usize) -> ScanUpdate {
        for round in 0..2 {
            for direction in [UP, DOWN, LEFT, RIGHT] {
                if round == 0 || direction != last_direction {
                    assert_eq!(self.swing(heading, direction).marks_added, 1);
                }
            }
        }
        assert_eq!(self.view().marks.iter().sum::<u8>(), 7);
        let update = self.swing(heading, last_direction);
        assert_eq!(update.marks_added, 1);
        assert!(self.view().area_done);
        assert!(!self.view().armed);
        update
    }
}

#[test]
fn center_requires_a_level_camera() {
    let config = positive_z_config();
    let almost_level = looking(0.0, 24.0);
    let tilted = looking(0.0, 26.0);
    assert!(config.level_ok(almost_level));
    assert!(!config.level_ok(tilted));
    assert!(!config.level_ok(Quat::new(0.0, 0.0, 0.0, 0.0)));
    assert!(Scanner::new(config, Some(almost_level)).is_ok());
    assert!(Scanner::new(config, Some(tilted)).is_err());
}

#[test]
fn the_default_camera_axis_centers_a_tracker_with_its_body_z_pointing_up() {
    let mounted = Quat::yaw(std::f64::consts::PI)
        * Quat::new(
            std::f64::consts::FRAC_1_SQRT_2,
            -std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
        );
    let up = mounted.rotate(openut_space::Vec3::new(0.0, 0.0, 1.0));
    let camera = mounted.rotate(openut_space::Vec3::new(0.0, -1.0, 0.0));
    assert!((up.y - 1.0).abs() < 1e-12);
    assert!((camera.z + 1.0).abs() < 1e-12);
    assert_eq!(ScanSettings::default().camera_axis, SignedAxis::NegY);
    assert!(ScanConfig::default().level_ok(mounted));
    assert!(Scanner::new(ScanConfig::default(), Some(mounted)).is_ok());
    assert!(!positive_z_config().level_ok(mounted));
    assert!(Scanner::new(positive_z_config(), Some(mounted)).is_err());
}

#[test]
fn the_default_negative_y_camera_axis_counts_up_and_down_without_swapping_them() {
    let mounted = Quat::new(
        std::f64::consts::FRAC_1_SQRT_2,
        -std::f64::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
    );
    let mut trace = Trace::start(ScanConfig::default(), Some(mounted));
    for (direction, up_deg, expected) in [(UP, 90.0, [1, 0, 0, 0]), (DOWN, -90.0, [1, 1, 0, 0])] {
        trace.face(mounted);
        let vertical = looking(0.0, up_deg) * mounted;
        let facing = vertical.rotate(openut_space::Vec3::new(0.0, -1.0, 0.0));
        assert!((facing.y - up_deg.signum()).abs() < 1e-12);
        trace.face(vertical);
        assert_eq!(trace.observe(200, vertical).marks_added, 1);
        assert_eq!(trace.view().marks, expected);
        assert_eq!(trace.view().marks[direction], 1);
    }
}

#[test]
fn directional_thresholds_and_hold_count_once_without_an_upper_circle() {
    for (direction, too_shallow, reached) in [
        (UP, point(0.0, 39.0), point(0.0, 41.0)),
        (DOWN, point(0.0, -24.0), point(0.0, -26.0)),
        (LEFT, point(44.0, 0.0), point(46.0, 0.0)),
        (RIGHT, point(-44.0, 0.0), point(-46.0, 0.0)),
    ] {
        let mut trace = Trace::low();
        trace.face(too_shallow);
        assert!(trace.view().armed);
        assert_eq!(trace.observe(500, too_shallow).marks_added, 0);
        trace.face(reached);
        assert_eq!(trace.observe(199, reached).marks_added, 0);
        assert_eq!(trace.observe(1, reached).marks_added, 1);
        assert_eq!(trace.view().marks[direction], 1);
        assert!(!trace.view().armed);
        assert_eq!(trace.observe(3_000, reached).marks_added, 0);
    }
    let mut trace = Trace::low();
    trace.face(FRONT);
    trace.face(point(0.0, 120.0));
    assert_eq!(trace.observe(200, point(0.0, 120.0)).marks_added, 1);
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);
}

#[test]
fn dominant_component_and_ties_use_the_same_public_reach_rule_as_the_ui() {
    let angles = positive_z_config().reach_angles();
    for (x, y, expected) in [
        (50.0, 42.0, Some(LEFT)),
        (45.0, 45.0, Some(UP)),
        (45.0, -45.0, Some(DOWN)),
        (-45.0, 45.0, Some(UP)),
        (-45.0, -45.0, Some(DOWN)),
        (0.0, 40.0, Some(UP)),
        (0.0, -25.0, Some(DOWN)),
        (45.0, 0.0, Some(LEFT)),
        (-45.0, 0.0, Some(RIGHT)),
        (44.0, 39.0, None),
    ] {
        assert_eq!(reached_direction(Some(Aim { x, y }), angles), expected);
    }
    assert_eq!(reached_direction(None, angles), None);
    assert_eq!(
        reached_direction(
            Some(Aim {
                x: f64::NAN,
                y: 80.0
            }),
            angles
        ),
        None
    );
    let mut trace = Trace::low();
    trace.face(FRONT);
    trace.face(point(50.0, 42.0));
    assert_eq!(trace.observe(200, point(50.0, 42.0)).marks_added, 1);
    assert_eq!(trace.view().marks, [0, 0, 1, 0]);
}

#[test]
fn same_direction_needs_its_half_threshold_release() {
    let mut trace = Trace::low();
    trace.face(FRONT);
    trace.face(point(0.0, 45.0));
    assert_eq!(trace.observe(200, point(0.0, 45.0)).marks_added, 1);
    trace.face(point(0.0, 25.0));
    assert!(!trace.view().armed);
    trace.face(point(0.0, 45.0));
    assert_eq!(trace.observe(500, point(0.0, 45.0)).marks_added, 0);
    trace.face(point(0.0, 20.0001));
    assert!(!trace.view().armed);
    trace.face(point(0.0, 20.0));
    assert!(trace.view().armed);
    trace.face(point(0.0, 45.0));
    assert_eq!(trace.observe(200, point(0.0, 45.0)).marks_added, 1);
}

#[test]
fn adjacent_direction_waits_for_last_component_to_release_and_an_arc_needs_no_front() {
    let mut trace = Trace::low();
    assert_eq!(trace.swing(0.0, UP).marks_added, 1);
    trace.face(point(50.0, 30.0));
    assert!(!trace.view().armed);
    assert_eq!(trace.observe(500, point(50.0, 30.0)).marks_added, 0);
    trace.face(point(50.0, 15.0));
    assert!(trace.view().armed);
    assert_eq!(trace.observe(200, point(50.0, 15.0)).marks_added, 1);
    assert_eq!(trace.view().marks, [1, 0, 1, 0]);

    let mut trace = Trace::low();
    assert_eq!(trace.swing(0.0, RIGHT).marks_added, 1);
    trace.face(point(-20.0, 23.0));
    assert!(trace.view().armed);
    trace.face(point(-5.0, 45.0));
    assert_eq!(trace.observe(200, point(-5.0, 45.0)).marks_added, 1);
    assert_eq!(trace.view().marks, [1, 0, 0, 1]);
}

#[test]
fn next_area_needs_minimum_delay_and_heading_hold_but_no_front_return() {
    let mut trace = Trace::low();
    assert_eq!(
        trace.fill_area(0.0, RIGHT).area_finished,
        Some(AreaQuality::Good)
    );
    let finished = trace.at;
    let basis = trace.scan.area_direction();
    assert!(!trace.observe(2_899, looking(-90.0, 0.0)).next_area_started);
    assert_eq!(trace.scan.area_direction(), basis);
    assert_eq!(trace.scan.turn_direction(), None);
    assert!(!trace.observe(1_500, looking(-90.0, 0.0)).next_area_started);
    assert_eq!(trace.at - finished, ms(4_399));
    assert!(trace.observe(1, looking(-90.0, 0.0)).next_area_started);
    assert_eq!(trace.view().area, 1);
    assert!(trace.view().armed);
    assert_eq!(trace.view().marks, [0; 4]);
    assert_eq!(trace.scan.turn_direction(), Some(TurnDirection::Right));
    assert!(!trace.scan.tick(trace.at).next_area_started);
}

#[test]
fn heading_hold_resets_on_heading_level_and_unusable_status_boundaries() {
    for interrupted in [
        (looking(-64.0, 0.0), PoseStatus::Ok),
        (looking(-90.0, 26.0), PoseStatus::Ok),
        (looking(-90.0, 0.0), PoseStatus::Other(1)),
    ] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        trace.observe(4_400, FRONT);
        let valid = looking(-66.0, 25.0);
        assert!(!trace.observe(1, valid).next_area_started);
        assert!(!trace.observe(1_400, valid).next_area_started);
        trace.at += ms(1);
        assert!(
            !trace
                .scan
                .observe(trace.at, Some(interrupted.0), interrupted.1)
                .next_area_started
        );
        assert!(!trace.observe(1, valid).next_area_started);
        assert!(!trace.observe(1_499, valid).next_area_started);
        assert!(trace.observe(1, valid).next_area_started);
    }
}

#[test]
fn heading_defaults_require_twenty_five_degrees_and_fifteen_hundred_milliseconds() {
    assert_eq!(ScanSettings::default().turn_tol_deg, 25.0);
    assert_eq!(ScanSettings::default().turn_hold, ms(1_500));
    for (heading, elevation) in [(-66.0, 25.0), (-90.0, -25.0), (66.0, 25.0)] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        trace.observe(4_400, FRONT);
        let inside = looking(heading, elevation);
        assert!(!trace.observe(1, inside).next_area_started);
        assert!(!trace.observe(1_499, inside).next_area_started);
        assert!(trace.observe(1, inside).next_area_started);
    }
    for outside in [looking(-64.0, 0.0), looking(-90.0, 26.0)] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        trace.observe(4_400, FRONT);
        let inside = looking(-66.0, 25.0);
        assert!(!trace.observe(1, inside).next_area_started);
        assert!(!trace.observe(1_400, inside).next_area_started);
        assert!(!trace.observe(1, outside).next_area_started);
        assert!(!trace.observe(2_000, outside).next_area_started);
        assert!(!trace.observe(1, inside).next_area_started);
        assert!(!trace.observe(1_499, inside).next_area_started);
        assert!(trace.observe(1, inside).next_area_started);
    }
}

#[test]
fn explicit_legacy_heading_settings_keep_twenty_degrees_and_one_second() {
    let config = ScanConfig::try_from(ScanSettings {
        camera_axis: SignedAxis::PosZ,
        turn_tol_deg: 20.0,
        turn_hold: ms(1_000),
        ..ScanSettings::default()
    })
    .unwrap();
    let mut trace = Trace::start(config, Some(FRONT));
    trace.fill_area(0.0, UP);
    trace.observe(4_400, FRONT);
    let inside = looking(-71.0, 25.0);
    assert!(!trace.observe(1, inside).next_area_started);
    assert!(!trace.observe(900, inside).next_area_started);
    assert!(!trace.observe(1, looking(-69.0, 0.0)).next_area_started);
    assert!(!trace.observe(1, inside).next_area_started);
    assert!(!trace.observe(999, inside).next_area_started);
    assert!(trace.observe(1, inside).next_area_started);
}

#[test]
fn usable_lost_headings_continue_the_dwell_but_missing_quaternions_restart_it() {
    for loss in [PoseStatus::Lost, PoseStatus::RecentlyLost] {
        for missing in [false, true] {
            let mut trace = Trace::low();
            trace.fill_area(0.0, UP);
            trace.observe(4_400, FRONT);
            let next = looking(-90.0, 0.0);
            assert!(!trace.observe(1, next).next_area_started);
            assert!(!trace.observe(300, next).next_area_started);
            let lost_orientation = (!missing).then_some(next);
            assert!(!trace.report(0, lost_orientation, loss).next_area_started);
            let lost = trace.report(1_300, lost_orientation, loss);
            assert!(!lost.next_area_started);
            assert_eq!(lost.marks_added, 0);
            assert!(!trace.scan.tick(trace.at).next_area_started);
            let recovered = trace.report(0, Some(next), PoseStatus::Ok);
            assert_eq!(recovered.next_area_started, !missing);
            if missing {
                assert!(!trace.observe(1_499, next).next_area_started);
                assert!(trace.observe(1, next).next_area_started);
            }
            assert_eq!(trace.view().area, 1);
            assert_eq!(trace.view().marks, [0; 4]);
        }
    }
}

#[test]
fn an_area_never_starts_or_counts_while_tracking_is_lost() {
    for loss in [PoseStatus::Lost, PoseStatus::RecentlyLost] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        let next = looking(-90.0, 0.0);
        assert!(!trace.report(1, Some(next), loss).next_area_started);
        let waiting = trace.report(10_000, Some(next), loss);
        assert!(!waiting.next_area_started);
        assert_eq!(waiting.marks_added, 0);
        assert!(!trace.scan.tick(trace.at + ms(1)).next_area_started);
        trace.at += ms(1);
        assert_eq!(trace.view().area, 0);
        assert!(
            trace
                .report(1, Some(next), PoseStatus::Ok)
                .next_area_started
        );
        assert_eq!(trace.view().marks, [0; 4]);
    }
}

#[test]
fn an_announced_loss_keeps_a_completed_turn_until_tracking_and_the_minimum_return() {
    for recovered_after_minimum in [false, true] {
        for unusable_exit in [false, true] {
            let mut trace = Trace::low();
            trace.fill_area(0.0, UP);
            let finished = trace.at;
            let next = looking(-90.0, 0.0);
            assert!(!trace.observe(100, next).next_area_started);
            assert!(!trace.observe(300, next).next_area_started);
            assert!(
                !trace
                    .report(0, Some(next), PoseStatus::RecentlyLost)
                    .next_area_started
            );
            assert!(
                !trace
                    .report(1_300, Some(next), PoseStatus::RecentlyLost)
                    .next_area_started
            );
            assert!(
                !trace
                    .report(
                        100,
                        (!unusable_exit).then_some(FRONT),
                        PoseStatus::RecentlyLost,
                    )
                    .next_area_started
            );
            let recovery_ms = if recovered_after_minimum {
                5_000
            } else {
                3_000
            };
            let gap = (finished + ms(recovery_ms) - trace.at)
                .as_millis()
                .try_into()
                .unwrap();
            assert_eq!(
                trace
                    .report(gap, Some(FRONT), PoseStatus::Ok)
                    .next_area_started,
                recovered_after_minimum
            );
            if !recovered_after_minimum {
                assert!(!trace.scan.tick(finished + ms(4_399)).next_area_started);
                assert!(trace.scan.tick(finished + ms(4_400)).next_area_started);
                trace.at = finished + ms(4_400);
            }
            assert_eq!(trace.view().area, 1);
            assert_eq!(trace.scan.turn_direction(), Some(TurnDirection::Right));
            assert!(!trace.view().armed);
            assert_eq!(trace.view().marks, [0; 4]);
        }
    }
}

#[test]
fn tracking_exits_short_losses_and_incomplete_lost_turns_are_not_kept() {
    for case in 0..3 {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        let finished = trace.at;
        let next = looking(-90.0, 0.0);
        match case {
            0 => {
                trace.observe(100, next);
                trace.observe(1_600, next);
                assert!(!trace.observe(100, FRONT).next_area_started);
            }
            1 => {
                trace.observe(100, next);
                trace.report(1_200, Some(next), PoseStatus::RecentlyLost);
                assert!(
                    !trace
                        .report(400, Some(FRONT), PoseStatus::RecentlyLost)
                        .next_area_started
                );
            }
            2 => {
                trace.report(100, Some(next), PoseStatus::RecentlyLost);
                assert!(
                    !trace
                        .report(1_400, Some(FRONT), PoseStatus::RecentlyLost)
                        .next_area_started
                );
            }
            _ => unreachable!(),
        }
        let gap = (finished + ms(5_000) - trace.at)
            .as_millis()
            .try_into()
            .unwrap();
        assert!(
            !trace
                .report(gap, Some(FRONT), PoseStatus::Ok)
                .next_area_started
        );
        assert!(!trace.scan.tick(trace.at + ms(1)).next_area_started);
        trace.at += ms(1);
        assert_eq!(trace.view().area, 0);
        assert!(!trace.observe(1, next).next_area_started);
        assert!(!trace.observe(1_499, next).next_area_started);
        assert!(trace.observe(1, next).next_area_started);
    }
}

#[test]
fn the_first_completed_kept_candidate_selects_either_turn_direction() {
    for (first, expected) in [(90.0, TurnDirection::Left), (-90.0, TurnDirection::Right)] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, UP);
        let finished = trace.at;
        let first_pose = looking(first, 0.0);
        let second_pose = looking(-first, 0.0);
        trace.observe(100, first_pose);
        trace.report(300, Some(first_pose), PoseStatus::RecentlyLost);
        trace.report(1_300, Some(first_pose), PoseStatus::RecentlyLost);
        trace.report(100, Some(second_pose), PoseStatus::RecentlyLost);
        trace.report(1_600, Some(second_pose), PoseStatus::RecentlyLost);
        trace.report(100, Some(FRONT), PoseStatus::RecentlyLost);
        assert_eq!(trace.scan.turn_direction(), None);
        let gap = (finished + ms(5_000) - trace.at)
            .as_millis()
            .try_into()
            .unwrap();
        assert!(
            trace
                .report(gap, Some(FRONT), PoseStatus::Ok)
                .next_area_started
        );
        assert_eq!(trace.scan.turn_direction(), Some(expected));
        assert!(!trace.view().armed);
        assert_eq!(trace.view().marks, [0; 4]);
    }
}

#[test]
fn low_intro_completes_its_heading_during_loss_but_waits_for_tracking() {
    let mut scan = Scanner::new(positive_z_config(), Some(FRONT)).unwrap();
    assert!(scan.start_height_after(ScanHeight::Low, Duration::ZERO, ms(4_000)));
    scan.observe(Duration::ZERO, Some(FRONT), PoseStatus::Ok);
    assert!(
        !scan
            .observe(ms(300), Some(FRONT), PoseStatus::RecentlyLost)
            .next_area_started
    );
    assert!(
        !scan
            .observe(ms(1_600), Some(FRONT), PoseStatus::RecentlyLost)
            .next_area_started
    );
    assert!(!scan.tick(ms(4_000)).next_area_started);
    assert!(scan.view().is_none());
    assert!(
        scan.observe(ms(4_001), Some(FRONT), PoseStatus::Ok)
            .next_area_started
    );
    assert_eq!(scan.view().unwrap().area, 0);
    assert_eq!(scan.view().unwrap().marks, [0; 4]);
}

#[test]
fn high_intro_uses_lost_heading_and_forgets_the_kept_turn_after_entry() {
    let mut trace = Trace::low();
    for area in 0..4 {
        let heading = f64::from(area) * 90.0;
        trace.fill_area(heading, UP);
        if area < 3 {
            assert!(trace.turn(heading + 90.0).next_area_started);
        }
    }
    let finished = trace.at;
    assert!(
        trace
            .scan
            .start_height_after(ScanHeight::High, finished, ms(4_900))
    );
    trace.observe(100, FRONT);
    trace.report(300, Some(FRONT), PoseStatus::RecentlyLost);
    trace.report(1_300, Some(FRONT), PoseStatus::RecentlyLost);
    trace.report(100, Some(looking(90.0, 0.0)), PoseStatus::RecentlyLost);
    assert!(!trace.scan.tick(finished + ms(4_900)).next_area_started);
    let gap = (finished + ms(4_901) - trace.at)
        .as_millis()
        .try_into()
        .unwrap();
    assert!(
        trace
            .report(gap, Some(FRONT), PoseStatus::Ok)
            .next_area_started
    );
    assert_eq!(trace.view().area, 4);
    trace.fill_area(0.0, RIGHT);
    assert!(!trace.observe(4_400, FRONT).next_area_started);
    assert_eq!(trace.view().area, 4);
    assert!(trace.turn(90.0).next_area_started);
    assert_eq!(trace.view().area, 5);
}

#[test]
fn finished_area_has_no_timeout_and_does_not_count_while_waiting_for_a_turn() {
    let mut trace = Trace::low();
    trace.fill_area(0.0, RIGHT);
    let metrics = trace.scan.metrics();
    for orientation in [FRONT, looking(-64.0, 0.0), point(0.0, 60.0), FRONT] {
        assert_eq!(trace.observe(61_000, orientation), ScanUpdate::default());
        assert_eq!(trace.view().area, 0);
        assert_eq!(trace.view().marks, [2; 4]);
        assert_eq!(trace.scan.metrics(), metrics);
    }
}

#[test]
fn first_heading_selects_turn_direction_only_when_the_area_actually_starts() {
    for (degrees, name) in [(90.0, TurnDirection::Left), (-90.0, TurnDirection::Right)] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, RIGHT);
        let basis = trace.scan.area_direction();
        trace.observe(2_000, looking(degrees, 0.0));
        assert_eq!(trace.scan.turn_direction(), None);
        assert_eq!(trace.scan.area_direction(), basis);
        let point = trace.view().aim.unwrap();
        assert!((point.x - degrees).abs() < 1e-9);
        assert!(
            !trace
                .observe(1_000, looking(degrees, 0.0))
                .next_area_started
        );
        assert!(
            trace
                .observe(1_400, looking(degrees, 0.0))
                .next_area_started
        );
        assert_eq!(trace.scan.turn_direction(), Some(name));
        assert!(trace.view().aim.unwrap().x.abs() < 1e-9);
        for area in 1..4 {
            trace.fill_area(degrees * f64::from(area), RIGHT);
            if area < 3 {
                assert!(trace.turn(degrees * f64::from(area + 1)).next_area_started);
            }
        }
        assert!(trace.scan.start_height(ScanHeight::High, trace.at));
        trace.fill_area(0.0, RIGHT);
        assert!(trace.turn(degrees).next_area_started);
        assert_eq!(trace.scan.turn_direction(), Some(name));
        assert_eq!(trace.view().area, 5);
    }
}

#[test]
fn low_intro_and_high_intro_wait_for_their_own_minimum_and_facing_hold() {
    let config = positive_z_config();
    let mut scan = Scanner::new(config, Some(FRONT)).unwrap();
    assert!(scan.start_height_after(ScanHeight::Low, Duration::ZERO, ms(4_000)));
    scan.observe(Duration::ZERO, Some(looking(26.0, 0.0)), PoseStatus::Ok);
    assert!(!scan.tick(ms(4_000)).next_area_started);
    assert!(scan.view().is_none());
    assert!(
        !scan
            .observe(ms(4_001), Some(looking(24.0, 24.0)), PoseStatus::Ok)
            .next_area_started
    );
    assert!(!scan.tick(ms(5_500)).next_area_started);
    assert!(scan.tick(ms(5_501)).next_area_started);
    assert_eq!(scan.view().unwrap().area, 0);
    assert!(scan.view().unwrap().armed);
    let mut trace = Trace {
        scan,
        at: ms(5_501),
    };
    for area in 0_u8..4 {
        let heading = -90.0 * f64::from(area);
        trace.fill_area(heading, RIGHT);
        if area < 3 {
            assert!(trace.turn(heading - 90.0).next_area_started);
        }
    }
    let finished = trace.at;
    assert!(
        trace
            .scan
            .start_height_after(ScanHeight::High, finished, config.high_next_delay())
    );
    assert_eq!(trace.view().area, 3);
    assert!(!trace.observe(3_400, FRONT).next_area_started);
    assert!(!trace.observe(1_000, FRONT).next_area_started);
    assert_eq!(trace.at - finished, ms(4_400));
    assert!(!trace.observe(499, FRONT).next_area_started);
    assert!(trace.observe(1, FRONT).next_area_started);
    assert_eq!(trace.view().area, 4);
    assert!(trace.view().armed);
}

#[test]
fn entry_at_down_threshold_stays_disarmed_until_no_direction_is_reached() {
    let mut scan = Scanner::new(positive_z_config(), Some(FRONT)).unwrap();
    scan.start_height_after(ScanHeight::Low, Duration::ZERO, ms(4_000));
    scan.observe(Duration::ZERO, Some(looking(0.0, -25.0)), PoseStatus::Ok);
    assert!(
        scan.observe(ms(4_000), Some(looking(0.0, -25.0)), PoseStatus::Ok)
            .next_area_started
    );
    assert!(!scan.view().unwrap().armed);
    assert_eq!(
        scan.observe(ms(4_500), Some(looking(0.0, -25.0)), PoseStatus::Ok)
            .marks_added,
        0
    );
    scan.observe(ms(4_501), Some(looking(0.0, -24.9)), PoseStatus::Ok);
    assert!(scan.view().unwrap().armed);
}

#[test]
fn aim_stays_near_up_at_the_pole_and_has_no_point_near_the_rear() {
    let mut trace = Trace::low();
    trace.face(looking(179.5, 0.0));
    assert!(trace.view().aim.is_none());
    assert!(!trace.view().armed);
    assert_eq!(trace.view().marks, [0; 4]);
    trace.face(FRONT);

    for (left_deg, up_deg) in [(-70.0, 85.0), (65.0, 87.0), (-50.0, 89.0)] {
        trace.face(looking(left_deg, up_deg));
        let point = trace.view().aim.expect("the pole is a valid target");
        assert!(
            point.x.abs() < 9.0 && (80.0..=100.0).contains(&point.y),
            "{point:?}"
        );
        assert_eq!(trace.view().marks[LEFT..=RIGHT], [0, 0]);
    }

    let mut trace = Trace::low();
    trace.fill_area(0.0, UP);
    trace.face(FRONT);
    assert!(!trace.view().armed);
    let near_pole_over_next_area = looking(-90.0, 89.0);
    assert!(!trace.face(near_pole_over_next_area).next_area_started);
    assert!(
        !trace
            .observe(200, near_pole_over_next_area)
            .next_area_started
    );
    assert_eq!(trace.view().area, 0);
    assert!(trace.turn(-90.0).next_area_started);
}

#[test]
fn short_loss_keeps_the_last_direction_and_announced_loss_forgets_it() {
    for lost_ms in [499, 500] {
        let mut trace = Trace::low();
        assert_eq!(trace.swing(0.0, UP).marks_added, 1);
        trace.at += ms(1);
        trace
            .scan
            .observe(trace.at, Some(point(50.0, 30.0)), PoseStatus::Lost);
        trace.at += ms(lost_ms);
        trace
            .scan
            .observe(trace.at, Some(point(50.0, 30.0)), PoseStatus::Ok);
        assert!(!trace.view().armed);
        trace.face(point(50.0, 15.0));
        assert_eq!(trace.view().armed, lost_ms < 500);
        assert_eq!(
            trace.observe(200, point(50.0, 15.0)).marks_added,
            u8::from(lost_ms < 500)
        );
        if lost_ms == 500 {
            // A neutral pose away from the center arms again, without a front circle.
            trace.face(point(40.0, 15.0));
            assert!(trace.view().armed);
            trace.face(point(50.0, 15.0));
            assert_eq!(trace.observe(200, point(50.0, 15.0)).marks_added, 1);
        }
        assert_eq!(trace.view().marks, [1, 0, 1, 0]);
    }
}

#[test]
fn fast_returns_can_release_and_neutral_poses_can_arm_but_fast_holds_do_not_count() {
    let mut trace = Trace::low();
    assert_eq!(trace.swing(0.0, UP).marks_added, 1);
    assert_eq!(trace.observe(50, point(0.0, 19.0)).marks_added, 0);
    assert!(trace.view().armed);
    assert_eq!(trace.view().hint, Some(ScanHint::MoveSlowly));
    trace.face(point(0.0, 45.0));
    trace.observe(190, point(0.0, 45.0));
    assert_eq!(trace.observe(50, point(0.0, 60.0)).marks_added, 0);
    assert_eq!(trace.view().hint, Some(ScanHint::MoveSlowly));
    assert_eq!(trace.observe(50, point(0.0, 60.0)).marks_added, 0);
    assert_eq!(trace.observe(199, point(0.0, 60.0)).marks_added, 0);
    assert_eq!(trace.observe(1, point(0.0, 60.0)).marks_added, 1);

    let mut trace = Trace::low();
    trace.face(point(0.0, 50.0));
    assert!(!trace.view().armed);
    trace.observe(50, point(40.0, 15.0));
    assert!(trace.view().armed);
    assert_eq!(trace.view().hint, Some(ScanHint::MoveSlowly));
}

#[test]
fn speed_uses_the_newest_pose_at_least_fifty_milliseconds_old() {
    let mut trace = Trace::low();
    trace.face(FRONT);
    let up = point(0.0, 41.0);
    trace.face(up);
    for degrees in [1.0_f64, 3.0, 6.2, 7.68] {
        let (sin, cos) = (degrees.to_radians() / 2.0).sin_cos();
        let rolled = up * Quat::new(cos, 0.0, 0.0, sin);
        assert_eq!(trace.observe(16, rolled).marks_added, 0);
        assert_eq!(trace.view().hint, None);
    }
    // 3.2° / 16ms is 200°/s, but 7.68° / 64ms is only 120°/s.
    let (sin, cos) = (7.68_f64.to_radians() / 2.0).sin_cos();
    let rolled = up * Quat::new(cos, 0.0, 0.0, sin);
    assert_eq!(trace.observe(136, rolled).marks_added, 1);
    assert_eq!(trace.scan.metrics().unwrap().overspeed_count, 0);

    // A pose at t=0 is not a 50ms reference for t=49ms.
    let mut trace = Trace::low();
    trace.observe(0, FRONT);
    trace.observe(49, point(0.0, 45.0));
    assert_eq!(trace.view().hint, None);
    trace.observe(1, point(0.0, 45.0));
    assert_eq!(trace.view().hint, Some(ScanHint::MoveSlowly));
}

#[test]
fn rapid_camera_roll_resets_the_hold_even_with_fixed_upward_aim() {
    let mut trace = Trace::low();
    let up = looking(0.0, 75.0);
    trace.face(FRONT);
    trace.face(up);
    assert_eq!(trace.observe(100, up).marks_added, 0);

    let mut rolled = up;
    // A 90° turn around the camera's local +Z in 200 ms leaves its aim unchanged.
    for sample in 1..=25 {
        let half_angle = (90.0 * f64::from(sample) / 25.0).to_radians() * 0.5;
        let (sin, cos) = half_angle.sin_cos();
        rolled = up * Quat::new(cos, 0.0, 0.0, sin);
        assert_eq!(trace.observe(8, rolled).marks_added, 0);
        let view = trace.view();
        if sample >= 7 {
            assert_eq!(view.hint, Some(ScanHint::MoveSlowly));
        }
        let point = view.aim.expect("the upward aim remains visible");
        assert!(point.x.abs() < 1e-6 && (point.y - 75.0).abs() < 1e-6);
    }

    // A fresh hold must last the full 200 ms. Changing only the quaternion's
    // sign during that hold is not motion.
    assert_eq!(trace.observe(56, rolled).marks_added, 0);
    let opposite = Quat::new(-rolled.w, -rolled.x, -rolled.y, -rolled.z);
    for sample in 1..=25 {
        let orientation = if sample % 2 == 0 { rolled } else { opposite };
        assert_eq!(
            trace.observe(8, orientation).marks_added,
            u8::from(sample == 25)
        );
        assert_eq!(trace.view().hint, None);
    }
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);
    assert!(!trace.view().armed);
    assert_eq!(trace.observe(8, FRONT).marks_added, 0);
    assert!(trace.view().armed);
}

#[test]
fn the_last_mark_can_finish_at_the_area_deadline_but_not_after_it() {
    for (last_ms, quality, marks) in [
        (59_999, AreaQuality::Good, [2, 2, 2, 2]),
        (60_000, AreaQuality::Good, [2, 2, 2, 2]),
        (60_001, AreaQuality::Poor, [2, 2, 2, 1]),
    ] {
        let mut trace = Trace::low();
        for direction in [UP, DOWN, LEFT, RIGHT, UP, DOWN, LEFT] {
            assert_eq!(trace.swing(0.0, direction).marks_added, 1);
        }
        assert_eq!(trace.view().marks, [2, 2, 2, 1]);
        trace.face(FRONT);
        let right = aim(0.0, RIGHT);
        let hold_starts = ms(last_ms - 200);
        let elapsed = (hold_starts - trace.at).as_millis().try_into().unwrap();
        assert_eq!(trace.observe(elapsed, right), ScanUpdate::default());
        assert_eq!(trace.observe(198, right), ScanUpdate::default());
        assert!(!trace.view().area_done);

        let update = trace.observe(2, right);
        assert_eq!(trace.at, ms(last_ms));
        assert_eq!(update.marks_added, u8::from(quality == AreaQuality::Good));
        assert_eq!(update.area_finished, Some(quality));
        assert!(trace.view().area_done);
        assert_eq!(trace.view().marks, marks);
        assert_eq!(trace.scan.results()[0], Some(quality));
    }
}

#[test]
fn timeout_still_requires_the_next_heading_and_minimum_delay() {
    let mut trace = Trace::low();
    trace.face(FRONT);
    assert!(trace.view().armed);
    trace.at = ms(60_000);
    assert_eq!(
        trace.scan.tick(trace.at).area_finished,
        Some(AreaQuality::Poor)
    );
    assert!(!trace.view().armed);
    assert!(!trace.observe(10_000, FRONT).next_area_started);
    assert_eq!(trace.view().area, 0);
    assert_eq!(trace.scan.turn_direction(), None);
    assert!(trace.turn(-90.0).next_area_started);
    assert_eq!(trace.scan.results()[0], Some(AreaQuality::Poor));
}

#[test]
fn a_device_overspeed_notice_pauses_holds_and_reduces_the_area_quality() {
    let mut trace = Trace::low();
    let up = aim(0.0, UP);
    trace.face(FRONT);
    trace.face(up);
    assert_eq!(trace.observe(150, up).marks_added, 0);
    trace.at += ms(50);
    assert_eq!(trace.scan.note_overspeed(trace.at).marks_added, 0);
    assert_eq!(trace.observe(999, up).marks_added, 0);
    assert_eq!(trace.observe(1, up).marks_added, 0);
    assert_eq!(trace.observe(199, up).marks_added, 0);
    assert_eq!(trace.observe(1, up).marks_added, 1);

    assert_eq!(trace.swing(0.0, UP).marks_added, 1);
    let mut finished = None;
    for direction in [DOWN, LEFT, RIGHT] {
        for _ in 0..2 {
            finished = trace.swing(0.0, direction).area_finished;
        }
    }
    assert_eq!(finished, Some(AreaQuality::Fair));
}

#[test]
fn timed_progress_fills_marks_in_order_without_pose_samples() {
    let config = ScanConfig::try_from(ScanSettings {
        progress: ProgressMode::Timer,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut trace = Trace::start(config, None);
    let mut marks = [0; 4];
    for (index, direction) in [UP, DOWN, LEFT, RIGHT, UP, DOWN, LEFT, RIGHT]
        .into_iter()
        .enumerate()
    {
        let deadline = 3_125 * (u64::try_from(index).unwrap() + 1);
        assert_eq!(trace.scan.tick(ms(deadline - 1)).marks_added, 0);
        assert_eq!(trace.view().marks, marks);
        let update = trace.scan.tick(ms(deadline));
        marks[direction] += 1;
        assert_eq!(update.marks_added, 1);
        assert_eq!(trace.view().marks, marks);
        assert_eq!(
            update.area_finished,
            (index == 7).then_some(AreaQuality::Unknown)
        );
    }
    assert_eq!(trace.scan.results()[0], Some(AreaQuality::Unknown));
}

#[test]
fn button_progress_completes_one_area_without_pose_samples() {
    let config = ScanConfig::try_from(ScanSettings {
        progress: ProgressMode::Button,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut trace = Trace::start(config, None);
    assert_eq!(trace.scan.tick(ms(1_000)).marks_added, 0);
    let update = trace.scan.press(ms(2_000));
    assert_eq!(update.marks_added, 8);
    assert_eq!(update.area_finished, Some(AreaQuality::Unknown));
    assert_eq!(trace.scan.results()[0], Some(AreaQuality::Unknown));
    assert_eq!(trace.scan.results()[1], None);
}

#[test]
fn changing_coordinate_axes_keeps_marks_and_handedness_only_swaps_left_and_right() {
    let world = looking(0.0, -90.0);
    let body = looking(-90.0, 0.0);
    // +X replaces the camera's +Z. The world rotation sends +Y to +Z.
    let in_other_axes = |orientation| world * orientation * body;
    let rotated_config = ScanConfig::try_from(ScanSettings {
        up_axis: SignedAxis::PosZ,
        camera_axis: SignedAxis::PosX,
        ..ScanSettings::default()
    })
    .unwrap();
    let mirrored_config = ScanConfig::try_from(ScanSettings {
        camera_axis: SignedAxis::PosZ,
        handedness: Handedness::Reversing,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut original = Trace::low();
    let mut rotated = Trace::start(rotated_config, Some(in_other_axes(FRONT)));
    let mut mirrored = Trace::start(mirrored_config, Some(FRONT));
    let mut completion = None;
    for direction in [LEFT, UP, DOWN, RIGHT, UP, LEFT, RIGHT, DOWN] {
        let target = aim(0.0, direction);
        original.face(FRONT);
        original.face(target);
        rotated.face(in_other_axes(FRONT));
        rotated.face(in_other_axes(target));
        mirrored.face(FRONT);
        mirrored.face(target);
        let result = original.observe(200, target);
        let rotated_result = rotated.observe(200, in_other_axes(target));
        let mirrored_result = mirrored.observe(200, target);
        assert_eq!(result.marks_added, 1);
        assert_eq!(rotated_result.marks_added, 1);
        assert_eq!(mirrored_result.marks_added, 1);
        assert_eq!(rotated_result.area_finished, result.area_finished);
        assert_eq!(mirrored_result.area_finished, result.area_finished);
        let [up, down, left, right] = original.view().marks;
        assert_eq!(rotated.view().marks, [up, down, left, right]);
        assert_eq!(mirrored.view().marks, [up, down, right, left]);
        completion = result.area_finished;
    }
    assert_eq!(completion, Some(AreaQuality::Good));
}

#[test]
fn config_validates_directional_angles_and_allows_zero_entry_durations() {
    for invalid in [0.0, -1.0, 90.0001, f64::INFINITY, f64::NAN] {
        for direction in 0..3 {
            let mut settings = ScanSettings::default();
            match direction {
                0 => settings.reach_up_deg = invalid,
                1 => settings.reach_down_deg = invalid,
                _ => settings.reach_side_deg = invalid,
            }
            assert_eq!(
                ScanConfig::try_from(settings),
                Err(ScanConfigError::InvalidAngles)
            );
        }
    }
    for turn_tol_deg in [0.0, -1.0, 45.0, f64::INFINITY, f64::NAN] {
        assert_eq!(
            ScanConfig::try_from(ScanSettings {
                turn_tol_deg,
                ..ScanSettings::default()
            }),
            Err(ScanConfigError::InvalidAngles)
        );
    }
    let settings = ScanSettings {
        reach_up_deg: 90.0,
        reach_down_deg: 90.0,
        reach_side_deg: 90.0,
        next_area: Duration::ZERO,
        high_next: Duration::ZERO,
        turn_hold: Duration::ZERO,
        ..ScanSettings::default()
    };
    assert!(ScanConfig::try_from(settings).is_ok());
    assert_eq!(positive_z_config().reach_angles().up_deg, 40.0);
    assert_eq!(positive_z_config().reach_angles().down_deg, 25.0);
    assert_eq!(positive_z_config().reach_angles().side_deg, 45.0);
    assert_eq!(positive_z_config().next_area_delay(), ms(4_400));
    assert_eq!(positive_z_config().high_next_delay(), ms(4_900));
}

#[test]
fn loss_keeps_only_usable_orientations_visible_without_progress_or_arming() {
    let mut trace = Trace::low();
    trace.face(FRONT);
    for (status, orientation) in [
        (PoseStatus::RecentlyLost, looking(0.0, 80.0)),
        (PoseStatus::Lost, looking(80.0, 0.0)),
    ] {
        trace.at += ms(100);
        let update = trace.scan.observe(trace.at, Some(orientation), status);
        let view = trace.view();
        let basis = Quat::yaw(std::f64::consts::PI);
        assert_rotation(
            view.orientation.unwrap(),
            basis.conjugate() * orientation * basis,
        );
        assert!(view.aim.is_some());
        assert_eq!(view.hint, Some(ScanHint::TrackingLost));
        assert_eq!(update.marks_added, 0);
        assert!(!update.next_area_started);
    }
    for status in [-1, 0, 1, 5, 15] {
        trace.at += ms(100);
        trace
            .scan
            .observe(trace.at, Some(FRONT), PoseStatus::Other(status));
        let view = trace.view();
        assert_eq!(view.orientation, None);
        assert_eq!(view.aim, None);
        assert_eq!(view.hint, Some(ScanHint::TrackingLost));
    }
    trace.at += ms(100);
    trace.scan.observe(trace.at, None, PoseStatus::Lost);
    assert_eq!(trace.view().orientation, None);
    assert_eq!(trace.view().aim, None);
    trace.at += ms(100);
    trace.scan.observe(
        trace.at,
        Some(Quat::new(0.0, 0.0, 0.0, 0.0)),
        PoseStatus::Lost,
    );
    assert_eq!(trace.view().orientation, None);
    assert_eq!(trace.view().marks, [0; 4]);
    assert!(!trace.view().armed);
}

#[test]
fn short_loss_preserves_arming_but_restarts_hold_and_long_loss_disarms_at_threshold() {
    let mut trace = Trace::low();
    let up = aim(0.0, UP);
    trace.face(FRONT);
    trace.face(up);
    trace.observe(100, up);
    trace.at += ms(10);
    trace.scan.observe(trace.at, Some(up), PoseStatus::Lost);
    assert!(trace.view().armed);
    trace.observe(499, up);
    assert!(trace.view().armed);
    assert_eq!(trace.observe(199, up).marks_added, 0);
    assert_eq!(trace.observe(1, up).marks_added, 1);

    trace.face(FRONT);
    trace.at += ms(1);
    trace.scan.observe(trace.at, Some(FRONT), PoseStatus::Lost);
    assert!(trace.view().armed);
    trace.scan.tick(trace.at + ms(499));
    assert!(trace.view().armed);
    trace.scan.tick(trace.at + ms(500));
    assert!(!trace.view().armed);
    trace.at += ms(501);
    trace.scan.observe(trace.at, Some(up), PoseStatus::Ok);
    assert_eq!(trace.view().hint, None);
    assert_eq!(trace.observe(1_000, up).marks_added, 0);
    trace.face(FRONT);
    trace.face(up);
    assert_eq!(trace.observe(200, up).marks_added, 1);
}

#[test]
fn leaving_the_heading_during_loss_restarts_hold_and_recovery_skips_speed_comparison() {
    let mut trace = Trace::low();
    trace.fill_area(0.0, UP);
    let next = looking(-90.0, 0.0);
    trace.observe(4_400, next);
    trace.at += ms(900);
    trace
        .scan
        .observe(trace.at, Some(looking(0.0, 90.0)), PoseStatus::Lost);
    trace.at += ms(500);
    assert!(
        !trace
            .scan
            .observe(trace.at, Some(next), PoseStatus::Ok)
            .next_area_started
    );
    assert_eq!(trace.view().hint, None);
    assert_eq!(trace.scan.turn_direction(), None);
    assert!(!trace.observe(1_499, next).next_area_started);
    assert!(trace.observe(1, next).next_area_started);
    assert_eq!(trace.view().area, 1);
}

#[test]
fn announced_loss_cannot_count_a_rear_crossing_as_a_new_swing() {
    let mut trace = Trace::low();
    trace.fill_area(0.0, UP);
    assert!(trace.turn(-90.0).next_area_started);
    trace.fill_area(-90.0, UP);
    assert!(trace.turn(-180.0).next_area_started);
    trace.at += ms(1);
    trace
        .scan
        .observe(trace.at, Some(looking(-180.0, 0.0)), PoseStatus::Lost);
    trace.at += ms(500);
    trace
        .scan
        .observe(trace.at, Some(looking(-3.0, 0.0)), PoseStatus::Ok);
    assert!(!trace.view().armed);
    trace.face(looking(3.0, 0.0));
    assert!(!trace.view().armed);
    assert_eq!(trace.observe(1_000, looking(3.0, 0.0)).marks_added, 0);
    trace.face(looking(-220.0, 0.0));
    assert!(trace.view().armed);
    trace.face(looking(-226.0, 0.0));
    assert_eq!(trace.observe(200, looking(-226.0, 0.0)).marks_added, 1);
    assert_eq!(trace.view().marks, [0, 0, 0, 1]);
}

#[test]
fn pose_area_time_excludes_loss_from_first_report_until_recovery() {
    let mut trace = Trace::low();
    trace
        .scan
        .observe(ms(10_000), Some(FRONT), PoseStatus::Lost);
    assert_eq!(trace.scan.metrics().unwrap().elapsed_ms, 10_000);
    trace.scan.tick(ms(24_999));
    assert_eq!(trace.scan.metrics().unwrap().elapsed_ms, 10_000);
    assert_eq!(trace.scan.metrics().unwrap().lost_ms, 14_999);
    trace.scan.observe(ms(25_000), Some(FRONT), PoseStatus::Ok);
    let metrics = trace.scan.metrics().unwrap();
    assert_eq!(metrics.elapsed_ms, 10_000);
    assert_eq!(metrics.lost_ms, 15_000);
    assert_eq!(metrics.loss_count, 1);
    assert_eq!(trace.scan.tick(ms(60_000)).area_finished, None);
    assert_eq!(trace.scan.tick(ms(74_999)).area_finished, None);
    let update = trace.scan.tick(ms(75_000));
    assert_eq!(update.area_finished, Some(AreaQuality::Poor));
    assert!(update.height_ready);
    let finished = trace.scan.metrics().unwrap();
    assert_eq!(finished.elapsed_ms, 60_000);
    assert_eq!(finished.lost_ms, 15_000);
    trace.scan.observe(ms(80_000), None, PoseStatus::Lost);
    trace.scan.tick(ms(90_000));
    assert_eq!(trace.scan.metrics(), Some(finished));
}

#[test]
fn timer_marks_and_height_signal_use_active_time_and_intro_loss_starts_at_area_start() {
    let config = ScanConfig::try_from(ScanSettings {
        progress: ProgressMode::Timer,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut scan = Scanner::new(config, None).unwrap();
    scan.tracking(ms(1_000), PoseStatus::Lost);
    assert!(scan.start_height(ScanHeight::Low, ms(3_000)));
    scan.tick(ms(5_000));
    assert_eq!(scan.view().unwrap().marks, [0; 4]);
    assert_eq!(scan.metrics().unwrap().lost_ms, 2_000);
    scan.observe(ms(5_000), None, PoseStatus::Ok);
    assert_eq!(scan.metrics().unwrap().elapsed_ms, 0);
    assert_eq!(scan.tick(ms(14_999)).marks_added, 3);
    scan.observe(ms(15_000), None, PoseStatus::Lost);
    scan.tick(ms(29_999));
    assert_eq!(scan.view().unwrap().marks, [1, 1, 1, 0]);
    scan.observe(ms(30_000), None, PoseStatus::Ok);
    assert!(!scan.tick(ms(32_499)).height_ready);
    let update = scan.tick(ms(32_500));
    assert!(update.height_ready);
    assert_eq!(scan.view().unwrap().marks, [1; 4]);
    assert!(!scan.tick(ms(32_501)).height_ready);
    assert_eq!(scan.tick(ms(44_999)).area_finished, None);
    let update = scan.tick(ms(45_000));
    assert_eq!(update.area_finished, Some(AreaQuality::Unknown));
    assert!(!update.height_ready);
    assert_eq!(scan.metrics().unwrap().elapsed_ms, 25_000);
    assert_eq!(scan.metrics().unwrap().lost_ms, 17_000);
    assert_eq!(scan.metrics().unwrap().loss_count, 2);
}

#[test]
fn first_area_signal_requires_each_direction_and_is_once_per_height() {
    let mut trace = Trace::low();
    for direction in [UP, UP, DOWN, LEFT] {
        assert!(!trace.swing(0.0, direction).height_ready);
    }
    assert_eq!(trace.view().marks, [2, 1, 1, 0]);
    assert!(trace.swing(0.0, RIGHT).height_ready);
    for direction in [DOWN, LEFT, RIGHT] {
        assert!(!trace.swing(0.0, direction).height_ready);
    }
    for heading in [-90.0, -180.0, -270.0] {
        trace.face(looking(heading + 90.0, 0.0));
        assert!(trace.turn(heading).next_area_started);
        for direction in [UP, DOWN, LEFT, RIGHT, UP, DOWN, LEFT, RIGHT] {
            assert!(!trace.swing(heading, direction).height_ready);
        }
    }
    assert!(trace.scan.start_height(ScanHeight::High, trace.at));
    for direction in [RIGHT, UP, LEFT] {
        assert!(!trace.swing(0.0, direction).height_ready);
    }
    assert!(trace.swing(0.0, DOWN).height_ready);
    assert!(!trace.swing(0.0, DOWN).height_ready);
}

#[test]
fn button_fallback_signal_waits_for_tracking_and_only_fires_in_first_area() {
    let config = ScanConfig::try_from(ScanSettings {
        progress: ProgressMode::Button,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut trace = Trace::start(config, None);
    trace.scan.observe(ms(10), None, PoseStatus::Lost);
    assert_eq!(trace.scan.press(ms(100)), ScanUpdate::default());
    trace.scan.observe(ms(200), None, PoseStatus::Ok);
    let update = trace.scan.press(ms(201));
    assert!(update.height_ready);
    assert_eq!(update.area_finished, Some(AreaQuality::Unknown));
    for at in [202, 203, 204] {
        let update = trace.scan.press(ms(at));
        assert!(!update.height_ready);
        assert_eq!(update.area_finished, Some(AreaQuality::Unknown));
    }
    assert!(trace.scan.start_height(ScanHeight::High, ms(205)));
    assert!(trace.scan.press(ms(206)).height_ready);
}

#[test]
fn area_metrics_count_loss_episodes_calculated_speed_and_device_notices_separately() {
    let mut trace = Trace::low();
    trace.scan.observe(ms(50), Some(FRONT), PoseStatus::Ok);
    trace
        .scan
        .observe(ms(101), Some(aim(0.0, UP)), PoseStatus::Ok);
    trace.scan.note_overspeed(ms(102));
    for at in (103..145).step_by(2) {
        trace.scan.observe(ms(at), None, PoseStatus::Lost);
        trace.scan.observe(ms(at + 1), Some(FRONT), PoseStatus::Ok);
    }
    let metrics = trace.scan.metrics().unwrap();
    assert_eq!(metrics.loss_count, 21);
    assert_eq!(metrics.lost_ms, 21);
    assert_eq!(metrics.elapsed_ms, 123);
    assert_eq!(metrics.overspeed_count, 1);
    assert_eq!(metrics.overspeed_notice_count, 1);
}

#[test]
fn recovering_toward_the_computer_in_area_one_does_not_count_a_false_left_mark() {
    let mut trace = Trace::low();
    trace.fill_area(0.0, UP);
    trace.face(FRONT);
    assert!(trace.turn(-90.0).next_area_started);
    trace.face(looking(-90.0, 0.0));
    assert!(trace.view().armed);
    trace.at += ms(10);
    trace.scan.observe(trace.at, Some(FRONT), PoseStatus::Lost);
    trace.at += ms(501);
    trace.scan.observe(trace.at, Some(FRONT), PoseStatus::Lost);
    assert!(!trace.view().armed);
    trace.observe(1, FRONT);
    assert_eq!(trace.view().hint, None);
    assert_eq!(trace.observe(1_000, FRONT).marks_added, 0);
    assert_eq!(trace.view().marks, [0; 4]);
    trace.face(looking(-90.0, 0.0));
    trace.face(FRONT);
    assert_eq!(trace.observe(200, FRONT).marks_added, 1);
    assert_eq!(trace.view().marks, [0, 0, 1, 0]);
}

#[test]
fn timer_does_not_add_due_marks_on_a_nontracking_report() {
    let config = ScanConfig::try_from(ScanSettings {
        progress: ProgressMode::Timer,
        ..ScanSettings::default()
    })
    .unwrap();
    let mut trace = Trace::start(config, None);
    assert_eq!(
        trace
            .scan
            .observe(ms(4_000), None, PoseStatus::Lost)
            .marks_added,
        0
    );
    assert_eq!(trace.scan.tick(ms(10_000)).marks_added, 0);
    assert_eq!(
        trace
            .scan
            .observe(ms(12_000), None, PoseStatus::Ok)
            .marks_added,
        1
    );
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);
    assert_eq!(trace.scan.metrics().unwrap().elapsed_ms, 4_000);
}

#[test]
fn model_orientation_is_straight_on_each_area_entry_in_both_turn_directions() {
    for turn in [-90.0, 90.0] {
        let mut trace = Trace::low();
        trace.face(FRONT);
        for area in 0..8 {
            let heading = f64::from(area % 4) * turn;
            assert_eq!(trace.view().area, area);
            assert_rotation(trace.view().orientation.unwrap(), Quat::IDENTITY);
            trace.fill_area(heading, RIGHT);
            if area == 7 {
                break;
            }
            let update = if area == 3 {
                assert!(
                    trace
                        .scan
                        .start_height_after(ScanHeight::High, trace.at, ms(4_900))
                );
                assert!(!trace.observe(3_400, FRONT).next_area_started);
                trace.observe(1_500, FRONT)
            } else {
                trace.turn(heading + turn)
            };
            assert!(update.next_area_started);
            // The transition pulse already uses the new area's basis.
            assert_rotation(trace.view().orientation.unwrap(), Quat::IDENTITY);
        }
    }
}

#[test]
fn model_orientation_keeps_small_tilts_levels_the_center_and_preserves_wrist_roll() {
    let front = Vec3::new(0.0, 0.0, -1.0);
    let up = Vec3::new(0.0, 1.0, 0.0);
    let mut trace = Trace::low();
    trace.face(FRONT);
    trace.face(looking(0.0, 0.5));
    assert_eq!(trace.view().aim, Some(Aim { x: 0.0, y: 0.0 }));
    assert_vector(
        trace.view().orientation.unwrap().rotate(front),
        Vec3::new(0.0, 0.5_f64.to_radians().sin(), -0.5_f64.to_radians().cos()),
    );
    trace.face(looking(0.0, 90.0));
    assert_vector(trace.view().orientation.unwrap().rotate(front), up);
    trace.face(looking(90.0, 0.0));
    assert_vector(
        trace.view().orientation.unwrap().rotate(front),
        Vec3::new(-1.0, 0.0, 0.0),
    );

    let centered = looking(0.0, 10.0);
    let mut tilted = Trace::start(positive_z_config(), Some(centered));
    tilted.face(centered);
    assert_vector(
        tilted.view().orientation.unwrap().rotate(front),
        Vec3::new(
            0.0,
            10.0_f64.to_radians().sin(),
            -10.0_f64.to_radians().cos(),
        ),
    );
    tilted.face(FRONT);
    assert_rotation(tilted.view().orientation.unwrap(), Quat::IDENTITY);

    let (sin, cos) = (30.0_f64.to_radians() * 0.5).sin_cos();
    trace.face(Quat::new(cos, 0.0, 0.0, sin));
    let model = trace.view().orientation.unwrap();
    assert_vector(model.rotate(front), front);
    assert_vector(
        model.rotate(up),
        Vec3::new(0.5, 30.0_f64.to_radians().cos(), 0.0),
    );
}

#[test]
fn randomized_model_orientations_are_unit_and_point_along_the_same_aim() {
    let mut trace = Trace::low();
    trace.face(FRONT);
    let mut seed = 0x682_f15_u64;
    for area in 0..4 {
        let heading = -90.0 * f64::from(area);
        for _ in 0..1_000 {
            let values: [f64; 4] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed >> 11) as f64 / (1_u64 << 53) as f64 * 2.0 - 1.0
            });
            let [w, x, y, z] = values;
            let q = Quat::new(w, x, y, z).normalized().unwrap();
            trace.observe(1, q);
            let view = trace.view();
            assert_eq!(view.area, area);
            let model = view.orientation.unwrap();
            assert!((model.w.hypot(model.x).hypot(model.y).hypot(model.z) - 1.0).abs() < 1e-9);
            if let Some(aim) = view.aim {
                let alpha = aim.x.hypot(aim.y);
                if alpha >= 1.0 {
                    let (sin, cos) = alpha.to_radians().sin_cos();
                    assert_vector(
                        model.rotate(Vec3::new(0.0, 0.0, -1.0)),
                        Vec3::new(-sin * aim.x / alpha, sin * aim.y / alpha, -cos),
                    );
                }
            }
            trace.observe(0, Quat::new(-q.w, -q.x, -q.y, -q.z));
            assert_rotation(trace.view().orientation.unwrap(), model);
        }
        if area < 3 {
            trace.fill_area(heading, RIGHT);
            assert!(trace.turn(heading - 90.0).next_area_started);
        }
    }
}

#[test]
fn model_orientation_respects_handedness_and_changed_world_and_camera_axes() {
    let world = looking(0.0, -90.0);
    let body = looking(-90.0, 0.0);
    let in_other_axes = |q| world * q * body;
    let rotated_config = ScanConfig::try_from(ScanSettings {
        up_axis: SignedAxis::PosZ,
        camera_axis: SignedAxis::PosX,
        ..ScanSettings::default()
    })
    .unwrap();
    let mirrored_config = ScanConfig::try_from(ScanSettings {
        camera_axis: SignedAxis::PosZ,
        handedness: Handedness::Reversing,
        ..ScanSettings::default()
    })
    .unwrap();
    let center = looking(23.0, 10.0);
    let mut original = Trace::start(positive_z_config(), Some(center));
    let mut rotated = Trace::start(rotated_config, Some(in_other_axes(center)));
    let mut mirrored = Trace::start(mirrored_config, Some(center));
    let reflection = Mat3::new([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    for q in [
        center,
        looking(-50.0, 45.0),
        looking(90.0, -30.0),
        Quat::new(0.4, 0.2, 0.6, -0.3).normalized().unwrap(),
    ] {
        original.face(q);
        rotated.face(in_other_axes(q));
        mirrored.face(q);
        let model = original.view().orientation.unwrap();
        assert_rotation(rotated.view().orientation.unwrap(), model);
        assert_rotation(
            mirrored.view().orientation.unwrap(),
            Quat::from_matrix(reflection * model.to_matrix() * reflection).unwrap(),
        );
    }
}

#[test]
fn model_orientation_exists_behind_the_user_but_not_before_an_area_or_in_fallback_modes() {
    let mut scan = Scanner::new(positive_z_config(), Some(FRONT)).unwrap();
    scan.observe(ms(1), Some(FRONT), PoseStatus::Ok);
    assert_eq!(scan.view(), None);
    assert!(scan.start_height(ScanHeight::Low, ms(2)));
    scan.observe(ms(3), Some(looking(180.0, 0.0)), PoseStatus::Ok);
    assert_eq!(scan.view().unwrap().aim, None);
    assert!(scan.view().unwrap().orientation.is_some());
    for progress in [ProgressMode::Timer, ProgressMode::Button] {
        let config = ScanConfig::try_from(ScanSettings {
            progress,
            ..ScanSettings::default()
        })
        .unwrap();
        let mut trace = Trace::start(config, None);
        trace.face(FRONT);
        assert_eq!(trace.view().orientation, None);
    }
}
