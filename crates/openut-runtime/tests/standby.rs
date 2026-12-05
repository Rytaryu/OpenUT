use openut_core::event::{Event, PoseStatus};
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, Input, LogKind, Output, Runtime, SendKind, Slot, Target, TrackerStatusCode,
};

fn slot(index: u8) -> Slot {
    Slot::new(index).unwrap()
}

fn target(index: u8) -> Target {
    Target {
        slot: slot(index),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

fn ready() -> Runtime<()> {
    let mut runtime = Runtime::new(Config::default());
    runtime.start(0);
    runtime.apply(10, Input::Connected(target(0)));
    runtime.apply(20, Input::IdentityComplete(slot(0)));
    runtime.advance_to(1_021);
    runtime.apply(1_022, Input::HostWifi(slot(0), ()));
    for index in [1, 2] {
        let at_ms = 1_030 + u64::from(index - 1) * 10;
        runtime.apply(at_ms, Input::Connected(target(index)));
        runtime.apply(at_ms + 1, Input::IdentityComplete(slot(index)));
        runtime.apply(at_ms + 2, Input::WifiRequest(slot(index)));
        runtime.apply(
            at_ms + 3,
            Input::WifiConnected {
                slot: slot(index),
                connected: true,
            },
        );
        runtime.apply(
            at_ms + 4,
            Input::Pose {
                slot: slot(index),
                status: PoseStatus::Ok,
            },
        );
    }
    runtime
}

fn status(index: u8, own: bool, code: u16) -> Input {
    Input::TrackerStatus {
        slot: slot(index),
        own,
        code,
    }
}

fn commands(trace: &[Output]) -> Vec<(u8, SendKind)> {
    trace
        .iter()
        .filter_map(|row| match row {
            Output::Send(send) => Some((send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

#[test]
fn own_standby_marks_one_connection_once_without_sending_or_departing() {
    for index in 0..3 {
        let mut runtime = ready();
        let before = runtime.snapshot();
        let output = runtime.apply(2_000, status(index, true, 11));
        assert_eq!(commands(&output), []);
        assert_eq!(runtime.snapshot(), before);
        assert!(output.iter().any(|row| matches!(row,
            Output::Event(Event::Standby { tracker }) if tracker.0 == u16::from(index)
        )));
        assert_eq!(
            output
                .iter()
                .filter(|row| matches!(row,
                    Output::Log(log) if log.kind == LogKind::Standby
                ))
                .count(),
            1
        );
        assert!(runtime.apply(2_001, status(index, true, 11)).is_empty());
    }
}

#[test]
fn status_does_not_change_departure_or_host_handover_commands() {
    for index in [0, 2] {
        let mut baseline = ready();
        let mut standby = ready();
        standby.apply(2_000, status(index, true, 11));
        baseline.advance_to(2_000);
        for (at_ms, input) in [
            (2_250, Input::PowerOff(slot(index))),
            (2_266, Input::Disconnected(slot(index))),
        ] {
            assert_eq!(
                standby.apply(at_ms, input.clone()),
                baseline.apply(at_ms, input)
            );
        }
        assert_eq!(standby.current(), baseline.current());
        if index == 0 {
            assert_eq!(standby.snapshot().host, Some(slot(1)));
        } else {
            assert_eq!(standby.snapshot().host, Some(slot(0)));
        }
    }
}

#[test]
fn other_trackers_and_unknown_status_values_are_diagnostics_only() {
    for (own, raw, safe) in [
        (true, 0, TrackerStatusCode::Lost),
        (true, 8, TrackerStatusCode::Recovered),
        (false, 11, TrackerStatusCode::Standby),
        (false, 0, TrackerStatusCode::Lost),
        (false, 8, TrackerStatusCode::Recovered),
        (true, 987, TrackerStatusCode::Unknown),
        (false, 987, TrackerStatusCode::Unknown),
    ] {
        let mut runtime = ready();
        let before = runtime.snapshot();
        let input = status(2, own, raw);
        assert!(!format!("{input:?}").contains("987"));
        let output = runtime.apply(2_000, input);
        assert_eq!(runtime.snapshot(), before);
        assert!(commands(&output).is_empty());
        assert_eq!(output.len(), 1);
        let Output::Log(log) = output[0] else {
            panic!("one safe diagnostic")
        };
        assert_eq!(log.kind, LogKind::TrackerStatus { own, code: safe });
        assert!(!format!("{output:?} {log}").contains("987"));
    }
}

#[test]
fn an_attached_connection_can_report_standby_without_acquiring_a_role() {
    let mut runtime = Runtime::<()>::new(Config::default());
    runtime.start(0);
    runtime.apply(100, Input::Attached(target(4)));
    let output = runtime.apply(200, status(4, true, 11));
    assert!(commands(&output).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(
        runtime.snapshot().slots[4],
        openut_runtime::SlotPhase::Attached
    );
    assert!(output.iter().any(|row| matches!(row,
        Output::Event(Event::Standby { tracker }) if tracker.0 == 4
    )));
}

fn replay(step_ms: Option<u64>) -> Vec<Output> {
    let mut runtime = ready();
    let mut trace = Vec::new();
    let mut advanced = 1_044;
    for line in include_str!("fixtures/standby.csv").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split(',').collect();
        let at_ms: u64 = fields[0].parse().unwrap();
        let index: u8 = fields[1].parse().unwrap();
        if let Some(step) = step_ms {
            while advanced + step < at_ms {
                advanced += step;
                trace.extend(runtime.advance_to(advanced));
            }
        }
        let input = match fields[2] {
            "status" => status(index, fields[3] == "true", fields[4].parse().unwrap()),
            "power_off" => Input::PowerOff(slot(index)),
            "disconnected" => Input::Disconnected(slot(index)),
            "connected" => Input::Connected(target(index)),
            "identified" => Input::IdentityComplete(slot(index)),
            other => panic!("unknown synthetic event {other}"),
        };
        trace.extend(runtime.apply(at_ms, input));
        advanced = at_ms;
    }
    trace
}

#[test]
fn saved_standby_replay_is_cadence_independent_and_a_new_connection_can_standby_again() {
    let coarse = replay(None);
    assert_eq!(coarse, replay(Some(100)));
    assert_eq!(coarse, replay(Some(37)));
    assert_eq!(
        coarse
            .iter()
            .filter(|row| matches!(row, Output::Event(Event::Standby { .. })))
            .count(),
        2
    );
    assert_eq!(
        coarse
            .iter()
            .filter(|row| matches!(row,
                Output::Log(log) if log.kind == LogKind::Standby
            ))
            .count(),
        2
    );
    assert_eq!(commands(&coarse).len(), 8);
    assert!(commands(&coarse).iter().all(|(slot, _)| *slot == 2));
}
