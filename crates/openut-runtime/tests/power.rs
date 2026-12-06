use openut_command::CommandId;
use openut_core::event::Event;
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::power::{
    Power, PowerAction, PowerBlock, PowerConfig, PowerInput, PowerLogKind, PowerOutput, PowerSend,
    PowerState,
};
use openut_runtime::{ConnId, Current, DropReason, SendOutcome, SendSeq, Slot, Target, Validity};

const A: ConnId = ConnId(10);
const B: ConnId = ConnId(20);

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("synthetic slot")
}

fn target(number: u8) -> Target {
    Target {
        slot: slot(number),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn apply(power: &mut Power, at_ms: u64, input: PowerInput) -> Vec<PowerOutput> {
    power.apply(at_ms, input, Ok(()))
}

fn connect(power: &mut Power, number: u8, conn: ConnId, host: bool, usb: bool) {
    let output = apply(
        power,
        0,
        PowerInput::Connected {
            target: target(number),
            conn,
            host,
            usb,
            identified: true,
        },
    );
    assert_no_effects(&output);
}

fn connected() -> Power {
    let mut power = Power::new(PowerConfig::default());
    connect(&mut power, 0, A, false, false);
    power
}

fn action(power: &mut Power, at_ms: u64, action: PowerAction) -> Vec<PowerOutput> {
    apply(power, at_ms, PowerInput::Action(action))
}

fn sends(output: &[PowerOutput]) -> Vec<PowerSend> {
    output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

fn one_send(output: &[PowerOutput], number: u8, conn: ConnId, at_ms: u64) -> PowerSend {
    let sends = sends(output);
    assert_eq!(sends.len(), 1, "{output:?}");
    let send = sends[0];
    assert_eq!(send.id(), CommandId::Tc41);
    assert_eq!(send.target, target(number));
    assert_eq!(send.conn, conn);
    assert_eq!(send.at_ms, at_ms);
    let logged = output
        .iter()
        .find_map(|item| match item {
            PowerOutput::Log(log) if log.seq == send.seq && log.kind == PowerLogKind::Queued => {
                Some(log)
            }
            _ => None,
        })
        .expect("each issued command has an anonymous app log entry");
    assert_eq!(logged.at_ms, at_ms);
    assert_eq!(logged.target, send.target);
    let line = logged.to_string();
    assert!(line.contains(&format!("{at_ms} ms TC-41")));
    assert!(line.contains(&format!("枠 {}（{}）", number, send.target.label.0)));
    send
}

fn press(power: &mut Power, at_ms: u64) -> PowerSend {
    let output = action(
        power,
        at_ms,
        PowerAction::Off {
            slot: slot(0),
            conn: A,
        },
    );
    let send = one_send(&output, 0, A, at_ms);
    assert_eq!(power.view().slots[0], PowerState::Busy);
    send
}

fn outcome(
    power: &mut Power,
    at_ms: u64,
    send: PowerSend,
    outcome: SendOutcome,
) -> Vec<PowerOutput> {
    let output = apply(power, at_ms, PowerInput::SendOutcome { send, outcome });
    assert!(output.iter().any(|item| matches!(item,
        PowerOutput::Log(log) if log.seq == send.seq && log.at_ms == at_ms
            && log.target == send.target
            && matches!(log.kind, PowerLogKind::SendOutcome { outcome: logged, .. } if logged == outcome)
    )), "each result is logged even after the attempt is no longer current");
    output
}

fn disconnect(power: &mut Power, at_ms: u64, number: u8, conn: ConnId) -> Vec<PowerOutput> {
    apply(
        power,
        at_ms,
        PowerInput::Disconnected {
            slot: slot(number),
            conn,
        },
    )
}

fn marks(output: &[PowerOutput]) -> Vec<(Slot, ConnId, u64, u64)> {
    output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::UserPowerOff(mark) => {
                assert_eq!(
                    mark.event(),
                    Event::UserPowerOff {
                        tracker: TrackerKey(u16::from(mark.slot.number()))
                    },
                );
                Some((mark.slot, mark.conn, mark.at_ms, mark.ordered_at_ms))
            }
            _ => None,
        })
        .collect()
}

fn blocks(output: &[PowerOutput]) -> Vec<PowerBlock> {
    output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::Blocked(reason) => Some(*reason),
            _ => None,
        })
        .collect()
}

fn assert_no_effects(output: &[PowerOutput]) {
    assert!(sends(output).is_empty(), "{output:?}");
    assert!(marks(output).is_empty(), "{output:?}");
    assert!(blocks(output).is_empty(), "{output:?}");
}

fn assert_idle(power: &Power, number: usize) {
    assert_eq!(power.view().slots[number], PowerState::Idle);
    assert!(!power.view().failures[number]);
}

fn identifying_logs(output: &[PowerOutput]) -> Vec<Slot> {
    output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::Log(log) if log.kind == PowerLogKind::IgnoredIdentifying => {
                let line = log.to_string();
                assert!(line.contains("名乗り待ちのため送らなかった"));
                assert!(line.contains(&format!(
                    "枠 {}（{}）",
                    log.target.slot.number(),
                    log.target.label.0
                )));
                assert!(!line.contains("serial") && !line.contains("ConnId"));
                Some(log.target.slot)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn identifying_off_is_ignored_before_admission_without_a_failure_or_reason_dialog() {
    for allowed in [Ok(()), Err(PowerBlock::HubRunning)] {
        let mut power = Power::new(PowerConfig::default());
        assert_no_effects(&apply(
            &mut power,
            0,
            PowerInput::Connected {
                target: target(2),
                conn: B,
                host: false,
                usb: false,
                identified: false,
            },
        ));
        assert!(power.view().identifying[2]);
        assert!(!power.view().all_off_enabled);
        let output = power.apply(
            1,
            PowerInput::Action(PowerAction::Off {
                slot: slot(2),
                conn: B,
            }),
            allowed,
        );
        assert_no_effects(&output);
        assert_eq!(output.len(), 1, "one anonymous ignored-action log");
        assert_eq!(identifying_logs(&output), [slot(2)]);
        assert_idle(&power, 2);
        assert_eq!(power.view().blocked, None);
        assert!(power.view().identifying[2]);
    }
}

#[test]
fn saved_identification_events_keep_all_off_selection_and_connection_readiness() {
    let mut power = Power::new(PowerConfig::default());
    let mut previous_time = None;
    let mut issued = Vec::new();
    let mut lines = include_str!("fixtures/power-identification.csv").lines();
    assert_eq!(
        lines.next(),
        Some("time_ms,event,slot,conn,identified,host,send_slot,ignored_slot")
    );
    for (index, line) in lines.enumerate() {
        let fields = line.split(',').collect::<Vec<_>>();
        assert_eq!(fields.len(), 8);
        let at_ms = fields[0].parse::<u64>().unwrap();
        if let Some(previous) = previous_time {
            assert!(at_ms >= previous, "saved events stay in timestamp order");
        }
        previous_time = Some(at_ms);
        let number = fields[2].parse::<u8>().unwrap();
        let conn = ConnId(fields[3].parse().unwrap());
        let input = match fields[1] {
            "connected" => PowerInput::Connected {
                target: target(number),
                conn,
                host: fields[5].parse().unwrap(),
                usb: false,
                identified: fields[4].parse().unwrap(),
            },
            "off" => PowerInput::Action(PowerAction::Off {
                slot: slot(number),
                conn,
            }),
            "all_off" => PowerInput::Action(PowerAction::AllOff),
            "tick" => PowerInput::Tick,
            event => panic!("unknown saved event: {event}"),
        };
        let output = apply(&mut power, at_ms, input);
        let expected_slot = |field: &str| match field {
            "-" => Vec::new(),
            value => vec![slot(value.parse().unwrap())],
        };
        let sent = sends(&output);
        assert_eq!(
            sent.iter().map(|send| send.target.slot).collect::<Vec<_>>(),
            expected_slot(fields[6]),
            "saved CSV line {}",
            index + 2
        );
        assert_eq!(
            identifying_logs(&output),
            expected_slot(fields[7]),
            "saved CSV line {}",
            index + 2
        );
        assert!(blocks(&output).is_empty());
        assert!(marks(&output).is_empty());
        issued.extend(sent);
    }
    assert_eq!(
        issued
            .iter()
            .map(|send| (send.at_ms, send.target.slot, send.conn))
            .collect::<Vec<_>>(),
        [
            (10, slot(0), A),
            (110, slot(1), B),
            (111, slot(2), ConnId(30))
        ]
    );
    assert!(issued.iter().all(|send| send.id() == CommandId::Tc41));
    assert!(
        power.view().identifying[2],
        "a new connection starts unready"
    );
    assert!(!power.is_identifying(slot(2), ConnId(30)));
    assert!(power.is_identifying(slot(2), ConnId(31)));
    assert!(!power.view().failures[2]);
}

#[test]
fn sent_and_failed_results_reconcile_with_disconnects_in_either_order_once() {
    for result in [SendOutcome::Sent, SendOutcome::Failed] {
        for cut_first in [false, true] {
            let mut power = connected();
            let send = press(&mut power, 120_000);
            let output = if cut_first {
                assert_no_effects(&disconnect(&mut power, 120_045, 0, A));
                assert_eq!(power.view().slots[0], PowerState::Busy);
                outcome(&mut power, 120_060, send, result)
            } else {
                assert_no_effects(&outcome(&mut power, 120_010, send, result));
                assert_eq!(power.view().slots[0], PowerState::Busy);
                disconnect(&mut power, 120_045, 0, A)
            };
            let ordered_at_ms = if cut_first { 120_060 } else { 120_045 };
            assert_eq!(marks(&output), [(slot(0), A, 120_045, ordered_at_ms)]);
            assert!(sends(&output).is_empty());
            assert_idle(&power, 0);
            assert!(!power.view().all_off_enabled);
            assert_no_effects(&outcome(&mut power, 120_100, send, result));
            assert_no_effects(&disconnect(&mut power, 120_101, 0, A));
            assert_no_effects(&apply(&mut power, 200_000, PowerInput::Tick));
        }
    }
}

#[test]
fn a_dropped_send_never_marks_a_disconnect_or_shows_a_connection_change_dialog() {
    for cut_first in [false, true] {
        let mut power = connected();
        let send = press(&mut power, 120_000);
        let dropped = SendOutcome::Dropped(DropReason::Disconnected);
        if cut_first {
            assert_no_effects(&disconnect(&mut power, 120_045, 0, A));
            assert_eq!(power.view().slots[0], PowerState::Busy);
            assert_no_effects(&outcome(&mut power, 120_060, send, dropped));
        } else {
            assert_no_effects(&outcome(&mut power, 120_010, send, dropped));
            assert_no_effects(&disconnect(&mut power, 120_045, 0, A));
        }
        assert_idle(&power, 0);
        assert_eq!(power.view().blocked, None);
    }
}

#[test]
fn the_wait_window_includes_its_last_millisecond_in_both_arrival_orders() {
    for result in [SendOutcome::Sent, SendOutcome::Failed] {
        for cut_first in [false, true] {
            for late in [false, true] {
                let mut power = connected();
                let send = press(&mut power, 120_000);
                let output = if cut_first {
                    assert_no_effects(&disconnect(&mut power, 120_045, 0, A));
                    assert_no_effects(&apply(&mut power, 123_045, PowerInput::Tick));
                    assert_eq!(power.view().slots[0], PowerState::Busy);
                    outcome(&mut power, 123_045 + u64::from(late), send, result)
                } else {
                    assert_no_effects(&outcome(&mut power, 120_010, send, result));
                    assert_no_effects(&apply(&mut power, 123_010, PowerInput::Tick));
                    assert_eq!(power.view().slots[0], PowerState::Busy);
                    disconnect(&mut power, 123_010 + u64::from(late), 0, A)
                };
                let (cut_at, ordered_at) = if cut_first {
                    (120_045, 123_045)
                } else {
                    (123_010, 123_010)
                };
                let expected = if late {
                    Vec::new()
                } else {
                    vec![(slot(0), A, cut_at, ordered_at)]
                };
                assert_eq!(marks(&output), expected);
                assert!(sends(&output).is_empty());
                assert_idle(&power, 0);
                assert_no_effects(&outcome(&mut power, 130_000, send, result));
            }
        }
    }
}

#[test]
fn failure_rows_expire_or_clear_on_disconnect_without_any_automatic_retry() {
    for result in [SendOutcome::Sent, SendOutcome::Failed] {
        for eventually_disconnects in [false, true] {
            let mut power = connected();
            let send = press(&mut power, 120_000);
            assert_no_effects(&outcome(&mut power, 120_010, send, result));
            assert!(!power.view().failures[0]);
            assert_no_effects(&apply(&mut power, 123_011, PowerInput::Tick));
            assert_eq!(power.view().slots[0], PowerState::Failed);
            assert!(power.view().failures[0]);
            assert!(power.view().all_off_enabled);
            assert_no_effects(&apply(&mut power, 129_999, PowerInput::Tick));
            if eventually_disconnects {
                assert_no_effects(&disconnect(&mut power, 130_000, 0, A));
                assert!(!power.view().all_off_enabled);
            } else {
                assert_no_effects(&apply(&mut power, 183_011, PowerInput::Tick));
                assert!(power.view().all_off_enabled);
            }
            assert_idle(&power, 0);
            assert_no_effects(&apply(&mut power, 300_000, PowerInput::Tick));
        }
    }
}

#[test]
fn a_missing_result_waits_only_while_connected_or_within_the_cut_window() {
    let mut power = connected();
    let send = press(&mut power, 120_000);
    assert_no_effects(&apply(&mut power, 600_000, PowerInput::Tick));
    assert_eq!(power.view().slots[0], PowerState::Busy);
    assert!(!power.view().failures[0]);
    assert_no_effects(&disconnect(&mut power, 600_045, 0, A));
    assert_no_effects(&apply(&mut power, 603_045, PowerInput::Tick));
    assert_eq!(power.view().slots[0], PowerState::Busy);
    assert_no_effects(&apply(&mut power, 603_046, PowerInput::Tick));
    assert_idle(&power, 0);
    let late = outcome(&mut power, 604_000, send, SendOutcome::Sent);
    assert_no_effects(&late);
    assert!(late.iter().any(|item| matches!(item, PowerOutput::Log(_))));
    assert_idle(&power, 0);
}

#[test]
fn retrying_starts_a_new_attempt_and_cannot_extend_the_previous_wait_window() {
    for next_result in [
        Some(SendOutcome::Sent),
        Some(SendOutcome::Dropped(DropReason::Disconnected)),
        None,
    ] {
        let mut power = connected();
        let first = press(&mut power, 120_000);
        assert_no_effects(&outcome(&mut power, 120_010, first, SendOutcome::Sent));
        assert_no_effects(&apply(&mut power, 123_011, PowerInput::Tick));
        assert_eq!(power.view().slots[0], PowerState::Failed);
        let retry = press(&mut power, 130_000);
        assert_ne!(retry.seq, first.seq);
        assert!(!power.view().failures[0]);
        assert_no_effects(&outcome(&mut power, 130_005, first, SendOutcome::Sent));
        assert_eq!(power.view().slots[0], PowerState::Busy);
        match next_result {
            Some(SendOutcome::Sent) => {
                assert_no_effects(&outcome(&mut power, 130_010, retry, SendOutcome::Sent));
                assert_eq!(
                    marks(&disconnect(&mut power, 130_045, 0, A)),
                    [(slot(0), A, 130_045, 130_045)]
                );
            }
            Some(result) => {
                assert_no_effects(&disconnect(&mut power, 130_020, 0, A));
                assert_no_effects(&outcome(&mut power, 130_030, retry, result));
            }
            None => {
                assert_no_effects(&disconnect(&mut power, 130_020, 0, A));
                assert_no_effects(&apply(&mut power, 133_021, PowerInput::Tick));
            }
        }
        assert_idle(&power, 0);
    }
}

#[test]
fn marks_are_bound_to_the_selected_connection_and_the_matching_sequence() {
    let mut power = connected();
    connect(&mut power, 1, B, false, false);
    assert_no_effects(&action(
        &mut power,
        119_000,
        PowerAction::Off {
            slot: slot(0),
            conn: B,
        },
    ));
    assert_idle(&power, 0);
    let send = press(&mut power, 120_000);
    let unrelated = PowerSend {
        seq: SendSeq(send.seq.0 + 100),
        ..send
    };
    let unmatched = outcome(&mut power, 120_010, unrelated, SendOutcome::Sent);
    assert_no_effects(&unmatched);
    assert!(
        unmatched
            .iter()
            .any(|item| matches!(item, PowerOutput::Log(_)))
    );
    assert_eq!(power.view().slots[0], PowerState::Busy);
    assert_no_effects(&disconnect(&mut power, 120_020, 1, B));
    assert_no_effects(&disconnect(&mut power, 120_030, 0, B));
    assert_eq!(power.view().slots[0], PowerState::Busy);
    assert_no_effects(&outcome(&mut power, 120_040, send, SendOutcome::Sent));
    assert_eq!(
        marks(&disconnect(&mut power, 120_045, 0, A)),
        [(slot(0), A, 120_045, 120_045)]
    );
    assert_idle(&power, 0);
    assert_no_effects(&apply(
        &mut power,
        120_050,
        PowerInput::Connected {
            target: target(0),
            conn: B,
            host: false,
            usb: false,
            identified: true,
        },
    ));
    assert_no_effects(&disconnect(&mut power, 120_060, 0, B));
    assert_no_effects(&outcome(&mut power, 120_070, send, SendOutcome::Sent));

    // A new connection may already occupy the slot when the old send's result arrives.
    let mut power = connected();
    let old = press(&mut power, 120_000);
    assert_no_effects(&disconnect(&mut power, 120_045, 0, A));
    assert_no_effects(&apply(
        &mut power,
        120_050,
        PowerInput::Connected {
            target: target(0),
            conn: B,
            host: false,
            usb: false,
            identified: true,
        },
    ));
    assert_eq!(
        marks(&outcome(&mut power, 120_060, old, SendOutcome::Sent)),
        [(slot(0), A, 120_045, 120_060)]
    );
    assert!(power.view().all_off_enabled);
    assert_no_effects(&disconnect(&mut power, 120_070, 0, B));
}

#[test]
fn all_off_sends_clients_before_the_host_at_one_hundred_millisecond_intervals() {
    let mut power = Power::new(PowerConfig::default());
    connect(&mut power, 0, A, true, false);
    connect(&mut power, 1, B, false, false);
    connect(&mut power, 2, ConnId(30), false, false);
    connect(&mut power, 3, ConnId(40), false, true);
    assert!(power.view().all_off_enabled);
    let first = one_send(
        &action(&mut power, 120_000, PowerAction::AllOff),
        1,
        B,
        120_000,
    );
    assert_eq!(
        power.view().slots,
        [
            PowerState::Busy,
            PowerState::Busy,
            PowerState::Busy,
            PowerState::Idle,
            PowerState::Idle
        ]
    );
    assert!(!power.view().all_off_enabled);
    assert_no_effects(&action(
        &mut power,
        120_001,
        PowerAction::Off {
            slot: slot(1),
            conn: B,
        },
    ));
    assert_no_effects(&apply(&mut power, 120_099, PowerInput::Tick));
    let second = one_send(
        &apply(&mut power, 120_100, PowerInput::Tick),
        2,
        ConnId(30),
        120_100,
    );
    assert_no_effects(&apply(&mut power, 120_199, PowerInput::Tick));
    let host = one_send(&apply(&mut power, 120_200, PowerInput::Tick), 0, A, 120_200);
    let all = [first, second, host];
    for (index, send) in all.into_iter().enumerate() {
        let received_at = 120_300 + index as u64 * 100;
        assert_no_effects(&outcome(&mut power, received_at, send, SendOutcome::Sent));
        assert_eq!(
            marks(&disconnect(
                &mut power,
                received_at + 45,
                send.target.slot.number(),
                send.conn
            )),
            [(
                send.target.slot,
                send.conn,
                received_at + 45,
                received_at + 45
            )]
        );
    }
    assert_eq!(power.view().slots, [PowerState::Idle; 5]);
    assert!(!power.view().all_off_enabled);
    assert_no_effects(&action(
        &mut power,
        121_000,
        PowerAction::Off {
            slot: slot(3),
            conn: ConnId(40),
        },
    ));
    assert_no_effects(&action(
        &mut power,
        121_001,
        PowerAction::Off {
            slot: slot(4),
            conn: ConnId(50),
        },
    ));
}

#[test]
fn a_late_tick_does_not_bunch_overdue_all_off_commands_into_a_single_burst() {
    let mut power = connected();
    connect(&mut power, 1, B, true, false);
    connect(&mut power, 2, ConnId(30), false, false);
    one_send(
        &action(&mut power, 120_000, PowerAction::AllOff),
        0,
        A,
        120_000,
    );
    one_send(
        &apply(&mut power, 120_250, PowerInput::Tick),
        2,
        ConnId(30),
        120_250,
    );
    assert_no_effects(&apply(&mut power, 120_349, PowerInput::Tick));
    one_send(&apply(&mut power, 120_350, PowerInput::Tick), 1, B, 120_350);
}

#[test]
fn all_off_skips_a_busy_slot_and_does_not_replace_its_pending_send() {
    let mut power = connected();
    connect(&mut power, 1, B, true, false);
    connect(&mut power, 2, ConnId(30), false, false);
    let pending = press(&mut power, 120_000);
    let client = one_send(
        &action(&mut power, 120_010, PowerAction::AllOff),
        2,
        ConnId(30),
        120_010,
    );
    assert_ne!(client.seq, pending.seq);
    let host = one_send(&apply(&mut power, 120_110, PowerInput::Tick), 1, B, 120_110);
    assert_ne!(host.seq, pending.seq);
    assert_no_effects(&outcome(&mut power, 120_120, pending, SendOutcome::Sent));
    assert_eq!(
        marks(&disconnect(&mut power, 120_145, 0, A)),
        [(slot(0), A, 120_145, 120_145)]
    );
}

#[test]
fn all_off_stays_enabled_while_another_wireless_slot_can_be_selected() {
    let mut power = connected();
    connect(&mut power, 1, B, true, false);
    connect(&mut power, 2, ConnId(30), false, true);
    one_send(
        &action(
            &mut power,
            120_000,
            PowerAction::Off {
                slot: slot(0),
                conn: A,
            },
        ),
        0,
        A,
        120_000,
    );
    assert!(power.view().all_off_enabled);
    one_send(
        &action(&mut power, 120_010, PowerAction::AllOff),
        1,
        B,
        120_010,
    );
    assert_eq!(power.busy_slots(), [true, true, false, false, false]);
    // The remaining USB connection is never a power-off target.
    assert!(!power.view().all_off_enabled);
}

#[test]
fn an_all_off_selection_excludes_unpairing_slots_without_changing_order_or_busy_work() {
    let mut power = Power::new(PowerConfig::default());
    connect(&mut power, 0, A, true, false);
    connect(&mut power, 1, B, false, false);
    connect(&mut power, 2, ConnId(30), false, false);
    connect(&mut power, 3, ConnId(40), false, false);
    connect(&mut power, 4, ConnId(50), false, true);
    let earlier = one_send(
        &action(
            &mut power,
            120_000,
            PowerAction::Off {
                slot: slot(3),
                conn: ConnId(40),
            },
        ),
        3,
        ConnId(40),
        120_000,
    );
    let output = power.apply_with_selection(
        120_010,
        PowerInput::Action(PowerAction::AllOff),
        Ok(()),
        [true, false, true, true, true],
    );
    let client = one_send(&output, 2, ConnId(30), 120_010);
    let pressed: Vec<_> = output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::Log(log) if log.kind == PowerLogKind::Pressed => Some(log.target.slot),
            _ => None,
        })
        .collect();
    assert_eq!(pressed, [slot(2), slot(0)]);
    assert_eq!(power.busy_slots(), [true, false, true, true, false]);
    assert_no_effects(&outcome(&mut power, 120_020, earlier, SendOutcome::Sent));
    assert_eq!(power.busy_slots(), [true, false, true, true, false]);
    assert_no_effects(&apply(&mut power, 120_109, PowerInput::Tick));

    // A later admission snapshot cannot cancel the already accepted host send.
    let host = one_send(
        &power.apply_with_selection(120_110, PowerInput::Tick, Ok(()), [false; Slot::COUNT]),
        0,
        A,
        120_110,
    );
    assert_ne!(client.seq, earlier.seq);
    assert_ne!(host.seq, earlier.seq);
    assert_idle(&power, 1);
    assert_idle(&power, 4);

    // Once the other operation ends, an ordinary action can select its slot again.
    one_send(
        &action(
            &mut power,
            120_120,
            PowerAction::Off {
                slot: slot(1),
                conn: B,
            },
        ),
        1,
        B,
        120_120,
    );
}

#[test]
fn excluded_individual_actions_are_noops_but_the_send_gate_still_reports_its_reason() {
    let mut power = connected();
    let action = PowerInput::Action(PowerAction::Off {
        slot: slot(0),
        conn: A,
    });
    assert_no_effects(&power.apply_with_selection(120_000, action, Ok(()), [false; Slot::COUNT]));
    assert_eq!(power.busy_slots(), [false; Slot::COUNT]);
    let output = power.apply_with_selection(
        120_001,
        action,
        Err(PowerBlock::DongleStopped),
        [false; Slot::COUNT],
    );
    assert!(sends(&output).is_empty());
    assert_eq!(blocks(&output), [PowerBlock::DongleStopped]);
    assert_idle(&power, 0);
}

#[test]
fn a_latched_dongle_stop_cancels_work_without_becoming_a_reconnect_only_reason() {
    let mut power = connected();
    connect(&mut power, 1, B, true, false);
    one_send(
        &action(&mut power, 120_000, PowerAction::AllOff),
        0,
        A,
        120_000,
    );
    let stopped = power.apply(
        120_100,
        PowerInput::DongleRemoved,
        Err(PowerBlock::DongleStopped),
    );
    assert!(sends(&stopped).is_empty());
    assert_eq!(blocks(&stopped), [PowerBlock::DongleStopped]);
    assert_eq!(power.busy_slots(), [false; Slot::COUNT]);
    assert_no_effects(&apply(&mut power, 120_200, PowerInput::Tick));
}

#[test]
fn gates_block_actions_and_report_multiple_dropped_sends_only_once() {
    for reason in [
        PowerBlock::HubRunning,
        PowerBlock::HubAppeared,
        PowerBlock::CaptureOverflow,
        PowerBlock::DongleStopped,
        PowerBlock::DongleMissing,
        PowerBlock::FeatureUnavailable,
        PowerBlock::Conflict(openut_runtime::operations::Conflict::Unpair),
    ] {
        for all_off in [false, true] {
            let mut power = connected();
            let action = if all_off {
                PowerAction::AllOff
            } else {
                PowerAction::Off {
                    slot: slot(0),
                    conn: A,
                }
            };
            let output = power.apply(120_000, PowerInput::Action(action), Err(reason));
            assert!(sends(&output).is_empty());
            assert!(marks(&output).is_empty());
            assert_eq!(blocks(&output), [reason]);
            assert_eq!(power.view().blocked, Some(reason));
            assert_idle(&power, 0);
        }
    }
    for reason in [PowerBlock::HubRunning, PowerBlock::DongleMissing] {
        let mut power = connected();
        connect(&mut power, 1, B, true, false);
        connect(&mut power, 2, ConnId(30), false, false);
        let mut pending = sends(&action(&mut power, 120_000, PowerAction::AllOff));
        pending.extend(sends(&apply(&mut power, 120_100, PowerInput::Tick)));
        pending.extend(sends(&apply(&mut power, 120_200, PowerInput::Tick)));
        assert_eq!(pending.len(), 3);
        let mut reasons = Vec::new();
        for (index, send) in pending.into_iter().enumerate() {
            let output = power.apply(
                120_300 + index as u64,
                PowerInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Dropped(DropReason::GateBroken),
                },
                Err(reason),
            );
            assert!(sends(&output).is_empty());
            assert!(marks(&output).is_empty());
            reasons.extend(blocks(&output));
        }
        assert_eq!(reasons, [reason]);
        assert_eq!(power.view().slots, [PowerState::Idle; 5]);
        assert_eq!(power.view().blocked, Some(reason));
    }
}

#[test]
fn lifecycle_inputs_cancel_an_all_off_queue_before_a_due_send() {
    for (input, reason) in [
        (PowerInput::HubAppeared, Some(PowerBlock::HubRunning)),
        (PowerInput::DongleRemoved, Some(PowerBlock::DongleMissing)),
        (PowerInput::Stopped, None),
    ] {
        let mut power = connected();
        connect(&mut power, 1, B, true, false);
        connect(&mut power, 2, ConnId(30), false, false);
        let first = one_send(
            &action(&mut power, 120_000, PowerAction::AllOff),
            0,
            A,
            120_000,
        );
        let cancelled = apply(&mut power, 120_100, input);
        assert!(sends(&cancelled).is_empty());
        assert!(marks(&cancelled).is_empty());
        assert_eq!(blocks(&cancelled), reason.into_iter().collect::<Vec<_>>());
        assert_eq!(power.view().slots, [PowerState::Idle; 5]);
        assert_no_effects(&apply(&mut power, 200_000, PowerInput::Tick));
        assert_no_effects(&outcome(&mut power, 200_010, first, SendOutcome::Sent));
        assert_no_effects(&disconnect(&mut power, 200_045, 0, A));
    }
}

#[test]
fn send_validity_cannot_survive_a_reused_slot_or_depend_on_host_and_wifi_changes() {
    let mut power = connected();
    let send = press(&mut power, 120_000);
    assert_eq!(
        send.validity(),
        Validity::Connection {
            conn: A,
            host: None,
            wifi: None
        }
    );
    let mut current = Current::default();
    current.connections[0] = Some(A);
    assert_eq!(send.validity().check(send.target, &current), Ok(()));
    current.host.0 = 999;
    current.wifi.0 = 999;
    assert_eq!(send.validity().check(send.target, &current), Ok(()));
    current.connections[0] = Some(B);
    assert_eq!(
        send.validity().check(send.target, &current),
        Err(DropReason::Disconnected)
    );
    current.connections[0] = None;
    assert_eq!(
        send.validity().check(send.target, &current),
        Err(DropReason::Disconnected)
    );
}

#[test]
fn a_power_intent_builds_only_one_addressed_apf_report_offline() {
    use openut_command::{Risk, TrackerAddress};

    let mut power = connected();
    let send = press(&mut power, 120_000);
    assert_eq!(send.id().spec().risk, Risk::UserActionOnly);
    // Explicitly synthetic, never obtained from a tracker or an external log.
    let fake_address = [1, 2, 3, 4, 5];
    let reports = send
        .build(TrackerAddress::from_bytes(fake_address))
        .unwrap();
    assert_eq!(reports.len(), 1);
    let bytes = reports[0].as_bytes_for_transport();
    assert_eq!(&bytes[..4], &[0x18, 15, 0x03, 0x23]);
    assert_eq!(&bytes[4..9], &fake_address);
    assert_eq!(&bytes[9..15], &[0, 1, 3, b'A', b'P', b'F']);
    assert!(bytes[15..].iter().all(|byte| *byte == 0));
}

fn notice(power: &mut Power, at_ms: u64, number: u8, conn: ConnId) -> Vec<PowerOutput> {
    apply(
        power,
        at_ms,
        PowerInput::PowerOffNotice {
            slot: slot(number),
            conn,
        },
    )
}

fn confirmed(output: &[PowerOutput]) -> usize {
    output
        .iter()
        .filter(|item| matches!(item, PowerOutput::Log(log) if log.kind == PowerLogKind::Confirmed))
        .count()
}

#[test]
fn power_notice_and_sent_or_failed_result_confirm_in_both_orders_then_mark_actual_cut_once() {
    for receipt in [SendOutcome::Sent, SendOutcome::Failed] {
        for notice_first in [false, true] {
            let mut power = connected();
            let send = press(&mut power, 120_000);
            let output = if notice_first {
                assert_eq!(confirmed(&notice(&mut power, 120_040, 0, A)), 0);
                outcome(&mut power, 120_050, send, receipt)
            } else {
                assert_no_effects(&outcome(&mut power, 120_010, send, receipt));
                notice(&mut power, 120_050, 0, A)
            };
            assert_eq!(confirmed(&output), 1);
            assert!(
                marks(&output).is_empty(),
                "a notice is not a disconnect marker"
            );
            assert_eq!(power.view().slots[0], PowerState::Busy);
            let output = apply(&mut power, 123_011, PowerInput::Tick);
            assert!(!output.iter().any(
                |item| matches!(item, PowerOutput::Log(log) if log.kind == PowerLogKind::TimedOut)
            ));
            assert_eq!(power.view().slots[0], PowerState::Busy);
            assert_eq!(
                marks(&disconnect(&mut power, 124_160, 0, A)),
                [(slot(0), A, 124_160, 124_160)]
            );
            assert_idle(&power, 0);
            assert!(marks(&disconnect(&mut power, 124_161, 0, A)).is_empty());
        }
    }
}

#[test]
fn notice_confirmation_accepts_wait_deadline_and_rejects_late_or_unrelated_notices() {
    let mut power = connected();
    let send = press(&mut power, 0);
    outcome(&mut power, 10, send, SendOutcome::Sent);
    assert_eq!(confirmed(&notice(&mut power, 20, 1, A)), 0);
    assert_eq!(confirmed(&notice(&mut power, 30, 0, B)), 0);
    assert_eq!(confirmed(&notice(&mut power, 3_010, 0, A)), 1);
    assert_eq!(confirmed(&notice(&mut power, 4_000, 0, A)), 0);
    assert_eq!(
        marks(&disconnect(&mut power, 13_010, 0, A)),
        [(slot(0), A, 13_010, 13_010)]
    );

    let mut power = connected();
    let send = press(&mut power, 0);
    outcome(&mut power, 10, send, SendOutcome::Sent);
    assert_eq!(confirmed(&notice(&mut power, 3_011, 0, A)), 0);
    assert_eq!(power.view().slots[0], PowerState::Failed);
    assert!(marks(&disconnect(&mut power, 3_020, 0, A)).is_empty());
}

#[test]
fn notice_cut_timeout_is_ten_seconds_and_duplicates_do_not_extend_it() {
    let mut power = connected();
    let send = press(&mut power, 0);
    outcome(&mut power, 10, send, SendOutcome::Sent);
    notice(&mut power, 50, 0, A);
    notice(&mut power, 8_000, 0, A);
    assert_no_effects(&apply(&mut power, 10_050, PowerInput::Tick));
    assert_eq!(power.view().slots[0], PowerState::Busy);
    let output = apply(&mut power, 10_051, PowerInput::Tick);
    assert!(output.iter().any(|item| matches!(item, PowerOutput::Log(log) if log.at_ms == 10_050 && log.kind == PowerLogKind::TimedOut)));
    assert_eq!(power.view().slots[0], PowerState::Failed);
    assert!(marks(&disconnect(&mut power, 10_052, 0, A)).is_empty());
}

#[test]
fn queued_notice_dropped_or_late_receipt_never_confirms_or_marks() {
    for cut_first in [false, true] {
        let mut power = connected();
        let send = press(&mut power, 0);
        notice(&mut power, 40, 0, A);
        if cut_first {
            disconnect(&mut power, 50, 0, A);
        }
        let output = outcome(
            &mut power,
            60,
            send,
            SendOutcome::Dropped(DropReason::Disconnected),
        );
        assert_eq!(confirmed(&output), 0);
        assert!(marks(&output).is_empty());
        assert_idle(&power, 0);
    }
    let mut power = connected();
    let send = press(&mut power, 0);
    notice(&mut power, 40, 0, A);
    assert_no_effects(&apply(&mut power, 3_041, PowerInput::Tick));
    assert_eq!(power.view().slots[0], PowerState::Busy);
    let output = outcome(&mut power, 3_042, send, SendOutcome::Sent);
    assert_eq!(confirmed(&output), 0);
    assert!(marks(&output).is_empty());
    // An old notice cannot confirm this receipt; its ordinary cut wait remains.
    assert_eq!(power.view().slots[0], PowerState::Busy);
    apply(&mut power, 6_043, PowerInput::Tick);
    assert_eq!(power.view().slots[0], PowerState::Failed);
}

#[test]
fn queued_notice_can_precede_receipt_by_exactly_wait_time() {
    let mut power = connected();
    let send = press(&mut power, 0);
    notice(&mut power, 40, 0, A);
    assert_eq!(
        confirmed(&outcome(&mut power, 3_040, send, SendOutcome::Failed)),
        1
    );
    assert_eq!(
        marks(&disconnect(&mut power, 10_040, 0, A)),
        [(slot(0), A, 10_040, 10_040)]
    );
}

#[test]
fn next_connection_notice_cannot_confirm_an_old_request() {
    let mut power = connected();
    let send = press(&mut power, 0);
    outcome(&mut power, 10, send, SendOutcome::Sent);
    apply(
        &mut power,
        20,
        PowerInput::Connected {
            target: target(0),
            conn: B,
            host: false,
            usb: false,
            identified: true,
        },
    );
    assert_eq!(confirmed(&notice(&mut power, 30, 0, B)), 0);
    assert_eq!(confirmed(&notice(&mut power, 40, 0, A)), 0);
    assert_idle(&power, 0);
}

#[test]
fn queued_notice_then_cut_then_receipt_keeps_the_cut_timestamp() {
    for receipt in [SendOutcome::Sent, SendOutcome::Failed] {
        let mut power = connected();
        let send = press(&mut power, 120_000);
        assert_no_effects(&notice(&mut power, 120_040, 0, A));
        assert_no_effects(&disconnect(&mut power, 120_050, 0, A));
        let output = outcome(&mut power, 120_060, send, receipt);
        assert_eq!(marks(&output), [(slot(0), A, 120_050, 120_060)]);
        assert_idle(&power, 0);
    }
}

#[test]
fn fast_notice_and_cut_preserve_the_actual_marker_time_and_suppress_r4() {
    use openut_core::engine::{Engine, EngineConfig, Output};
    use openut_core::event::{PoseStatus, Timed};
    use openut_core::rules::{RuleId, Step};
    use openut_core::time::{LogTime, UtcOffset};
    use openut_core::tracker::Serial;

    let mut power = connected();
    let send = press(&mut power, 120_000);
    outcome(&mut power, 120_000, send, SendOutcome::Sent);
    assert_eq!(confirmed(&notice(&mut power, 120_035, 0, A)), 1);
    assert_eq!(power.view().slots[0], PowerState::Busy);
    let output = disconnect(&mut power, 120_043, 0, A);
    assert_eq!(marks(&output), [(slot(0), A, 120_043, 120_043)]);
    assert_idle(&power, 0);

    let raised = |forward_marker| {
        let mut config = EngineConfig::default();
        config.rules.r4.burst_s = 0;
        let mut engine = Engine::new(config);
        let timed = |at, event| Timed {
            at: LogTime(at),
            offset: UtcOffset(0),
            event,
        };
        engine.apply(timed(0, Event::ServerStarted));
        engine.apply(timed(
            0,
            Event::TrackerAdded {
                tracker: TrackerKey(0),
                usb: false,
            },
        ));
        engine.apply(timed(
            0,
            Event::SerialKnown {
                tracker: TrackerKey(0),
                serial: Serial("SYNTHETIC-FAST-POWER".into()),
                hub_number: None,
                firmware: None,
            },
        ));
        engine.apply(timed(
            1,
            Event::Pose {
                tracker: TrackerKey(0),
                status: PoseStatus::Ok,
            },
        ));
        engine.apply(timed(
            120_043,
            Event::TrackerRemoved {
                tracker: TrackerKey(0),
                usb: false,
            },
        ));
        if forward_marker {
            for item in &output {
                if let PowerOutput::UserPowerOff(mark) = item {
                    engine.apply_ordered(
                        timed(mark.at_ms as i64, mark.event()),
                        LogTime(mark.ordered_at_ms as i64),
                    );
                }
            }
        }
        engine.advance_to(LogTime(200_000));
        engine.drain().into_iter().filter(|row|matches!(row, Output::Detection(detection) if detection.rule == RuleId::R4 && detection.step == Step::Raised)).count()
    };
    assert_eq!(raised(true), 0);
    assert_eq!(
        raised(false),
        1,
        "control confirms the replay can detect an unmarked cut"
    );
}
