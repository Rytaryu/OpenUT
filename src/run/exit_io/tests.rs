use super::*;
use openut_core::tracker::{HubNumber, Serial, TrackerLabel};
use openut_runtime::exit::{ExitFailure, ExitFailureReason};
use openut_runtime::power::{PowerState, PowerView};
use openut_runtime::{ConnId, Slot, Target};

fn display() -> DisplayModel {
    crate::run::display::TrackingDisplay::new().model()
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
fn failures_keep_the_t0_identity_and_row_order_after_live_rows_change() {
    let (control, mut runtime) = channel();
    let mut before = display();
    let actions = [1_u8, 0].map(|slot| PowerAction::Off {
        slot: Slot::new(slot).unwrap(),
        conn: ConnId(u64::from(slot) + 1),
    });
    for index in 0..2 {
        before.devices.push(DeviceRow {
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
            slots: [PowerState::Idle; 5],
            all_off_enabled: true,
            blocked: None,
            failures: [false; 5],
        },
        row_actions: actions.into_iter().map(Some).collect(),
    });
    control.power_off().unwrap();
    let result = ExitResult {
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
