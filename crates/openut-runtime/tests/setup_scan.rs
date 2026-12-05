use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_runtime::setup::scan::{
    AreaQuality, ProgressMode, ScanConfig, ScanHeight, ScanHint, ScanSettings, ScanUpdate,
    ScanView, Scanner, TurnDirection,
};
use openut_space::{Handedness, Quat, SignedAxis};

const FRONT: Quat = Quat::IDENTITY;
const UP: usize = 0;
const DOWN: usize = 1;
const LEFT: usize = 2;
const RIGHT: usize = 3;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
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
fn a_swing_counts_once_at_the_hold_threshold_and_only_inside_the_target() {
    let mut trace = Trace::low();
    assert!(!trace.view().armed);
    trace.face(FRONT);
    assert!(trace.view().armed);

    let too_shallow = looking(0.0, 65.0);
    trace.face(too_shallow);
    trace.observe(500, too_shallow);
    assert_eq!(trace.view().marks, [0; 4]);

    let up = looking(0.0, 75.0);
    trace.face(up);
    assert_eq!(trace.observe(100, up).marks_added, 0);
    trace.face(too_shallow);
    trace.face(up);
    assert_eq!(trace.observe(199, up).marks_added, 0);
    assert_eq!(trace.observe(1, up).marks_added, 1);
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);
    assert!(!trace.view().armed);
    assert_eq!(trace.observe(3_000, up).marks_added, 0);

    trace.face(looking(0.0, 25.0));
    assert!(trace.view().armed);
    trace.face(up);
    assert_eq!(trace.observe(200, up).marks_added, 1);
    assert_eq!(trace.view().marks, [2, 0, 0, 0]);
    trace.face(FRONT);
    trace.face(up);
    assert_eq!(trace.observe(200, up).marks_added, 0);
    assert_eq!(trace.view().marks, [2, 0, 0, 0]);
}

#[test]
fn changing_targets_without_returning_to_front_does_not_count() {
    let mut trace = Trace::low();
    assert_eq!(trace.swing(0.0, UP).marks_added, 1);
    trace.face(aim(0.0, LEFT));
    trace.observe(500, aim(0.0, LEFT));
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);

    trace.face(looking(40.0, 0.0));
    assert!(!trace.view().armed);
    trace.face(aim(0.0, LEFT));
    trace.observe(500, aim(0.0, LEFT));
    assert_eq!(trace.view().marks, [1, 0, 0, 0]);
    assert_eq!(trace.swing(0.0, LEFT).marks_added, 1);
}

#[test]
fn the_last_sideways_swing_cannot_start_the_next_area() {
    for last in [LEFT, RIGHT] {
        let mut trace = Trace::low();
        assert_eq!(
            trace.fill_area(0.0, last).area_finished,
            Some(AreaQuality::Good)
        );
        assert_eq!(trace.view().marks, [2; 4]);
        assert!(!trace.observe(10_000, aim(0.0, last)).next_area_started);
        assert_eq!(trace.view().area, 0);
        assert_eq!(trace.scan.turn_direction(), None);

        trace.face(looking(-40.0, 0.0));
        assert!(!trace.view().armed);
        assert!(!trace.face(aim(0.0, RIGHT)).next_area_started);
        trace.face(looking(-25.0, 0.0));
        assert!(trace.view().armed);
        assert!(trace.face(aim(0.0, RIGHT)).next_area_started);
        assert_eq!(trace.view().area, 1);
        assert_eq!(trace.view().marks, [0; 4]);
        assert_eq!(trace.scan.turn_direction(), Some(TurnDirection::Right));
    }
}

#[test]
fn the_first_quarter_turn_selects_the_direction_for_later_areas() {
    for (direction, degrees, name) in [
        (LEFT, 90.0, TurnDirection::Left),
        (RIGHT, -90.0, TurnDirection::Right),
    ] {
        let mut trace = Trace::low();
        trace.fill_area(0.0, RIGHT);
        trace.face(FRONT);
        assert!(trace.face(aim(0.0, direction)).next_area_started);
        assert_eq!(trace.scan.turn_direction(), Some(name));

        trace.fill_area(degrees, RIGHT);
        trace.face(looking(degrees, 0.0));
        assert!(!trace.face(FRONT).next_area_started);
        assert_eq!(trace.view().area, 1);
        assert!(trace.face(looking(2.0 * degrees, 0.0)).next_area_started);
        assert_eq!(trace.view().area, 2);
        assert_eq!(trace.scan.turn_direction(), Some(name));
    }
}

#[test]
fn area_four_starts_disarmed_even_when_the_camera_still_faces_area_three() {
    let mut trace = Trace::low();
    for area in 0_u8..4 {
        let heading = -90.0 * f64::from(area);
        assert_eq!(trace.view().area, area);
        trace.fill_area(heading, RIGHT);
        if area < 3 {
            trace.face(looking(heading, 0.0));
            assert!(trace.face(looking(heading - 90.0, 0.0)).next_area_started);
        }
    }

    assert!(trace.scan.start_height(ScanHeight::High, trace.at));
    assert_eq!(trace.view().area, 4);
    assert!(!trace.view().armed);
    let prior_area = looking(-270.0, 0.0);
    trace.face(prior_area);
    trace.observe(500, prior_area);
    assert_eq!(trace.view().marks, [0; 4]);
    assert_eq!(trace.swing(0.0, LEFT).marks_added, 1);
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
    assert!(trace.view().armed);
    let near_pole_over_next_area = looking(-90.0, 89.0);
    assert!(!trace.face(near_pole_over_next_area).next_area_started);
    assert!(
        !trace
            .observe(200, near_pole_over_next_area)
            .next_area_started
    );
    assert_eq!(trace.view().area, 0);
    assert!(trace.face(looking(-90.0, 0.0)).next_area_started);
}

#[test]
fn tracking_loss_and_fast_turns_restart_the_hold_but_only_loss_blocks_the_return() {
    let mut trace = Trace::low();
    let up = looking(0.0, 75.0);
    trace.face(FRONT);
    trace.face(up);
    trace.observe(100, up);
    trace.at += ms(100);
    trace
        .scan
        .observe(trace.at, Some(up), PoseStatus::RecentlyLost);
    trace.observe(100, up);
    assert_eq!(trace.observe(199, up).marks_added, 0);
    assert_eq!(trace.observe(1, up).marks_added, 1);

    trace.at += ms(200);
    trace.scan.observe(trace.at, Some(FRONT), PoseStatus::Lost);
    assert!(!trace.view().armed);
    trace.face(up);
    assert_eq!(trace.observe(200, up).marks_added, 0);

    // A 75° return in 10 ms re-arms the next swing.
    trace.observe(10, FRONT);
    assert!(trace.view().armed);
    trace.face(up);
    trace.observe(190, up);
    let higher = looking(0.0, 85.0);
    assert_eq!(trace.observe(10, higher).marks_added, 0);
    trace.observe(10, higher);
    assert_eq!(trace.observe(200, higher).marks_added, 1);
    assert_eq!(trace.view().marks, [2, 0, 0, 0]);

    for direction in [DOWN, LEFT, RIGHT] {
        for _ in 0..2 {
            trace.swing(0.0, direction);
        }
    }
    assert_eq!(trace.view().quality, Some(AreaQuality::Fair));
    assert_eq!(trace.scan.results()[0], Some(AreaQuality::Fair));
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
        assert_eq!(view.hint, Some(ScanHint::MoveSlowly));
        let point = view.aim.expect("the upward aim remains visible");
        assert!(point.x.abs() < 1e-6 && (point.y - 75.0).abs() < 1e-6);
    }

    // A fresh hold must last the full 200 ms. Changing only the quaternion's
    // sign during that hold is not motion.
    assert_eq!(trace.observe(8, rolled).marks_added, 0);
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
fn a_timeout_while_armed_requires_a_new_front_sample() {
    let mut trace = Trace::low();
    for _ in 0..2 {
        assert_eq!(trace.swing(0.0, RIGHT).marks_added, 1);
    }
    trace.face(FRONT);
    assert!(trace.view().armed);
    let right = aim(0.0, RIGHT);
    trace.face(right);
    assert!(trace.view().armed);
    let elapsed = (ms(60_000) - trace.at).as_millis().try_into().unwrap();
    assert_eq!(
        trace.observe(elapsed, right).area_finished,
        Some(AreaQuality::Poor)
    );
    assert_eq!(trace.view().marks, [0, 0, 0, 2]);
    assert!(trace.view().area_done);
    assert!(!trace.view().armed);
    assert!(!trace.observe(10_000, right).next_area_started);
    assert_eq!(trace.view().area, 0);
    assert_eq!(trace.scan.turn_direction(), None);
    trace.face(FRONT);
    assert!(trace.face(right).next_area_started);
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
fn config_rejects_overlapping_acceptance_angles() {
    for (front_deg, reach_tol_deg, turn_min_deg) in [
        (60.0, 30.0, 61.0),
        (55.0, 40.0, 60.0),
        (26.0, 63.0, 60.0),
        (30.0, 20.0, 30.0),
    ] {
        let settings = ScanSettings {
            front_deg,
            reach_tol_deg,
            turn_min_deg,
            ..ScanSettings::default()
        };
        assert!(ScanConfig::try_from(settings).is_err());
    }
    assert!(ScanConfig::try_from(ScanSettings::default()).is_ok());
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
        assert_eq!(view.orientation, orientation.normalized());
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
fn recovery_skips_speed_comparison_and_requires_front_after_loss_between_areas() {
    let mut trace = Trace::low();
    trace.fill_area(0.0, UP);
    trace.face(FRONT);
    assert!(trace.view().armed);
    trace.at += ms(1);
    trace
        .scan
        .observe(trace.at, Some(looking(0.0, 90.0)), PoseStatus::Lost);
    // No intervening tick: recovery itself must apply the 500 ms disarm rule.
    trace.at += ms(500);
    let next = looking(-90.0, 0.0);
    let update = trace.scan.observe(trace.at, Some(next), PoseStatus::Ok);
    assert!(!update.next_area_started);
    assert!(!trace.view().armed);
    assert_eq!(trace.view().hint, None);
    assert_eq!(trace.scan.turn_direction(), None);
    trace.face(FRONT);
    assert!(trace.face(next).next_area_started);
    assert_eq!(trace.view().area, 1);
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
        assert!(trace.face(looking(heading, 0.0)).next_area_started);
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
    trace.scan.observe(ms(100), Some(FRONT), PoseStatus::Ok);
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
    assert!(trace.face(looking(-90.0, 0.0)).next_area_started);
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
