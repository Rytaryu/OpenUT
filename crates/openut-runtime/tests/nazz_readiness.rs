use openut_command::CommandId;
use openut_core::event::Event;
use openut_core::tracker::Serial;
use openut_dongle::record::TrackerLabel;
use openut_runtime::exit::{ExitFailureReason, ExitNotSentReason};
use openut_runtime::power::{Power, PowerAction, PowerInput, PowerOutput};
use openut_runtime::{
    IdentifyCompletion, Input, LogKind, Output, Runtime, RuntimeLog, SendKind, Slot, SlotPhase,
    Target,
};

const PRIVATE_SERIAL: &str = "synthetic-nazz-private-serial";
const PRIVATE_FIRMWARE: &str = "synthetic-nazz-private-firmware";
const HOST_START: [SendKind; 8] = [
    SendKind::AssignNumber,
    SendKind::Atw,
    SendKind::CameraRate,
    SendKind::SyncClock,
    SendKind::WifiCountry,
    SendKind::Fw2,
    SendKind::StartHost,
    SendKind::DisableAutoSleep,
];
const CLIENT_START: [SendKind; 8] = [
    SendKind::AssignNumber,
    SendKind::Atw,
    SendKind::CameraRate,
    SendKind::SyncClock,
    SendKind::WifiCountry,
    SendKind::Fw2,
    SendKind::StartClient,
    SendKind::DisableAutoSleep,
];
const K4_IDS: [CommandId; 8] = [
    CommandId::Tc05,
    CommandId::Tc08,
    CommandId::Tc07,
    CommandId::Tc06,
    CommandId::Tc11,
    CommandId::Tc09,
    CommandId::Tc02,
    CommandId::Tc10,
];

fn target(number: u8) -> Target {
    Target {
        slot: Slot::new(number).expect("valid synthetic slot"),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn connection_fields(number: u8, connected_ms: u64, fields_ms: u64) -> Vec<(u64, Input)> {
    let slot = target(number).slot;
    let mut inputs = vec![(connected_ms, Input::Connected(target(number)))];
    inputs.extend((0..5).map(|_| (fields_ms, Input::IdentityField(slot))));
    inputs.push((
        fields_ms,
        Input::Serial {
            slot,
            serial: Serial(PRIVATE_SERIAL.to_owned()),
        },
    ));
    inputs.push((
        fields_ms,
        Input::Firmware {
            slot,
            firmware: PRIVATE_FIRMWARE.to_owned(),
        },
    ));
    inputs
}

fn replay(inputs: &[(u64, Input)], end_ms: u64, ticked: bool) -> (Runtime, Vec<Output>) {
    let mut runtime = Runtime::new(Default::default());
    let mut trace = runtime.start(0);
    let mut tick = 100;
    for (at_ms, input) in inputs {
        if ticked {
            while tick <= *at_ms {
                trace.extend(runtime.advance_to(tick));
                tick += 100;
            }
        }
        trace.extend(runtime.apply(*at_ms, input.clone()));
    }
    if ticked {
        while tick <= end_ms {
            trace.extend(runtime.advance_to(tick));
            tick += 100;
        }
    }
    trace.extend(runtime.advance_to(end_ms));
    (runtime, trace)
}

fn cadence_independent(inputs: &[(u64, Input)], end_ms: u64) -> (Runtime, Vec<Output>) {
    let (sparse, expected) = replay(inputs, end_ms, false);
    let (ticked, actual) = replay(inputs, end_ms, true);
    assert_eq!(actual, expected);
    assert_eq!(ticked.snapshot(), sparse.snapshot());
    assert_eq!(ticked.current(), sparse.current());
    for number in 0..5 {
        let slot = target(number).slot;
        assert_eq!(ticked.is_identified(slot), sparse.is_identified(slot));
    }
    for log in logs(&expected) {
        assert!(!log.to_string().contains("NAZZ なしの待機期限"));
        assert!(!log.to_string().contains(PRIVATE_SERIAL));
        assert!(!log.to_string().contains(PRIVATE_FIRMWARE));
    }
    (sparse, expected)
}

fn logs(trace: &[Output]) -> Vec<RuntimeLog> {
    trace
        .iter()
        .filter_map(|item| match item {
            Output::Log(log) => Some(*log),
            _ => None,
        })
        .collect()
}

fn assert_no_start(runtime: &Runtime, trace: &[Output], number: u8) {
    assert_eq!(
        runtime.snapshot().slots[number as usize],
        SlotPhase::Identifying
    );
    assert!(!runtime.is_identified(target(number).slot));
    assert_eq!(runtime.snapshot().host, None);
    assert!(!trace.iter().any(|item| matches!(item, Output::Send(_))));
    assert!(!trace.iter().any(|item| matches!(
        item,
        Output::Event(Event::HostAssigned { .. })
            | Output::Log(RuntimeLog {
                kind: LogKind::IdentifyCompleted { .. },
                ..
            })
    )));
}

fn assert_start(trace: &[Output], number: u8, at_ms: u64, kinds: [SendKind; 8]) {
    let actual: Vec<_> = trace
        .iter()
        .filter_map(|item| match item {
            Output::Send(send) if send.target.slot == target(number).slot => {
                Some((send.at_ms, send.kind, send.id()))
            }
            _ => None,
        })
        .collect();
    let expected: Vec<_> = kinds
        .into_iter()
        .zip(K4_IDS)
        .map(|(kind, id)| (at_ms, kind, id))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn seven_early_device_fields_do_not_start_before_the_end_marker() {
    let inputs = connection_fields(0, 0, 100);
    let (runtime, trace) = cadence_independent(&inputs, 5_000);
    assert_no_start(&runtime, &trace, 0);
    assert!(!runtime.snapshot().identify_stalled[0]);
    assert!(logs(&trace).is_empty());

    let mut completed = inputs;
    completed.push((5_000, Input::IdentityComplete(target(0).slot)));
    let (runtime, trace) = cadence_independent(&completed, 6_001);
    assert!(runtime.is_identified(target(0).slot));
    assert_eq!(runtime.snapshot().host, Some(target(0).slot));
    assert_start(&trace, 0, 6_000, HOST_START);
    let completion = logs(&trace);
    assert_eq!(completion.len(), 1);
    assert_eq!(completion[0].at_ms, 5_000);
    assert_eq!(
        completion[0].kind,
        LogKind::IdentifyCompleted {
            reason: IdentifyCompletion::EndMarker,
            elapsed_ms: 5_000,
        }
    );
    assert!(completion[0].to_string().contains("理由: NAZZ"));
}

#[test]
fn stalled_initialization_reports_only_counts_and_elapsed_time_once() {
    let inputs = connection_fields(0, 0, 100);
    let (runtime, trace) = cadence_independent(&inputs, 30_000);
    assert_no_start(&runtime, &trace, 0);
    let stalled = logs(&trace);
    assert_eq!(stalled.len(), 1);
    assert_eq!(stalled[0].at_ms, 20_000);
    assert_eq!(
        stalled[0].kind,
        LogKind::IdentifyStalled {
            field_count: 7,
            since_last_field_ms: Some(19_900),
        }
    );
    let line = stalled[0].to_string();
    assert!(line.contains("7 件") && line.contains("19900 ms"));
    assert!(!line.contains("（A）"));
    assert_eq!(
        trace
            .iter()
            .filter(|item| matches!(item, Output::Event(Event::IdentifyStalled { .. })))
            .count(),
        1
    );
}

#[test]
fn a_silent_connection_reports_missing_fields_without_inventing_an_age() {
    let inputs = [(0, Input::Connected(target(0)))];
    let (runtime, trace) = cadence_independent(&inputs, 30_000);
    assert_no_start(&runtime, &trace, 0);
    let stalled = logs(&trace);
    assert_eq!(stalled.len(), 1);
    assert_eq!(stalled[0].at_ms, 20_000);
    assert_eq!(
        stalled[0].kind,
        LogKind::IdentifyStalled {
            field_count: 0,
            since_last_field_ms: None,
        }
    );
    let line = stalled[0].to_string();
    assert!(line.contains("0 件") && line.contains("項目なし"));
    assert!(!line.contains("最後の項目から"));
}

#[test]
fn normal_initialization_keeps_the_observed_end_marker_and_command_timing() {
    let mut inputs = connection_fields(0, 0, 350);
    inputs.push((1_310, Input::IdentityComplete(target(0).slot)));
    let (runtime, trace) = cadence_independent(&inputs, 2_311);
    assert_eq!(runtime.snapshot().host, Some(target(0).slot));
    assert_start(&trace, 0, 2_310, HOST_START);
    assert_eq!(
        logs(&trace)[0],
        RuntimeLog {
            at_ms: 1_310,
            target: Some(target(0)),
            kind: LogKind::IdentifyCompleted {
                reason: IdentifyCompletion::EndMarker,
                elapsed_ms: 1_310,
            },
        }
    );
}

fn three_connections() -> Vec<(u64, Input)> {
    [(0, 0), (1, 4_000), (2, 5_000)]
        .into_iter()
        .flat_map(|(number, at_ms)| connection_fields(number, at_ms, at_ms + 100))
        .collect()
}

#[test]
fn three_unfinished_connections_never_open_a_host_window() {
    let (runtime, trace) = cadence_independent(&three_connections(), 30_000);
    for number in 0..3 {
        assert_no_start(&runtime, &trace, number);
    }
    assert_eq!(logs(&trace).len(), 3);

    for order in [[2, 1, 0], [1, 0, 2]] {
        let mut inputs = three_connections();
        inputs.extend(
            order
                .into_iter()
                .zip([30_000, 30_100, 30_200])
                .map(|(number, at_ms)| (at_ms, Input::IdentityComplete(target(number).slot))),
        );
        let (runtime, trace) = cadence_independent(&inputs, 31_001);
        assert_eq!(runtime.snapshot().host, Some(target(0).slot));
        assert_start(&trace, 0, 31_000, HOST_START);
        assert_start(&trace, 1, 31_000, CLIENT_START);
        assert_start(&trace, 2, 31_000, CLIENT_START);
    }
}

#[test]
fn late_end_markers_join_the_existing_host_instead_of_starting_unready_peers() {
    let mut inputs = three_connections();
    inputs.push((30_000, Input::IdentityComplete(target(2).slot)));
    let (runtime, trace) = cadence_independent(&inputs, 31_001);
    assert_eq!(runtime.snapshot().host, Some(target(2).slot));
    assert_start(&trace, 2, 31_000, HOST_START);
    assert!(!trace.iter().any(|item| matches!(item,
        Output::Send(send) if send.target.slot != target(2).slot
    )));
    inputs.extend([
        (31_500, Input::IdentityComplete(target(1).slot)),
        (32_000, Input::IdentityComplete(target(0).slot)),
    ]);
    let (runtime, trace) = cadence_independent(&inputs, 32_001);
    assert_eq!(runtime.snapshot().host, Some(target(2).slot));
    assert_start(&trace, 2, 31_000, HOST_START);
    assert_start(&trace, 1, 31_500, CLIENT_START);
    assert_start(&trace, 0, 32_000, CLIENT_START);
}

fn observe_power(power: &mut Power, runtime: &Runtime, at_ms: u64) {
    let target = target(0);
    let conn = runtime.current().connections[0].expect("synthetic connection exists");
    power.apply(
        at_ms,
        PowerInput::Connected {
            target,
            conn,
            host: runtime.snapshot().host == Some(target.slot),
            usb: false,
            identified: runtime.is_identified(target.slot),
        },
        Ok(()),
    );
}

fn power_sends(output: &[PowerOutput]) -> usize {
    output
        .iter()
        .filter(|item| matches!(item, PowerOutput::Send(_)))
        .count()
}

#[test]
fn individual_bulk_and_exit_power_wait_for_the_same_initialization_marker() {
    let (mut runtime, _) = cadence_independent(&connection_fields(0, 0, 100), 5_000);
    let conn = runtime.current().connections[0].expect("synthetic connection exists");
    let mut power = Power::new(Default::default());
    observe_power(&mut power, &runtime, 5_000);
    assert!(power.view().identifying[0]);
    assert!(!power.view().all_off_enabled);
    for action in [
        PowerAction::Off {
            slot: target(0).slot,
            conn,
        },
        PowerAction::AllOff,
    ] {
        assert_eq!(
            power_sends(&power.apply(5_001, PowerInput::Action(action), Ok(()))),
            0
        );
    }

    let mut exiting = Power::new(Default::default());
    observe_power(&mut exiting, &runtime, 5_000);
    assert!(exiting.prepare_exit());
    assert_eq!(
        power_sends(&exiting.begin_exit(5_001, Ok(()), [false; Slot::COUNT])),
        0
    );
    assert_eq!(
        exiting
            .exit_result()
            .expect("nothing is awaiting a power send")
            .failures[0]
            .expect("unfinished initialization is recorded as skipped")
            .reason,
        ExitFailureReason::NotSent(ExitNotSentReason::Identifying)
    );

    runtime.apply(5_002, Input::IdentityComplete(target(0).slot));
    assert!(runtime.is_identified(target(0).slot));
    observe_power(&mut power, &runtime, 5_002);
    assert!(!power.view().identifying[0]);
    assert!(power.view().all_off_enabled);
    for action in [
        PowerAction::Off {
            slot: target(0).slot,
            conn,
        },
        PowerAction::AllOff,
    ] {
        let mut identified_power = Power::new(Default::default());
        observe_power(&mut identified_power, &runtime, 5_002);
        let output = identified_power.apply(5_003, PowerInput::Action(action), Ok(()));
        assert_eq!(power_sends(&output), 1);
        assert!(output.iter().any(|item| matches!(item,
            PowerOutput::Send(send) if send.target == target(0) && send.id() == CommandId::Tc41
        )));
    }
}
