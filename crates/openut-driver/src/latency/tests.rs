use super::*;

#[test]
fn replays_eight_ms_receives_into_eleven_point_one_ms_frames() {
    let mut latency = Latency::default();
    let mut received_us = 0;
    for frame_us in [0, 11_100, 22_200, 33_300, 44_400, 55_500] {
        assert_eq!(latency.frame(frame_us), None);
        while received_us <= frame_us {
            latency.pose(frame_us - received_us);
            received_us += 8_000;
        }
    }
    // Waits are 0, 3100, 6200, 9300, 1300, 4400, 7500 microseconds.
    let summary = latency.frame(WINDOW_US).unwrap();
    assert_eq!(summary.updates, 7);
    assert_eq!(
        summary.runframe_interval,
        Distribution {
            p50_us: 11_100.0,
            p95_us: 11_100,
            max_us: 11_100,
        }
    );
    assert_eq!(
        summary.pose_wait,
        Distribution {
            p50_us: 4_400.0,
            p95_us: 9_300,
            max_us: 9_300,
        }
    );
    assert_eq!(
        summary.line(),
        "openut: latency runframe_interval_ms p50=11.1 p95=11.1 max=11.1 pose_wait_ms p50=4.4 p95=9.3 max=9.3 updates=7"
    );
}

#[test]
fn exact_boundaries_clear_both_distributions_and_keep_the_original_grid() {
    let mut latency = Latency::default();
    assert_eq!(latency.frame(7), None);
    latency.pose(99_000);
    assert_eq!(latency.frame(WINDOW_US + 6), None);
    let first = latency.frame(WINDOW_US + 7).unwrap();
    assert_eq!(first.pose_wait.max_us, 99_000);
    assert_eq!(first.updates, 1);
    latency.pose(4);
    assert_eq!(latency.frame(WINDOW_US + 107), None);
    let second = latency.frame(WINDOW_US * 2 + 7).unwrap();
    assert_eq!(
        second.pose_wait,
        Distribution {
            p50_us: 4.0,
            p95_us: 4,
            max_us: 4,
        }
    );
    assert_eq!(second.runframe_interval.max_us, 100);
    assert_eq!(second.updates, 1);
    assert_eq!(latency.frame(WINDOW_US * 5 + 9), None);
    latency.pose(8);
    assert_eq!(latency.frame(WINDOW_US * 6 + 6), None);
    assert_eq!(latency.frame(WINDOW_US * 6 + 7).unwrap().updates, 1);
}

#[test]
fn empty_pose_windows_are_silent_even_when_frames_have_intervals() {
    let mut latency = Latency::default();
    for at_us in [0, 11_100, WINDOW_US, WINDOW_US * 2, WINDOW_US * 100] {
        assert_eq!(latency.frame(at_us), None);
    }
    assert!(latency.waits_us.is_empty());
}

#[test]
fn median_averages_the_middle_pair_and_p95_uses_exact_nearest_rank() {
    let mut values: Vec<u64> = (1..=20).rev().collect();
    assert_eq!(
        Distribution::of(&mut values),
        Distribution {
            p50_us: 10.5,
            p95_us: 19,
            max_us: 20,
        }
    );
    values.push(21);
    assert_eq!(
        Distribution::of(&mut values),
        Distribution {
            p50_us: 11.0,
            p95_us: 20,
            max_us: 21,
        }
    );
}

#[test]
fn backwards_clocks_and_u64_limits_do_not_panic_or_reopen_windows() {
    assert_eq!(Distribution::of(&mut []), Distribution::default());
    let mut latency = Latency::default();
    assert_eq!(latency.frame(100), None);
    latency.pose(u64::MAX);
    latency.pose(u64::MAX);
    assert_eq!(latency.frame(50), None);
    assert_eq!(latency.frame(100), None);
    let summary = latency.frame(u64::MAX).unwrap();
    assert_eq!(summary.runframe_interval.max_us, 0);
    assert_eq!(summary.pose_wait.max_us, u64::MAX);
    assert_eq!(summary.pose_wait.p95_us, u64::MAX);
    assert!(summary.pose_wait.p50_us.is_finite());
    assert!(!summary.line().contains("inf"));
    assert_eq!(latency.frame(u64::MAX), None);
    assert_eq!(latency.frame(0), None);
    latency.pose(0);
    assert_eq!(latency.frame(u64::MAX), None);
    assert_eq!(latency.waits_us, [0]);
}
