use openut_command::CommandId;
use openut_dongle::record::TrackerLabel;
use openut_runtime::exit::{
    EXIT_MARGIN_MS, ExitFailureReason, ExitLogKind, ExitNotSentReason, ExitSuccess,
    should_confirm_exit,
};
use openut_runtime::power::{
    Power, PowerAction, PowerBlock, PowerConfig, PowerInput, PowerLogKind, PowerOutput, PowerSend,
};
use openut_runtime::{ConnId, DropReason, SendOutcome, Slot, Target};

fn slot(index: u8) -> Slot {
    Slot::new(index).unwrap()
}

fn conn(index: u8) -> ConnId {
    ConnId(u64::from(index) + 10)
}

fn target(index: u8) -> Target {
    Target {
        slot: slot(index),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

fn connected(power: &mut Power, at: u64, index: u8, host: bool, usb: bool) {
    let output = power.apply(
        at,
        PowerInput::Connected {
            target: target(index),
            conn: conn(index),
            host,
            usb,
            identified: true,
        },
        Ok(()),
    );
    assert!(sends(&output).is_empty());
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

fn tick(power: &mut Power, at: u64) -> Vec<PowerOutput> {
    power.apply(at, PowerInput::Tick, Ok(()))
}

fn outcome(power: &mut Power, at: u64, send: PowerSend, outcome: SendOutcome) -> Vec<PowerOutput> {
    power.apply(at, PowerInput::SendOutcome { send, outcome }, Ok(()))
}

fn disconnect(power: &mut Power, at: u64, index: u8) -> Vec<PowerOutput> {
    power.apply(
        at,
        PowerInput::Disconnected {
            slot: slot(index),
            conn: conn(index),
        },
        Ok(()),
    )
}

fn one() -> Power {
    let mut power = Power::new(PowerConfig::default());
    connected(&mut power, 0, 0, false, false);
    power
}

fn identification(power: &mut Power, at: u64, index: u8, identified: bool) -> Vec<PowerOutput> {
    power.apply(
        at,
        PowerInput::Connected {
            target: target(index),
            conn: conn(index),
            host: false,
            usb: false,
            identified,
        },
        Ok(()),
    )
}

#[test]
fn t0_identifying_members_are_skipped_and_stay_failures_after_later_identification() {
    let mut power = one();
    assert!(sends(&identification(&mut power, 0, 2, false)).is_empty());
    let mut output = power.begin_exit(120_000, Ok(()), [false; Slot::COUNT]);
    let queued = sends(&output);
    assert_eq!(queued.len(), 1);
    assert_eq!((queued[0].target, queued[0].conn), (target(0), conn(0)));
    let progress = power.exit_progress().unwrap();
    assert_eq!(
        (
            progress.send_count,
            progress.wait_count,
            progress.skipped_count
        ),
        (1, 0, 1)
    );
    assert_eq!(progress.deadline_ms, Some(125_000));
    assert!(power.exit_result().is_none());

    let identified = identification(&mut power, 120_005, 2, true);
    assert!(sends(&identified).is_empty(), "T0 membership is fixed");
    output.extend(identified);
    output.extend(outcome(&mut power, 120_010, queued[0], SendOutcome::Sent));
    output.extend(power.apply(
        120_020,
        PowerInput::PowerOffNotice {
            slot: slot(0),
            conn: conn(0),
        },
        Ok(()),
    ));
    let result = *power.exit_result().unwrap();
    assert_eq!(result.failed_count(), 1);
    assert_eq!(result.successes[0], Some(ExitSuccess::Notice));
    let failure = result.failures[2].unwrap();
    assert_eq!((failure.target, failure.conn), (target(2), conn(2)));
    assert_eq!(
        failure.reason,
        ExitFailureReason::NotSent(ExitNotSentReason::Identifying)
    );
    let lines = output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::ExitLog(log) => Some(log.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("T0 送る=1 待つ=0 送らなかった=1 上限まで=5000 ms"));
    assert!(lines[1].contains("切れなかった=1 枠2:名乗り待ち"));
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("serial") || line.contains("ConnId"))
    );
    assert!(sends(&tick(&mut power, 200_000)).is_empty());
    assert_eq!(power.exit_result(), Some(&result));
}

#[test]
fn identifying_only_exit_still_requires_confirmation_but_finishes_without_waiting() {
    let mut power = Power::new(PowerConfig::default());
    identification(&mut power, 0, 2, false);
    assert!(!power.view().all_off_enabled);
    assert!(
        should_confirm_exit(true, None, false, 1),
        "the exit dialog counts identifying dongle connections"
    );
    assert!(power.prepare_exit());
    let output = power.begin_exit(120_000, Ok(()), [false; Slot::COUNT]);
    assert!(sends(&output).is_empty());
    let progress = power.exit_progress().unwrap();
    assert_eq!(
        (
            progress.t0_ms,
            progress.send_count,
            progress.wait_count,
            progress.skipped_count,
            progress.deadline_ms,
        ),
        (120_000, 0, 0, 1, None)
    );
    let result = power.exit_result().unwrap();
    assert_eq!(result.failed_count(), 1);
    assert_eq!(
        result.failures[2].unwrap().reason,
        ExitFailureReason::NotSent(ExitNotSentReason::Identifying)
    );
    assert_eq!(
        output
            .iter()
            .filter(|item| matches!(item, PowerOutput::ExitLog(_)))
            .count(),
        2,
        "T0 and the immediate result are both logged"
    );
}

#[test]
fn identification_completed_during_cleanup_is_selected_when_t0_begins() {
    let mut power = Power::new(PowerConfig::default());
    identification(&mut power, 0, 2, false);
    assert!(power.prepare_exit());
    assert!(sends(&identification(&mut power, 123_000, 2, true)).is_empty());
    assert!(!power.view().identifying[2]);
    assert!(power.exit_progress().is_none());
    let output = power.begin_exit(124_000, Ok(()), [false; Slot::COUNT]);
    let queued = sends(&output);
    assert_eq!(queued.len(), 1);
    assert_eq!(
        (queued[0].target, queued[0].conn, queued[0].at_ms),
        (target(2), conn(2), 124_000)
    );
    let progress = power.exit_progress().unwrap();
    assert_eq!(
        (
            progress.send_count,
            progress.wait_count,
            progress.skipped_count
        ),
        (1, 0, 0)
    );
    assert_eq!(progress.deadline_ms, Some(129_000));
    assert!(power.exit_result().is_none());
}

#[test]
fn t0_follows_cleanup_and_selects_current_connections_including_late_adoptions() {
    let mut power = one();
    assert!(power.prepare_exit());
    assert!(!power.prepare_exit());
    assert!(sends(&tick(&mut power, 120_000)).is_empty());
    assert!(
        sends(&power.apply(121_000, PowerInput::Action(PowerAction::AllOff), Ok(()))).is_empty()
    );
    connected(&mut power, 124_000, 1, true, false);
    connected(&mut power, 124_000, 2, false, true);
    assert!(power.exit_progress().is_none());
    let output = power.begin_exit(124_000, Ok(()), [false; 5]);
    let progress = power.exit_progress().unwrap();
    assert_eq!(
        (
            progress.t0_ms,
            progress.send_count,
            progress.wait_count,
            progress.skipped_count
        ),
        (124_000, 2, 0, 0)
    );
    assert_eq!(
        progress.deadline_ms,
        Some(124_000 + 100 + 3_000 + EXIT_MARGIN_MS)
    );
    assert_eq!(sends(&output).len(), 1);
    assert_eq!(sends(&output)[0].target.slot, slot(0));
    assert!(output.iter().any(|item| matches!(item, PowerOutput::ExitLog(log) if log.kind == ExitLogKind::Started(progress))));
    assert!(power.begin_exit(130_000, Ok(()), [false; 5]).is_empty());
    assert_eq!(power.exit_progress().unwrap(), progress);
}

#[test]
fn clients_precede_host_and_each_result_order_counts_one_power_off() {
    for cut_first in [false, true] {
        for result in [SendOutcome::Sent, SendOutcome::Failed] {
            let mut power = Power::new(PowerConfig::default());
            connected(&mut power, 0, 0, true, false);
            connected(&mut power, 0, 1, false, false);
            connected(&mut power, 0, 2, false, false);
            connected(&mut power, 0, 3, false, true);
            let mut queued = sends(&power.begin_exit(120_000, Ok(()), [false; 5]));
            assert!(sends(&tick(&mut power, 120_099)).is_empty());
            queued.extend(sends(&tick(&mut power, 120_100)));
            queued.extend(sends(&tick(&mut power, 120_200)));
            assert_eq!(
                queued
                    .iter()
                    .map(|send| send.target.slot)
                    .collect::<Vec<_>>(),
                [slot(1), slot(2), slot(0)]
            );
            assert_eq!(
                queued.iter().map(|send| send.at_ms).collect::<Vec<_>>(),
                [120_000, 120_100, 120_200]
            );
            assert!(queued.iter().all(|send| send.id() == CommandId::Tc41));
            let mut marks = Vec::new();
            for (i, send) in queued.into_iter().enumerate() {
                let at = 120_300 + i as u64 * 100;
                let index = send.target.slot.number();
                let mut output = if cut_first {
                    disconnect(&mut power, at, index)
                } else {
                    outcome(&mut power, at, send, result)
                };
                output.extend(if cut_first {
                    outcome(&mut power, at + 20, send, result)
                } else {
                    disconnect(&mut power, at + 20, index)
                });
                marks.extend(output.into_iter().filter_map(|item| match item {
                    PowerOutput::UserPowerOff(mark) => Some((mark.slot, mark.conn)),
                    _ => None,
                }));
            }
            assert_eq!(
                marks,
                [(slot(1), conn(1)), (slot(2), conn(2)), (slot(0), conn(0))]
            );
            assert!(power.exit_result().unwrap().all_off());
            assert!(sends(&tick(&mut power, 200_000)).is_empty());
        }
    }
}

#[test]
fn an_existing_send_is_waited_on_a_previous_failure_retries_and_unpair_is_skipped() {
    let mut power = one();
    connected(&mut power, 0, 1, false, false);
    connected(&mut power, 0, 2, true, false);
    let first = sends(&power.apply(
        100_000,
        PowerInput::Action(PowerAction::Off {
            slot: slot(1),
            conn: conn(1),
        }),
        Ok(()),
    ))[0];
    outcome(&mut power, 100_010, first, SendOutcome::Sent);
    tick(&mut power, 103_011);
    let waiting = sends(&power.apply(
        119_990,
        PowerInput::Action(PowerAction::Off {
            slot: slot(0),
            conn: conn(0),
        }),
        Ok(()),
    ))[0];
    outcome(&mut power, 119_995, waiting, SendOutcome::Sent);
    let mut unpairing = [false; 5];
    unpairing[2] = true;
    let output = power.begin_exit(120_000, Ok(()), unpairing);
    let new = sends(&output);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].target.slot, slot(1));
    assert_ne!(new[0].seq, first.seq);
    let progress = power.exit_progress().unwrap();
    assert_eq!(
        (
            progress.send_count,
            progress.wait_count,
            progress.skipped_count
        ),
        (1, 1, 1)
    );
    assert_eq!(progress.deadline_ms, Some(125_100));
    assert!(power.exit_result().is_none());
    disconnect(&mut power, 120_045, 0);
    outcome(&mut power, 120_050, new[0], SendOutcome::Sent);
    disconnect(&mut power, 120_090, 1);
    let result = power.exit_result().unwrap();
    assert_eq!(result.failed_count(), 1);
    assert_eq!(
        result.failures[2].unwrap().reason,
        ExitFailureReason::NotSent(ExitNotSentReason::Unpairing)
    );
    assert!(sends(&tick(&mut power, 200_000)).is_empty());
}

#[test]
fn timeout_and_dropped_outcomes_keep_their_reasons_and_inclusive_wait_boundary() {
    let mut power = one();
    let send = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
    outcome(&mut power, 120_010, send, SendOutcome::Failed);
    tick(&mut power, 123_010);
    assert!(power.exit_result().is_none());
    tick(&mut power, 123_011);
    assert_eq!(
        power.exit_result().unwrap().failures[0].unwrap().reason,
        ExitFailureReason::Failed
    );
    for reason in [
        DropReason::Disconnected,
        DropReason::Stopped,
        DropReason::GateBroken,
    ] {
        let mut power = one();
        let send = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
        outcome(&mut power, 120_010, send, SendOutcome::Dropped(reason));
        assert_eq!(
            power.exit_result().unwrap().failures[0].unwrap().reason,
            ExitFailureReason::Dropped(reason)
        );
    }
}

#[test]
fn queued_only_exit_has_a_t0_and_expires_only_after_its_deadline() {
    let mut power = one();
    connected(&mut power, 0, 1, true, false);
    let mut old = sends(&power.apply(100_000, PowerInput::Action(PowerAction::AllOff), Ok(())));
    old.extend(sends(&tick(&mut power, 100_100)));
    assert_eq!(old.len(), 2);
    assert!(sends(&power.begin_exit(120_000, Ok(()), [false; 5])).is_empty());
    let progress = power.exit_progress().unwrap();
    assert_eq!((progress.send_count, progress.wait_count), (0, 2));
    assert_eq!(progress.deadline_ms, Some(125_100));
    tick(&mut power, 125_100);
    assert!(power.exit_result().is_none());
    let done = tick(&mut power, 125_101);
    let frozen = *power.exit_result().unwrap();
    assert_eq!(frozen.failed_count(), 2);
    assert!(
        frozen
            .failures
            .iter()
            .flatten()
            .all(|failure| failure.reason == ExitFailureReason::Deadline)
    );
    assert_eq!(done.iter().filter(|item| matches!(item, PowerOutput::ExitLog(log) if matches!(log.kind, ExitLogKind::Finished(_)))).count(),1);
    // Ordinary power reconciliation still emits its mark after the exit result is frozen.
    outcome(&mut power, 125_110, old[0], SendOutcome::Sent);
    let late = disconnect(&mut power, 125_140, 0);
    assert!(
        late.iter()
            .any(|item| matches!(item, PowerOutput::UserPowerOff(_)))
    );
    assert_eq!(power.exit_result(), Some(&frozen));
    assert!(
        !late
            .iter()
            .any(|item| matches!(item, PowerOutput::ExitLog(_)))
    );
}

#[test]
fn upper_limit_stops_unissued_requests_and_owns_failures_without_future_members() {
    let mut power = one();
    connected(&mut power, 0, 1, true, false);
    let first = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
    // No tick can dispatch the second request before a stalled caller resumes after the upper limit.
    let done = tick(&mut power, 125_101);
    assert!(sends(&done).is_empty());
    assert_eq!(power.exit_result().unwrap().failed_count(), 2);
    let frozen = *power.exit_result().unwrap();
    connected(&mut power, 126_000, 3, false, false);
    outcome(&mut power, 126_010, first, SendOutcome::Failed);
    disconnect(&mut power, 126_020, 0);
    assert!(sends(&tick(&mut power, 200_000)).is_empty());
    assert_eq!(power.exit_result(), Some(&frozen));
}

#[test]
fn deadline_timestamp_receipts_are_accepted_before_the_upper_limit() {
    let mut power = one();
    let send = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
    assert_eq!(power.exit_progress().unwrap().deadline_ms, Some(125_000));
    // The transport result was held until the very last millisecond, then the cut arrives there too.
    outcome(&mut power, 125_000, send, SendOutcome::Sent);
    disconnect(&mut power, 125_000, 0);
    assert!(power.exit_result().unwrap().all_off());
}

#[test]
fn skipped_only_or_empty_exit_finishes_immediately_without_a_deadline() {
    for reason in [
        PowerBlock::HubRunning,
        PowerBlock::HubAppeared,
        PowerBlock::DongleStopped,
        PowerBlock::FeatureUnavailable,
    ] {
        let mut power = one();
        let output = power.begin_exit(120_000, Err(reason), [false; 5]);
        assert!(sends(&output).is_empty());
        assert_eq!(power.exit_progress().unwrap().deadline_ms, None);
        assert_eq!(
            power.exit_result().unwrap().failures[0].unwrap().reason,
            ExitFailureReason::NotSent(ExitNotSentReason::Blocked(reason))
        );
    }
    let mut power = one();
    let output = power.begin_exit(120_000, Ok(()), [true; 5]);
    assert!(sends(&output).is_empty());
    assert_eq!(power.exit_result().unwrap().failed_count(), 1);
    assert_eq!(power.exit_progress().unwrap().deadline_ms, None);
    let mut empty = Power::new(PowerConfig::default());
    connected(&mut empty, 0, 2, false, true);
    assert!(sends(&empty.begin_exit(120_000, Ok(()), [false; 5])).is_empty());
    assert!(empty.exit_result().unwrap().all_off());
}

#[test]
fn reused_connections_and_silent_queued_expiry_cannot_leave_exit_pending() {
    let mut power = one();
    let send = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
    let output = power.apply(
        120_010,
        PowerInput::Connected {
            target: target(0),
            conn: ConnId(99),
            host: false,
            usb: false,
            identified: true,
        },
        Ok(()),
    );
    assert!(sends(&output).is_empty());
    assert_eq!(
        power.exit_result().unwrap().failures[0].unwrap().conn,
        conn(0)
    );
    let frozen = *power.exit_result().unwrap();
    outcome(&mut power, 120_020, send, SendOutcome::Sent);
    assert_eq!(power.exit_result(), Some(&frozen));
    let mut power = one();
    power.begin_exit(120_000, Ok(()), [false; 5]);
    disconnect(&mut power, 120_045, 0);
    tick(&mut power, 123_046);
    assert_eq!(
        power.exit_result().unwrap().failures[0].unwrap().reason,
        ExitFailureReason::Failed
    );
}

#[test]
fn exit_logs_include_t0_counts_and_reasons_without_identity_material() {
    let mut power = one();
    let mut output = power.begin_exit(120_000, Ok(()), [false; 5]);
    output.extend(tick(&mut power, 125_001));
    let lines: Vec<_> = output
        .iter()
        .filter_map(|item| match item {
            PowerOutput::ExitLog(log) => Some(log.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("T0 送る=1 待つ=0 送らなかった=0 上限まで=5000 ms"));
    assert!(lines[1].contains("切れなかった=1 枠0:Deadline"));
    assert!(
        !lines.iter().any(|line| line.contains("SYNTH")
            || line.contains("serial")
            || line.contains("ConnId"))
    );
    assert!(
        output
            .iter()
            .any(|item| matches!(item,PowerOutput::Log(log) if log.kind==PowerLogKind::Queued))
    );
}

#[test]
fn preparing_exit_defers_preexisting_scheduled_commands_without_duplicating_them() {
    let mut power = one();
    connected(&mut power, 0, 1, true, false);
    let old = sends(&power.apply(100_000, PowerInput::Action(PowerAction::AllOff), Ok(())));
    assert_eq!(old.len(), 1);
    assert!(power.prepare_exit());
    assert!(sends(&tick(&mut power, 100_100)).is_empty());
    assert!(sends(&tick(&mut power, 120_000)).is_empty());
    let output = power.begin_exit(124_000, Ok(()), [false; 5]);
    let deferred = sends(&output);
    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0].target.slot, slot(1));
    assert_eq!(deferred[0].at_ms, 124_000);
    assert_eq!(deferred[0].seq.0, old[0].seq.0 + 1);
    let progress = power.exit_progress().unwrap();
    assert_eq!((progress.send_count, progress.wait_count), (0, 2));
    assert_eq!(progress.deadline_ms, Some(129_100));
    assert!(sends(&tick(&mut power, 124_100)).is_empty());
}

#[test]
fn a_late_tick_preserves_an_earlier_power_timeout_before_the_outer_limit() {
    let mut power = one();
    connected(&mut power, 0, 1, true, false);
    let first = sends(&power.begin_exit(120_000, Ok(()), [false; 5]))[0];
    outcome(&mut power, 120_010, first, SendOutcome::Sent);
    // No intermediate tick: slot 0's ordinary wait expires before the outer exit limit.
    let output = tick(&mut power, 130_000);
    assert!(sends(&output).is_empty());
    let result = power.exit_result().unwrap();
    assert_eq!(
        result.failures[0].unwrap().reason,
        ExitFailureReason::Failed
    );
    assert_eq!(
        result.failures[1].unwrap().reason,
        ExitFailureReason::Deadline
    );
}

#[test]
fn t0_requests_the_new_connection_while_an_ended_old_connection_awaits_its_result() {
    for (old_result_first, old_result_at) in [
        (true, 120_040),
        (false, 120_070),
        (false, 123_010),
        (false, 123_011),
    ] {
        let mut power = one();
        let old = sends(&power.apply(
            120_000,
            PowerInput::Action(PowerAction::Off {
                slot: slot(0),
                conn: conn(0),
            }),
            Ok(()),
        ))[0];
        disconnect(&mut power, 120_010, 0);
        power.apply(
            120_020,
            PowerInput::Connected {
                target: target(0),
                conn: ConnId(99),
                host: false,
                usb: false,
                identified: true,
            },
            Ok(()),
        );
        let new = sends(&power.begin_exit(120_030, Ok(()), [false; 5]));
        assert_eq!(new.len(), 1);
        let new = new[0];
        assert_eq!(new.conn, ConnId(99));
        assert_ne!(new.seq, old.seq);
        assert_eq!(
            (
                power.exit_progress().unwrap().send_count,
                power.exit_progress().unwrap().wait_count
            ),
            (1, 0)
        );
        if old_result_first {
            let output = outcome(&mut power, old_result_at, old, SendOutcome::Sent);
            assert!(output.iter().any(|item|matches!(item,PowerOutput::UserPowerOff(mark) if mark.conn==conn(0) && mark.at_ms==120_010)));
            assert!(power.exit_result().is_none());
        }
        outcome(&mut power, 120_050, new, SendOutcome::Sent);
        let output = power.apply(
            120_060,
            PowerInput::Disconnected {
                slot: slot(0),
                conn: ConnId(99),
            },
            Ok(()),
        );
        assert!(
            output.iter().any(
                |item| matches!(item,PowerOutput::UserPowerOff(mark) if mark.conn==ConnId(99))
            )
        );
        assert!(power.exit_result().unwrap().all_off());
        if !old_result_first {
            let output = outcome(&mut power, old_result_at, old, SendOutcome::Failed);
            assert_eq!(
                output.iter().any(|item|matches!(item,PowerOutput::UserPowerOff(mark) if mark.conn==conn(0) && mark.at_ms==120_010)),
                old_result_at <= 123_010,
            );
            assert!(power.exit_result().unwrap().all_off());
        }
    }
}

#[test]
fn exit_finishes_on_notices_without_waiting_for_physical_disconnects() {
    for missing in [None, Some(0)] {
        let mut power = Power::new(PowerConfig::default());
        connected(&mut power, 0, 0, true, false);
        connected(&mut power, 0, 1, false, false);
        connected(&mut power, 0, 2, false, false);
        let mut sends_now = sends(&power.begin_exit(120_000, Ok(()), [false; 5]));
        let deadline = power.exit_progress().unwrap().deadline_ms;
        assert_eq!(deadline, Some(125_200), "outer EX-1 limit is unchanged");
        let mut sequence = Vec::new();
        for offset in [0, 100, 200] {
            if offset != 0 {
                sends_now.extend(sends(&tick(&mut power, 120_000 + offset)));
            }
            let send = sends_now.pop().unwrap();
            sequence.push(send.target.slot.number());
            outcome(&mut power, send.at_ms, send, SendOutcome::Sent);
            if missing != Some(send.target.slot.number()) {
                power.apply(
                    send.at_ms + 40,
                    PowerInput::PowerOffNotice {
                        slot: send.target.slot,
                        conn: send.conn,
                    },
                    Ok(()),
                );
            }
        }
        assert_eq!(sequence, [1, 2, 0]);
        if missing.is_none() {
            assert!(power.exit_result().unwrap().all_off());
            assert_eq!(
                power.exit_result().unwrap().successes[..3],
                [Some(openut_runtime::exit::ExitSuccess::Notice); 3]
            );
        } else {
            assert!(power.exit_result().is_none());
            tick(&mut power, 123_201);
            assert_eq!(power.exit_result().unwrap().failed_count(), 1);
            assert_eq!(
                power.exit_result().unwrap().failures[0].unwrap().reason,
                ExitFailureReason::Failed
            );
        }
    }
}

#[test]
fn exit_inherits_an_already_confirmed_power_action_as_notice_success() {
    let mut power = one();
    let send = sends(&power.apply(100, PowerInput::Action(PowerAction::AllOff), Ok(())))[0];
    outcome(&mut power, 110, send, SendOutcome::Sent);
    power.apply(
        140,
        PowerInput::PowerOffNotice {
            slot: slot(0),
            conn: conn(0),
        },
        Ok(()),
    );
    let output = power.begin_exit(150, Ok(()), [false; 5]);
    assert!(sends(&output).is_empty());
    assert!(power.exit_result().unwrap().all_off());
    assert_eq!(
        power.exit_result().unwrap().successes[0],
        Some(openut_runtime::exit::ExitSuccess::Notice)
    );
}
