use openut_runtime::exit::{
    RESTART_CLOSE_MS, RESTART_EXIT, RESTART_FAILURE_EXIT, Restart, RestartFailure, RestartInput,
    RestartOutput, should_confirm_exit,
};
use openut_runtime::power::PowerBlock;

fn assert_finished(restart: &mut Restart, at_ms: u64) {
    for input in [
        RestartInput::Closed,
        RestartInput::Tick,
        RestartInput::SpawnResult(false),
        RestartInput::SpawnResult(true),
        RestartInput::ChildExited(RESTART_EXIT),
        RestartInput::ChildExited(0),
    ] {
        assert!(restart.apply(at_ms, input).is_empty(), "{input:?}");
    }
}

#[test]
fn exit_confirmation_requires_every_admission_condition() {
    assert!(should_confirm_exit(true, None, false, 1));
    assert!(should_confirm_exit(true, None, false, 5));
    assert!(!should_confirm_exit(false, None, false, 1));
    assert!(!should_confirm_exit(true, None, true, 1));
    // The caller counts only dongle connections, so an empty roster or a
    // USB-only roster both supply zero. Adopted trackers still count as one.
    assert!(!should_confirm_exit(true, None, false, 0));
    for blocked in [
        PowerBlock::HubRunning,
        PowerBlock::HubAppeared,
        PowerBlock::CaptureOverflow,
        PowerBlock::DongleStopped,
        PowerBlock::DongleMissing,
        PowerBlock::FeatureUnavailable,
    ] {
        assert!(!should_confirm_exit(true, Some(blocked), false, 1));
    }
}

#[test]
fn closing_must_finish_before_any_child_can_be_spawned() {
    let mut restart = Restart::new(100, false);
    for input in [
        RestartInput::Tick,
        RestartInput::SpawnResult(true),
        RestartInput::SpawnResult(false),
        RestartInput::ChildExited(RESTART_EXIT),
        RestartInput::ChildExited(0),
    ] {
        assert!(restart.apply(100, input).is_empty(), "{input:?}");
    }
    assert_eq!(
        restart.apply(101, RestartInput::Closed),
        [RestartOutput::Spawn]
    );
    // Repeated close notifications do not launch another process.
    assert!(restart.apply(102, RestartInput::Closed).is_empty());
}

#[test]
fn close_at_the_exact_deadline_is_accepted() {
    for restarted in [false, true] {
        let mut restart = Restart::new(500, restarted);
        let deadline = 500 + RESTART_CLOSE_MS;
        assert!(restart.apply(deadline, RestartInput::Tick).is_empty());
        assert_eq!(
            restart.apply(deadline, RestartInput::Closed),
            [if restarted {
                RestartOutput::Exit(RESTART_EXIT)
            } else {
                RestartOutput::Spawn
            }]
        );
    }
}

#[test]
fn passing_the_close_deadline_fails_once_and_never_spawns() {
    for restarted in [false, true] {
        for input in [RestartInput::Tick, RestartInput::Closed] {
            let mut restart = Restart::new(500, restarted);
            let late = 500 + RESTART_CLOSE_MS + 1;
            assert_eq!(
                restart.apply(late, input),
                [
                    RestartOutput::Failure(RestartFailure::CloseTimedOut),
                    RestartOutput::Exit(RESTART_FAILURE_EXIT),
                ]
            );
            assert_finished(&mut restart, late + 100);
        }
    }
}

#[test]
fn an_already_restarted_process_only_requests_its_parent_to_restart() {
    let mut restart = Restart::new(10, true);
    assert!(restart.apply(11, RestartInput::Tick).is_empty());
    assert_eq!(
        restart.apply(12, RestartInput::Closed),
        [RestartOutput::Exit(RESTART_EXIT)]
    );
    assert_finished(&mut restart, 13);
}

#[test]
fn the_original_parent_reuses_one_waiter_across_repeated_restarts() {
    let mut restart = Restart::new(0, false);
    assert_eq!(
        restart.apply(1, RestartInput::Closed),
        [RestartOutput::Spawn]
    );
    for at_ms in [2, RESTART_CLOSE_MS + 1, 2 * RESTART_CLOSE_MS + 1] {
        assert!(
            restart
                .apply(at_ms, RestartInput::SpawnResult(true))
                .is_empty()
        );
        // The close deadline belongs to the initial resource shutdown, not
        // to the lifetime of a successfully launched child.
        assert!(restart.apply(at_ms, RestartInput::Tick).is_empty());
        assert_eq!(
            restart.apply(at_ms, RestartInput::ChildExited(RESTART_EXIT)),
            [RestartOutput::Spawn]
        );
    }
    assert!(
        restart
            .apply(30_002, RestartInput::SpawnResult(true))
            .is_empty()
    );
    assert_eq!(
        restart.apply(30_003, RestartInput::ChildExited(0)),
        [RestartOutput::Exit(0)]
    );
    assert_finished(&mut restart, 30_004);
}

#[test]
fn an_ordinary_child_exit_code_is_propagated_without_retry() {
    for code in [0, 1, 42, 255, -1] {
        let mut restart = Restart::new(0, false);
        assert_eq!(
            restart.apply(1, RestartInput::Closed),
            [RestartOutput::Spawn]
        );
        assert!(restart.apply(2, RestartInput::SpawnResult(true)).is_empty());
        assert_eq!(
            restart.apply(3, RestartInput::ChildExited(code)),
            [RestartOutput::Exit(code)]
        );
        assert_finished(&mut restart, 4);
    }
}

#[test]
fn a_spawn_failure_is_reported_once_even_after_a_previous_child_restarted() {
    for after_child in [false, true] {
        let mut restart = Restart::new(0, false);
        assert_eq!(
            restart.apply(1, RestartInput::Closed),
            [RestartOutput::Spawn]
        );
        if after_child {
            assert!(restart.apply(2, RestartInput::SpawnResult(true)).is_empty());
            assert_eq!(
                restart.apply(3, RestartInput::ChildExited(RESTART_EXIT)),
                [RestartOutput::Spawn]
            );
        }
        assert_eq!(
            restart.apply(4, RestartInput::SpawnResult(false)),
            [
                RestartOutput::Failure(RestartFailure::SpawnFailed),
                RestartOutput::Exit(RESTART_FAILURE_EXIT),
            ]
        );
        assert_finished(&mut restart, 5);
    }
}

#[test]
fn a_rewound_input_clock_does_not_extend_the_original_close_deadline() {
    let mut restart = Restart::new(1_000, false);
    let deadline = 1_000 + RESTART_CLOSE_MS;
    assert!(restart.apply(deadline, RestartInput::Tick).is_empty());
    assert!(restart.apply(0, RestartInput::Tick).is_empty());
    assert_eq!(
        restart.apply(deadline + 1, RestartInput::Closed),
        [
            RestartOutput::Failure(RestartFailure::CloseTimedOut),
            RestartOutput::Exit(RESTART_FAILURE_EXIT),
        ]
    );
    assert_finished(&mut restart, 1_000);
}
