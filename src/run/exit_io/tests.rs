use super::*;
use openut_core::tracker::{HubNumber, Serial, TrackerLabel};
use openut_runtime::exit::{ExitFailure, ExitFailureReason};
use openut_runtime::power::{PowerState, PowerView};
use openut_runtime::{ConnId, Slot, Target};

fn display() -> DisplayModel {
    crate::run::display::TrackingDisplay::new().model()
}

fn connected_display(count: u16) -> DisplayModel {
    let mut model = display();
    for number in 1..=count {
        model.devices.push(DeviceRow {
            identify_stalled: false,
            position_estimated: false,
            standby: false,
            tracking_loss_ms: None,
            label: TrackerLabel {
                hub_number: Some(HubNumber(number)),
                ..Default::default()
            },
            serial: Some(Serial(format!("SYNTHETIC-PREPARING-{number:04}"))),
            connection: Connection::Dongle,
            battery: None,
            state: None,
            firmware: None,
            host: false,
        });
    }
    model
}

#[test]
fn reader_loss_before_t0_keeps_every_last_connected_target() {
    for count in 1..=5 {
        let connected = connected_display(count);
        let mut disconnected = connected.clone();
        disconnected.devices.reverse();
        for row in &mut disconnected.devices {
            row.connection = Connection::Disconnected;
        }
        for stopped in [connected.clone(), display(), disconnected] {
            for publish_stopped in [false, true] {
                let (control, runtime) = channel();
                runtime.publish(true, connected_display(1), None);
                runtime.publish(true, connected.clone(), None);
                control.power_off().unwrap();
                if publish_stopped {
                    runtime.publish(false, stopped.clone(), None);
                }
                runtime.unavailable(stopped.clone());
                let failed = control.snapshot().unwrap();
                assert_eq!(failed.stage, ExitStage::Failed, "count={count}");
                assert!(!failed.can_power_off);
                assert_eq!(failed.display, connected);
                assert_eq!(
                    failed.failed_rows,
                    (0..usize::from(count)).collect::<Vec<_>>()
                );
                assert!(runtime.frozen.is_none());
                runtime.unavailable(display());
                assert_eq!(control.snapshot(), Some(failed));
            }
        }
    }
}

#[test]
fn pre_t0_failure_keeps_original_row_indices_and_excludes_non_wireless_rows() {
    let mut connected = connected_display(4);
    connected.devices[0].connection = Connection::Usb;
    connected.devices[2].connection = Connection::Disconnected;
    let (control, runtime) = channel();
    runtime.publish(true, connected.clone(), None);
    control.power_off().unwrap();
    runtime.unavailable(display());
    let failed = control.snapshot().unwrap();
    assert_eq!(failed.stage, ExitStage::Failed);
    assert_eq!(failed.display, connected);
    assert_eq!(failed.failed_rows, vec![1, 3]);

    for connection in [Connection::Usb, Connection::Disconnected] {
        let (control, runtime) = channel();
        let mut non_wireless = connected_display(2);
        for row in &mut non_wireless.devices {
            row.connection = connection;
        }
        runtime.publish(false, non_wireless.clone(), None);
        control.power_off().unwrap();
        runtime.unavailable(non_wireless);
        assert_eq!(control.snapshot().unwrap().stage, ExitStage::Complete);
        assert!(control.snapshot().unwrap().failed_rows.is_empty());
    }
}

#[test]
fn real_t0_and_its_terminal_result_take_precedence_over_preparation_display() {
    for failed_result in [false, true] {
        let (control, mut runtime) = channel();
        runtime.publish(true, connected_display(5), None);
        control.power_off().unwrap();
        let mut t0 = connected_display(2);
        t0.devices.reverse();
        runtime.freeze(PowerSnapshot {
            display: t0.clone(),
            power: PowerView {
                identifying: [false; 5],
                slots: [PowerState::Idle; 5],
                all_off_enabled: true,
                blocked: None,
                failures: [false; 5],
            },
            row_actions: vec![
                Some(PowerAction::Off {
                    slot: Slot::new(1).unwrap(),
                    conn: ConnId(2),
                }),
                Some(PowerAction::Off {
                    slot: Slot::new(0).unwrap(),
                    conn: ConnId(1),
                }),
            ],
        });
        runtime.freeze(PowerSnapshot {
            display: connected_display(5),
            power: PowerView {
                identifying: [false; 5],
                slots: [PowerState::Idle; 5],
                all_off_enabled: true,
                blocked: None,
                failures: [false; 5],
            },
            row_actions: vec![],
        });
        assert_eq!(runtime.frozen.as_ref().unwrap().display, t0);
        let result = ExitResult {
            successes: [None; 5],
            failures: std::array::from_fn(|index| {
                (failed_result && index == 0).then(|| ExitFailure {
                    target: Target {
                        slot: Slot::new(0).unwrap(),
                        label: openut_dongle::record::TrackerLabel('X'),
                    },
                    conn: ConnId(1),
                    reason: ExitFailureReason::Deadline,
                })
            }),
        };
        runtime.publish(true, display(), Some(&result));
        let mut terminal = control.snapshot().unwrap();
        assert_eq!(terminal.display, t0);
        assert_eq!(
            terminal.failed_rows,
            if failed_result { vec![1] } else { vec![] }
        );
        terminal.can_power_off = false;
        for _ in 0..2 {
            runtime.unavailable(connected_display(5));
            assert_eq!(control.snapshot(), Some(terminal.clone()));
        }
    }

    for count in [0, 1] {
        let (control, mut runtime) = channel();
        runtime.publish(true, connected_display(5), None);
        control.power_off().unwrap();
        let t0 = connected_display(count);
        runtime.freeze(PowerSnapshot {
            display: t0.clone(),
            power: PowerView {
                identifying: [false; 5],
                slots: [PowerState::Idle; 5],
                all_off_enabled: true,
                blocked: None,
                failures: [false; 5],
            },
            row_actions: vec![],
        });
        runtime.unavailable(display());
        let stopped = control.snapshot().unwrap();
        assert_eq!(
            stopped.stage,
            if count == 0 {
                ExitStage::Complete
            } else {
                ExitStage::Failed
            }
        );
        assert_eq!(stopped.display, t0);
        assert_eq!(
            stopped.failed_rows,
            (0..usize::from(count)).collect::<Vec<_>>()
        );
    }
}

#[test]
fn explicit_requests_share_only_flags_and_do_not_enqueue_device_commands() {
    let (control, runtime) = channel();
    assert!(!runtime.power_requested());
    assert!(control.sender_closed());
    control.request_restart();
    let selected = control.restart_at().unwrap();
    control.request_restart();
    assert_eq!(control.restart_at(), Some(selected));
    assert!(!runtime.power_requested());
    control.power_off().unwrap();
    assert!(runtime.power_requested());
    let closed = Arc::new(AtomicBool::new(false));
    runtime.sender_signal(Some(Arc::clone(&closed)));
    assert!(!control.sender_closed());
    closed.store(true, Ordering::Release);
    assert!(control.sender_closed());
}

#[test]
fn losing_the_reader_finishes_a_pending_request_without_rewriting_a_result() {
    let (control, runtime) = channel();
    runtime.unavailable(display());
    assert_eq!(control.snapshot().unwrap().stage, ExitStage::Idle);
    control.power_off().unwrap();
    runtime.unavailable(display());
    let done = control.snapshot().unwrap();
    assert_eq!(done.stage, ExitStage::Complete);
    assert!(!done.can_power_off);
    runtime.unavailable(display());
    assert_eq!(control.snapshot(), Some(done));
}

#[test]
fn an_identifying_tracker_still_confirms_exit_and_uses_its_original_unnamed_row() {
    let (control, mut runtime) = channel();
    let mut before = connected_display(1);
    before.devices[0].serial = None;
    runtime.publish(true, before.clone(), None);
    assert!(control.snapshot().unwrap().can_power_off);
    let slot = Slot::new(2).unwrap();
    let conn = ConnId(42);
    let mut identifying = [false; 5];
    identifying[2] = true;
    runtime.freeze(PowerSnapshot {
        display: before,
        power: PowerView {
            slots: [PowerState::Idle; 5],
            identifying,
            all_off_enabled: false,
            blocked: None,
            failures: [false; 5],
        },
        row_actions: vec![Some(PowerAction::Off { slot, conn })],
    });
    control.power_off().unwrap();
    let mut result = ExitResult {
        successes: [None; 5],
        failures: [None; 5],
    };
    result.failures[2] = Some(ExitFailure {
        target: Target {
            slot,
            label: openut_dongle::record::TrackerLabel('C'),
        },
        conn,
        reason: ExitFailureReason::NotSent(openut_runtime::exit::ExitNotSentReason::Identifying),
    });
    runtime.publish(true, display(), Some(&result));
    let shown = control.snapshot().unwrap();
    assert_eq!(shown.stage, ExitStage::Failed);
    assert_eq!(shown.failed_rows, vec![0]);
    assert_eq!(shown.display.devices.len(), 1);
    assert!(shown.display.devices[0].serial.is_none());
}

#[test]
fn failures_keep_the_t0_identity_and_row_order_after_live_rows_change() {
    let (control, mut runtime) = channel();
    let mut before = display();
    let actions = [1_u8, 0].map(|slot| PowerAction::Off {
        slot: Slot::new(slot).unwrap(),
        conn: ConnId(u64::from(slot) + 1),
    });
    for index in 0..2 {
        before.devices.push(DeviceRow {
            identify_stalled: false,
            position_estimated: false,
            standby: false,
            tracking_loss_ms: None,
            label: TrackerLabel {
                hub_number: Some(HubNumber(index + 1)),
                ..Default::default()
            },
            serial: Some(Serial(format!("SYNTHETIC-EXIT-{index:04}"))),
            connection: Connection::Dongle,
            battery: None,
            state: None,
            firmware: None,
            host: false,
        });
    }
    runtime.freeze(PowerSnapshot {
        display: before.clone(),
        power: PowerView {
            identifying: [false; 5],
            slots: [PowerState::Idle; 5],
            all_off_enabled: true,
            blocked: None,
            failures: [false; 5],
        },
        row_actions: actions.into_iter().map(Some).collect(),
    });
    control.power_off().unwrap();
    let result = ExitResult {
        successes: [None; 5],
        failures: std::array::from_fn(|index| {
            (index < 2).then(|| ExitFailure {
                target: Target {
                    slot: Slot::new(index as u8).unwrap(),
                    label: openut_dongle::record::TrackerLabel('X'),
                },
                conn: ConnId(index as u64 + 1),
                reason: ExitFailureReason::Deadline,
            })
        }),
    };
    runtime.publish(false, display(), Some(&result));
    let shown = control.snapshot().unwrap();
    assert_eq!(shown.stage, ExitStage::Failed);
    assert_eq!(shown.display, before);
    assert_eq!(shown.failed_rows, vec![0, 1]);
    runtime.freeze(PowerSnapshot {
        display: display(),
        power: PowerView {
            identifying: [false; 5],
            slots: [PowerState::Idle; 5],
            all_off_enabled: false,
            blocked: None,
            failures: [false; 5],
        },
        row_actions: vec![],
    });
    runtime.publish(false, display(), Some(&result));
    assert_eq!(control.snapshot(), Some(shown));

    let (control, mut partial_runtime) = channel();
    partial_runtime.freeze(PowerSnapshot {
        display: before,
        power: PowerView {
            identifying: [false; 5],
            slots: [PowerState::Idle; 5],
            all_off_enabled: true,
            blocked: None,
            failures: [false; 5],
        },
        row_actions: actions.into_iter().map(Some).collect(),
    });
    control.power_off().unwrap();
    let mut partial_result = result;
    partial_result.failures[1] = None;
    partial_runtime.publish(false, display(), Some(&partial_result));
    partial_runtime.unavailable(display());
    assert_eq!(control.snapshot().unwrap().failed_rows, vec![1]);
}
