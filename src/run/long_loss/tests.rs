use super::{Detector, EndReason, Record, RecordKind, Role};
use openut_dongle::record::TrackerLabel;
use openut_space::{Quat, Vec3};

fn pose(detector: &mut Detector, at_ms: u64, status: i8, yaw_deg: f64) -> Vec<Record> {
    detector.observe_pose(
        at_ms,
        status,
        Quat::yaw(yaw_deg.to_radians()),
        Vec3::ZERO,
        Role::Client,
    )
}

fn connected_tracker() -> Detector {
    let mut detector = Detector::new(TrackerLabel('A'));
    assert!(pose(&mut detector, 0, 2, 0.0).is_empty());
    detector
}

fn begin_loss(detector: &mut Detector) -> Record {
    assert!(pose(detector, 1_000, 3, 0.0).is_empty());
    for second in 2..=60 {
        assert!(pose(detector, second * 1_000, 4, 0.0).is_empty());
    }
    let mut records = pose(detector, 61_000, 3, 0.0);
    assert_eq!(records.len(), 1);
    records.remove(0)
}

fn close(actual: Option<f64>, expected: f64) {
    assert!((actual.expect("measured value") - expected).abs() < 1e-7);
}

fn loss_just_before_the_deadline() -> Detector {
    let mut detector = connected_tracker();
    assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
    assert!(detector.observe_status(2_000, true, 0).is_empty());
    assert!(pose(&mut detector, 60_999, 4, 0.0).is_empty());
    detector
}

fn end_loss(detector: &mut Detector, at_ms: u64, reason: EndReason) -> Vec<Record> {
    match reason {
        EndReason::Recovered => detector.observe_pose(
            at_ms,
            2,
            Quat::IDENTITY,
            Vec3::new(0.03, 0.04, 0.0),
            Role::Client,
        ),
        EndReason::NonTracking(status) => pose(detector, at_ms, status, 0.0),
        EndReason::Standby => detector.observe_status(at_ms, true, 11),
        EndReason::Disconnected | EndReason::Shutdown => detector.finish(at_ms, reason),
        EndReason::Setup => detector.set_excluded(at_ms, true),
    }
}

#[test]
fn recovery_at_or_after_the_deadline_is_independent_of_timer_order() {
    for ended_at in [61_000, 61_001, 62_000] {
        let mut ending_first = loss_just_before_the_deadline();
        let records = end_loss(&mut ending_first, ended_at, EndReason::Recovered);
        assert_eq!(records.len(), 2, "recovery at {ended_at}");
        assert_eq!(records[0].kind, RecordKind::Started);
        assert_eq!(records[1].kind, RecordKind::Ended(EndReason::Recovered));
        assert_eq!(records[0].at_ms, ended_at);
        assert_eq!(records[0].elapsed_ms, ended_at - 1_000);
        assert_eq!(records[1].elapsed_ms, ended_at - 1_000);
        assert!(records[0].own_loss_reported);
        assert!(records[1].own_loss_reported);
        close(records[1].distance_m, 0.05);
        let mut timer_first = loss_just_before_the_deadline();
        let mut expected = timer_first.advance_to(ended_at);
        expected.extend(end_loss(&mut timer_first, ended_at, EndReason::Recovered));
        assert_eq!(records, expected, "the event and timer order at {ended_at}");
        for detector in [&mut ending_first, &mut timer_first] {
            assert!(detector.advance_to(ended_at).is_empty());
            assert!(end_loss(detector, ended_at + 1, EndReason::Recovered).is_empty());
            assert!(
                detector
                    .finish(ended_at + 2, EndReason::Shutdown)
                    .is_empty()
            );
        }
    }
}

#[test]
fn other_endings_at_the_deadline_cannot_discard_a_qualified_loss() {
    for reason in [
        EndReason::Standby,
        EndReason::Disconnected,
        EndReason::Shutdown,
        EndReason::NonTracking(1),
        EndReason::NonTracking(0),
        EndReason::NonTracking(-1),
        EndReason::NonTracking(99),
    ] {
        for ended_at in [61_000, 61_001, 62_000] {
            let mut ending_first = loss_just_before_the_deadline();
            let records = end_loss(&mut ending_first, ended_at, reason);
            assert_eq!(records.len(), 2, "{reason:?} at {ended_at}");
            assert_eq!(records[0].kind, RecordKind::Started);
            assert_eq!(records[1].kind, RecordKind::Ended(reason));
            assert_eq!(records[1].distance_m, None);
            let mut timer_first = loss_just_before_the_deadline();
            let mut expected = timer_first.advance_to(ended_at);
            expected.extend(end_loss(&mut timer_first, ended_at, reason));
            assert_eq!(records, expected);
            for detector in [&mut ending_first, &mut timer_first] {
                assert!(detector.advance_to(ended_at + 1).is_empty());
                assert!(end_loss(detector, ended_at + 2, reason).is_empty());
            }
        }
    }
}

#[test]
fn ending_just_before_sixty_seconds_never_creates_a_start_or_an_end() {
    for reason in [
        EndReason::Recovered,
        EndReason::Standby,
        EndReason::Disconnected,
        EndReason::Shutdown,
        EndReason::NonTracking(1),
    ] {
        for timer_first in [false, true] {
            let mut detector = loss_just_before_the_deadline();
            if timer_first {
                assert!(detector.advance_to(60_999).is_empty());
            }
            assert!(end_loss(&mut detector, 60_999, reason).is_empty());
            assert!(detector.advance_to(62_000).is_empty());
            assert!(detector.finish(63_000, EndReason::Shutdown).is_empty());
        }
    }
}

#[test]
fn a_ninety_second_loss_has_one_start_and_one_recovery_with_the_raw_distance() {
    let mut detector = Detector::new(TrackerLabel('A'));
    let before = Vec3::new(123.45, -67.89, 10.11);
    assert!(
        detector
            .observe_pose(0, 2, Quat::IDENTITY, before, Role::Host)
            .is_empty()
    );
    let mut records = Vec::new();
    for second in 1..=90 {
        records.extend(detector.observe_pose(
            second * 1_000,
            if second % 2 == 0 { 4 } else { 3 },
            Quat::IDENTITY,
            Vec3::new(-999.0, 777.0, 555.0),
            Role::Host,
        ));
    }
    assert_eq!(records.len(), 1);
    let start = &records[0];
    assert_eq!(start.kind, RecordKind::Started);
    assert_eq!(start.at_ms, 61_000);
    assert_eq!(start.elapsed_ms, 60_000);
    assert_eq!(start.stationary, Some(true));
    close(start.max_angle_deg, 0.0);
    assert_eq!(start.role, Role::Host);
    assert_eq!(start.distance_m, None);
    records.extend(detector.observe_pose(
        91_000,
        2,
        Quat::IDENTITY,
        before + Vec3::new(0.03, 0.04, 0.0),
        Role::Host,
    ));
    assert_eq!(records.len(), 2);
    let end = &records[1];
    assert_eq!(end.kind, RecordKind::Ended(EndReason::Recovered));
    assert_eq!(end.elapsed_ms, 90_000);
    close(end.distance_m, 0.05);
    let lines = records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("トラッカー A（ホスト）"));
    assert!(lines.contains("60.000 秒"));
    assert!(lines.contains("90.000 秒"));
    assert!(lines.contains("復帰時の位置の距離 0.05 m"));
    for coordinate in ["123.45", "-67.89", "10.11", "-999", "777", "555"] {
        assert!(!lines.contains(coordinate));
    }
    assert!(pose(&mut detector, 92_000, 2, 0.0).is_empty());
    assert!(detector.finish(93_000, EndReason::Shutdown).is_empty());
}

#[test]
fn returning_before_sixty_seconds_and_never_tracking_emit_no_long_loss() {
    let mut detector = connected_tracker();
    assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 59_999, 4, 0.0).is_empty());
    assert!(pose(&mut detector, 60_000, 2, 0.0).is_empty());
    assert!(detector.finish(70_000, EndReason::Shutdown).is_empty());

    let mut untracked = Detector::new(TrackerLabel('A'));
    for second in 0..=120 {
        let state = if second == 0 { 1 } else { 3 };
        assert!(pose(&mut untracked, second * 1_000, state, 0.0).is_empty());
    }
    assert!(untracked.advance_to(180_000).is_empty());
}

#[test]
fn an_intermediate_non_loss_state_discards_the_old_start_time() {
    for reset in [1, 0, -1, 99] {
        let mut detector = connected_tracker();
        assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
        assert!(pose(&mut detector, 60_000, 4, 0.0).is_empty());
        assert!(pose(&mut detector, 60_001, reset, 0.0).is_empty());
        assert!(pose(&mut detector, 61_000, 3, 0.0).is_empty());
        assert!(pose(&mut detector, 62_000, 2, 0.0).is_empty());

        assert!(pose(&mut detector, 70_000, 4, 0.0).is_empty());
        assert!(pose(&mut detector, 129_999, 3, 0.0).is_empty());
        let records = pose(&mut detector, 130_000, 4, 0.0);
        assert_eq!(records.len(), 1, "reset state {reset}");
        assert_eq!(records[0].kind, RecordKind::Started);
        assert_eq!(records[0].elapsed_ms, 60_000);
    }
}

#[test]
fn active_loss_ends_on_a_non_tracking_state_without_a_recovery_distance() {
    for state in [1, 0, -1, 99] {
        let mut detector = connected_tracker();
        begin_loss(&mut detector);
        let records = pose(&mut detector, 91_000, state, 30.0);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].kind,
            RecordKind::Ended(EndReason::NonTracking(state))
        );
        assert_eq!(records[0].elapsed_ms, 90_000);
        assert_eq!(records[0].distance_m, None);
        assert!(pose(&mut detector, 92_000, 2, 0.0).is_empty());
        assert!(detector.finish(93_000, EndReason::Shutdown).is_empty());
    }
}

#[test]
fn the_start_window_and_whole_loss_have_distinct_rotation_maxima() {
    let mut detector = connected_tracker();
    let mut starts = Vec::new();
    for second in 1..=61 {
        let yaw = if second == 20 { 20.0 } else { 0.0 };
        starts.extend(pose(&mut detector, second * 1_000, 3, yaw));
    }
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].stationary, Some(true));
    close(starts[0].max_angle_deg, 0.0);
    let end = pose(&mut detector, 91_000, 2, 0.0);
    assert_eq!(end.len(), 1);
    close(end[0].max_angle_deg, 20.0);

    let mut moving = connected_tracker();
    let mut starts = Vec::new();
    for second in 1..=61 {
        let yaw = if second >= 56 { 20.0 } else { 0.0 };
        starts.extend(pose(&mut moving, second * 1_000, 4, yaw));
    }
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].stationary, Some(false));
    close(starts[0].max_angle_deg, 20.0);
}

#[test]
fn the_ten_second_window_is_relative_to_its_first_orientation_not_the_loss_origin() {
    let mut detector = connected_tracker();
    let mut starts = Vec::new();
    for second in 1..=61 {
        let yaw = if second < 51 { 0.0 } else { 40.0 };
        starts.extend(pose(&mut detector, second * 1_000, 3, yaw));
    }
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].stationary, Some(true));
    close(starts[0].max_angle_deg, 0.0);
    let end = pose(&mut detector, 91_000, 2, 40.0);
    close(end[0].max_angle_deg, 40.0);
}

#[test]
fn stillness_uses_five_degrees_and_equivalent_quaternion_signs_do_not_add_motion() {
    for (angle, still) in [(4.99, true), (5.01, false)] {
        let mut detector = connected_tracker();
        let mut starts = Vec::new();
        for second in 1..=61 {
            starts.extend(pose(
                &mut detector,
                second * 1_000,
                3,
                if second >= 56 { angle } else { 0.0 },
            ));
        }
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].stationary, Some(still));
        close(starts[0].max_angle_deg, angle);
    }
    let mut detector = connected_tracker();
    let mut starts = Vec::new();
    for second in 1..=61 {
        starts.extend(detector.observe_pose(
            second * 1_000,
            3,
            Quat::new(if second % 2 == 0 { -1.0 } else { 1.0 }, 0.0, 0.0, 0.0),
            Vec3::ZERO,
            Role::Client,
        ));
    }
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].stationary, Some(true));
    close(starts[0].max_angle_deg, 0.0);
}

#[test]
fn only_the_trackers_own_zero_status_marks_the_current_loss() {
    for (own, code, expected) in [(true, 0, true), (false, 0, false), (true, 8, false)] {
        let mut detector = connected_tracker();
        assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
        assert!(detector.observe_status(2_000, own, code).is_empty());
        let start = detector.advance_to(61_000);
        assert_eq!(start.len(), 1);
        assert_eq!(start[0].own_loss_reported, expected);
        let end = pose(&mut detector, 91_000, 2, 0.0);
        assert_eq!(end[0].own_loss_reported, expected);
    }
    let mut detector = connected_tracker();
    assert!(detector.observe_status(100, true, 0).is_empty());
    let start = begin_loss(&mut detector);
    assert!(
        !start.own_loss_reported,
        "a status before this loss is not evidence for it"
    );
}

#[test]
fn standby_disconnect_and_shutdown_end_once_and_a_new_connection_must_track_again() {
    for reason in [
        EndReason::Standby,
        EndReason::Disconnected,
        EndReason::Shutdown,
    ] {
        let mut detector = connected_tracker();
        begin_loss(&mut detector);
        let end = detector.finish(91_000, reason);
        assert_eq!(end.len(), 1);
        assert_eq!(end[0].kind, RecordKind::Ended(reason));
        assert_eq!(end[0].elapsed_ms, 90_000);
        assert_eq!(end[0].distance_m, None);
        assert!(detector.finish(92_000, reason).is_empty());
    }
    let mut detector = connected_tracker();
    begin_loss(&mut detector);
    detector.finish(91_000, EndReason::Disconnected);
    assert!(pose(&mut detector, 92_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 152_000, 4, 0.0).is_empty());
    assert!(pose(&mut detector, 153_000, 2, 0.0).is_empty());
    assert!(pose(&mut detector, 154_000, 3, 0.0).is_empty());
    assert_eq!(pose(&mut detector, 214_000, 4, 0.0).len(), 1);
}

#[test]
fn own_standby_status_is_an_end_but_another_trackers_status_is_not() {
    let mut detector = connected_tracker();
    begin_loss(&mut detector);
    assert!(detector.observe_status(70_000, false, 11).is_empty());
    let end = detector.observe_status(91_000, true, 11);
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].kind, RecordKind::Ended(EndReason::Standby));
    assert_eq!(end[0].elapsed_ms, 90_000);
}

#[test]
fn a_role_change_updates_the_record_without_resetting_the_same_loss() {
    let mut detector = connected_tracker();
    let start = begin_loss(&mut detector);
    assert_eq!(start.role, Role::Client);
    let end = detector.observe_pose(91_000, 2, Quat::IDENTITY, Vec3::ZERO, Role::Host);
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].role, Role::Host);
    assert_eq!(end[0].elapsed_ms, 90_000);
}

#[test]
fn a_reversed_clock_cannot_manufacture_sixty_seconds_of_loss_or_underflow() {
    let mut detector = connected_tracker();
    assert!(pose(&mut detector, 10_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 9_000, 4, 20.0).is_empty());
    assert!(detector.advance_to(8_000).is_empty());
    assert!(pose(&mut detector, 69_999, 3, 0.0).is_empty());
    let start = pose(&mut detector, 70_000, 4, 0.0);
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].elapsed_ms, 60_000);
    let end = detector.finish(1, EndReason::Shutdown);
    assert_eq!(end.len(), 1);
    assert!(end[0].elapsed_ms >= 60_000);
    assert!(end[0].max_angle_deg.is_none_or(f64::is_finite));
}

#[test]
fn malformed_geometry_is_not_presented_as_a_stationary_measurement_or_distance() {
    let mut detector = Detector::new(TrackerLabel('\n'));
    detector.observe_pose(
        0,
        2,
        Quat::IDENTITY,
        Vec3::new(f64::INFINITY, 0.0, 0.0),
        Role::Unknown,
    );
    let invalid = Quat::new(f64::NAN, 0.0, 0.0, 0.0);
    assert!(
        detector
            .observe_pose(1_000, 3, invalid, Vec3::ZERO, Role::Client)
            .is_empty()
    );
    let start = detector.observe_pose(61_000, 4, invalid, Vec3::ZERO, Role::Client);
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].max_angle_deg, None);
    assert_eq!(start[0].stationary, None);
    let end = pose(&mut detector, 91_000, 2, 0.0);
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].distance_m, None);
    for record in start.into_iter().chain(end) {
        let line = record.to_string();
        assert!(!line.contains('\n'));
        assert!(!line.contains("NaN"));
        assert!(!line.contains("inf"));
        assert!(line.contains("トラッカー ?"));
    }
}

#[test]
fn duplicate_timestamps_cannot_grow_the_window_or_claim_complete_stillness_evidence() {
    let mut detector = connected_tracker();
    assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
    for index in 0..10_000 {
        let timestamp = if index < 5_000 { 51_000 } else { 49_000 };
        let angle = if index % 2 == 0 { 20.0 } else { 0.0 };
        assert!(pose(&mut detector, timestamp, 3, angle).is_empty());
    }
    assert!(
        detector.episode.as_ref().unwrap().rotations.len() <= super::MAX_WINDOW_SAMPLES,
        "input timestamps cannot bypass the history bound"
    );
    let start = pose(&mut detector, 61_000, 4, 0.0);
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].kind, RecordKind::Started);
    assert_eq!(start[0].stationary, None);
    let end = pose(&mut detector, 91_000, 2, 0.0);
    close(end[0].max_angle_deg, 20.0);
}

#[test]
fn invalid_rotation_does_not_allow_earlier_valid_samples_to_claim_complete_motion_evidence() {
    for invalid_second in [20, 61] {
        let mut detector = connected_tracker();
        let mut starts = Vec::new();
        for second in 1..=61 {
            let rotation = if second == invalid_second {
                Quat::new(f64::NAN, 0.0, 0.0, 0.0)
            } else {
                Quat::IDENTITY
            };
            starts.extend(detector.observe_pose(
                second * 1_000,
                3,
                rotation,
                Vec3::ZERO,
                Role::Client,
            ));
        }
        assert_eq!(starts.len(), 1);
        if invalid_second == 61 {
            assert_eq!(starts[0].stationary, None);
            assert_eq!(starts[0].max_angle_deg, None);
        } else {
            assert_eq!(starts[0].stationary, Some(true));
            close(starts[0].max_angle_deg, 0.0);
        }
        let end = pose(&mut detector, 91_000, 2, 0.0);
        assert_eq!(end.len(), 1);
        assert_eq!(end[0].max_angle_deg, None);
        assert!(!end[0].to_string().contains("NaN"));
    }
}

fn at_position(detector: &mut Detector, at_ms: u64, position: Vec3) -> Vec<Record> {
    detector.observe_pose(at_ms, 2, Quat::IDENTITY, position, Role::Client)
}

#[test]
fn a_loss_during_setup_is_not_recorded_even_when_it_outlasts_a_minute() {
    let mut detector = connected_tracker();
    assert!(detector.set_excluded(1_000, true).is_empty());
    for second in 2..=201 {
        assert!(pose(&mut detector, second * 1_000, 3, 0.0).is_empty());
        assert!(detector.advance_to(second * 1_000 + 500).is_empty());
    }
    assert!(detector.set_excluded(202_000, false).is_empty());
    assert!(pose(&mut detector, 203_000, 2, 0.0).is_empty());
    assert!(detector.advance_to(400_000).is_empty());
    assert!(detector.finish(400_001, EndReason::Shutdown).is_empty());
}

#[test]
fn losses_on_either_side_of_setup_do_not_add_up() {
    let mut detector = connected_tracker();
    assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 50_999, 4, 0.0).is_empty());
    assert!(detector.set_excluded(51_000, true).is_empty());
    assert!(detector.set_excluded(52_000, false).is_empty());
    assert!(pose(&mut detector, 53_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 111_999, 4, 0.0).is_empty());
    assert!(pose(&mut detector, 112_000, 2, 0.0).is_empty());
    assert!(detector.advance_to(200_000).is_empty());
}

#[test]
fn setup_closes_a_started_loss_once_and_tracking_does_not_close_it_again() {
    let mut detector = connected_tracker();
    begin_loss(&mut detector);
    let records = detector.set_excluded(91_000, true);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, RecordKind::Ended(EndReason::Setup));
    assert_eq!(records[0].elapsed_ms, 90_000);
    assert_eq!(records[0].distance_m, None);
    assert!(
        records[0]
            .to_string()
            .ends_with("自身の p83:0:0 なし　終わり方 セットアップ")
    );
    assert!(detector.set_excluded(92_000, true).is_empty());
    assert!(pose(&mut detector, 93_000, 2, 0.0).is_empty());
    assert!(detector.set_excluded(94_000, false).is_empty());
    assert!(pose(&mut detector, 95_000, 2, 0.0).is_empty());
}

#[test]
fn setup_at_the_deadline_matches_the_other_endings_in_either_timer_order() {
    for timer_first in [false, true] {
        let mut detector = loss_just_before_the_deadline();
        let mut records = Vec::new();
        if timer_first {
            records.extend(detector.advance_to(61_000));
        }
        records.extend(detector.set_excluded(61_000, true));
        assert_eq!(
            records.iter().map(|record| record.kind).collect::<Vec<_>>(),
            [RecordKind::Started, RecordKind::Ended(EndReason::Setup)]
        );
        assert!(records.iter().all(|record| record.elapsed_ms == 60_000));
    }
    let mut early = loss_just_before_the_deadline();
    assert!(early.set_excluded(60_999, true).is_empty());
}

#[test]
fn a_loss_that_outlives_setup_counts_from_its_first_report_afterwards() {
    let mut detector = connected_tracker();
    assert!(detector.set_excluded(1_000, true).is_empty());
    // The tracker is still on the previous map until the start command arrives.
    assert!(at_position(&mut detector, 1_008, Vec3::new(5.0, 0.0, 0.0)).is_empty());
    for second in 2..=100 {
        assert!(pose(&mut detector, second * 1_000, 3, 0.0).is_empty());
    }
    assert!(detector.set_excluded(100_500, false).is_empty());
    // Without a new report there is nothing to count.
    assert!(detector.advance_to(100_900).is_empty());
    assert!(pose(&mut detector, 101_000, 3, 0.0).is_empty());
    assert!(detector.advance_to(160_999).is_empty());
    let start = pose(&mut detector, 161_000, 4, 0.0);
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].kind, RecordKind::Started);
    assert_eq!(start[0].at_ms, 161_000);
    assert_eq!(start[0].elapsed_ms, 60_000);
    let end = pose(&mut detector, 171_000, 2, 0.0);
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].kind, RecordKind::Ended(EndReason::Recovered));
    assert_eq!(
        end[0].distance_m, None,
        "positions on the replaced map are not comparable"
    );
}

#[test]
fn recovery_after_setup_measures_from_the_last_position_tracked_during_setup() {
    let last = Vec3::new(1.0, 2.0, 3.0);
    // Tracking either returns on the new map or never stops during setup.
    for lost_first in [true, false] {
        let mut detector = connected_tracker();
        assert!(detector.set_excluded(1_000, true).is_empty());
        if lost_first {
            assert!(pose(&mut detector, 2_000, 3, 0.0).is_empty());
        }
        assert!(at_position(&mut detector, 3_000, Vec3::new(9.0, 9.0, 9.0)).is_empty());
        assert!(at_position(&mut detector, 4_000, last).is_empty());
        assert!(detector.set_excluded(5_000, false).is_empty());
        assert!(pose(&mut detector, 6_000, 3, 0.0).is_empty());
        assert_eq!(pose(&mut detector, 66_000, 3, 0.0).len(), 1);
        let end = at_position(&mut detector, 67_000, last + Vec3::new(0.03, 0.04, 0.0));
        assert_eq!(end.len(), 1);
        close(end[0].distance_m, 0.05);
    }
    // A loss on the new map keeps its position when setup ends in that loss.
    let mut detector = connected_tracker();
    detector.set_excluded(1_000, true);
    pose(&mut detector, 2_000, 3, 0.0);
    at_position(&mut detector, 3_000, last);
    pose(&mut detector, 4_000, 3, 0.0);
    detector.set_excluded(5_000, false);
    pose(&mut detector, 6_000, 3, 0.0);
    assert_eq!(pose(&mut detector, 66_000, 3, 0.0).len(), 1);
    let end = at_position(&mut detector, 67_000, last + Vec3::new(0.03, 0.04, 0.0));
    close(end[0].distance_m, 0.05);
}

#[test]
fn a_tracker_that_never_tracked_stays_uncounted_after_setup() {
    let mut detector = Detector::new(TrackerLabel('A'));
    detector.set_excluded(0, true);
    assert!(pose(&mut detector, 1_000, 3, 0.0).is_empty());
    detector.set_excluded(2_000, false);
    assert!(pose(&mut detector, 3_000, 3, 0.0).is_empty());
    assert!(pose(&mut detector, 63_000, 3, 0.0).is_empty());

    // Tracking during setup is enough to count a later loss.
    let mut detector = Detector::new(TrackerLabel('A'));
    detector.set_excluded(0, true);
    assert!(pose(&mut detector, 1_000, 2, 0.0).is_empty());
    detector.set_excluded(2_000, false);
    assert!(pose(&mut detector, 3_000, 3, 0.0).is_empty());
    assert_eq!(pose(&mut detector, 63_000, 3, 0.0).len(), 1);
}

#[test]
fn standby_disconnect_and_shutdown_during_setup_add_no_record() {
    for reason in [
        EndReason::Standby,
        EndReason::Disconnected,
        EndReason::Shutdown,
    ] {
        let mut detector = connected_tracker();
        detector.set_excluded(1_000, true);
        assert!(pose(&mut detector, 2_000, 3, 0.0).is_empty());
        assert!(end_loss(&mut detector, 90_000, reason).is_empty());
        assert!(detector.set_excluded(91_000, false).is_empty());
        // Each ending still requires tracking again before another loss counts.
        assert!(pose(&mut detector, 92_000, 3, 0.0).is_empty());
        assert!(pose(&mut detector, 152_000, 3, 0.0).is_empty());
    }
}
