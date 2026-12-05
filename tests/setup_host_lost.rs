//! Acceptance replay of the anonymized December 5 setup failure, using record time.

use std::collections::VecDeque;
use std::io::Cursor;

use openut_core::display::{CalibrationView, MapView};
use openut_core::event::PoseStatus;
use openut_dongle::decode::DongleEvent;
use openut_dongle::record::TrackerLabel;
use openut_dongle::replay::Replay;
use openut_runtime::setup::{
    Failure, Setup, SetupConfig, SetupConnection, SetupGate, SetupHint, SetupInput, SetupOutput,
    SetupSend, SetupSendKind, SetupView, Stage, StartSent,
};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};
use openut_space::{Quat, Vec3};

const RECORDING: &str = include_str!("fixtures/dongle/k6-setup-2026-12-05/host-lost.record.jsonl");
const LOST_AT: u64 = 208_510;
const SHOW_AT: u64 = LOST_AT + 500;
const STOP_AT: u64 = LOST_AT + 20_000;

struct RecordedAttempt {
    setup: Setup,
    sends: Vec<SetupSend>,
    logs: Vec<String>,
    views: Vec<(u64, SetupView)>,
}

impl RecordedAttempt {
    fn new() -> Self {
        Self {
            setup: Setup::new(SetupConfig::default()),
            sends: Vec::new(),
            logs: Vec::new(),
            views: Vec::new(),
        }
    }

    fn feed(&mut self, at_ms: u64, input: SetupInput) {
        let mut outputs = VecDeque::from(self.setup.apply(at_ms, input));
        while let Some(output) = outputs.pop_front() {
            match output {
                SetupOutput::Send(send) => {
                    self.sends.push(send);
                    // The replay has no hardware. Return each intent before the next input,
                    // including all three creation-start receipts, as the design specifies.
                    outputs.extend(self.setup.apply(
                        at_ms,
                        SetupInput::SendResult {
                            seq: send.seq,
                            outcome: SendOutcome::Sent,
                        },
                    ));
                }
                SetupOutput::Log(line) => self.logs.push(line.to_string()),
                _ => {}
            }
        }
    }
}

fn pose_status(raw: i8) -> PoseStatus {
    if raw < 0 {
        PoseStatus::Other(i64::from(raw))
    } else {
        match raw & 15 {
            2 => PoseStatus::Ok,
            3 => PoseStatus::Lost,
            4 => PoseStatus::RecentlyLost,
            value => PoseStatus::Other(i64::from(value)),
        }
    }
}

#[test]
fn recorded_host_loss_keeps_orientation_live_and_stops_without_saving() {
    let host = SetupConnection {
        target: Target {
            slot: Slot::new(0).unwrap(),
            label: TrackerLabel('A'),
        },
        conn: ConnId(1),
    };
    let mut attempt = RecordedAttempt::new();
    let started_at = 186_000;
    attempt.feed(
        started_at,
        SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        }),
    );
    attempt.feed(started_at, SetupInput::Connected(host));
    attempt.feed(started_at, SetupInput::CurrentHost(Some(host)));

    let mut replay = Replay::new(Cursor::new(RECORDING)).unwrap();
    let mut last_at = started_at;
    let mut pose_count = 0;
    let mut first_above_sixty = None;
    while let Some(step) = replay.read_step().unwrap() {
        let at_ms = step.mono_us / 1_000;
        assert!(at_ms >= last_at, "the fixture must stay chronological");
        last_at = at_ms;
        if let Some(DongleEvent::Pose { tracker, sample }) = step.event {
            assert_eq!(tracker, host.target.label);
            pose_count += 1;
            let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
            attempt.feed(
                at_ms,
                SetupInput::Pose {
                    connection: host,
                    status: pose_status(sample.tracking_status),
                    orientation: Quat::new(w, x, y, z).normalized(),
                },
            );
            if pose_count == 1 {
                // The UI admits setup once a connected tracker has reported a pose.
                // Use the first actual record instead of inventing a pre-record pose.
                attempt.feed(at_ms, SetupInput::Start);
                assert_eq!(attempt.setup.view().stage, Stage::Identify);
            }
            if let Some(pressed) = sample.power_button_pressed() {
                attempt.feed(
                    at_ms,
                    SetupInput::ButtonState {
                        connection: host,
                        pressed,
                    },
                );
            }
            if first_above_sixty.is_none()
                && attempt.setup.view().stage == Stage::LowScan
                && let Some(orientation) = Quat::new(w, x, y, z).normalized()
            {
                let facing = orientation.rotate(Vec3::new(0.0, -1.0, 0.0));
                if facing.y.clamp(-1.0, 1.0).asin().to_degrees() > 60.0 {
                    first_above_sixty = Some(at_ms);
                }
            }
        } else {
            attempt.feed(at_ms, SetupInput::Tick);
        }
        attempt.views.push((at_ms, attempt.setup.view()));
    }
    assert!(
        pose_count > 4_000,
        "replay every recorded pose, not selected examples"
    );
    assert_eq!(replay.stats().malformed_reports, 0);
    let center_sends: Vec<_> = attempt
        .sends
        .iter()
        .filter(|send| send.kind == SetupSendKind::SetCenter)
        .copied()
        .collect();
    assert_eq!(center_sends.len(), 1, "{}", attempt.logs.join("\n"));
    assert!(attempt.sends.iter().all(|send| !matches!(
        send.kind,
        SetupSendKind::StartLowScan
            | SetupSendKind::StartHighScan
            | SetupSendKind::EndScan
            | SetupSendKind::SaveMap
    )));

    let low_started_at = attempt
        .views
        .iter()
        .find(|(_, view)| view.stage == Stage::LowScan)
        .unwrap()
        .0;
    let first_input_after_reference = attempt
        .views
        .iter()
        .find(|(at, _)| *at >= 204_629)
        .unwrap()
        .0;
    assert!(
        low_started_at.abs_diff(first_input_after_reference) <= 100,
        "area 0 starts at {low_started_at}ms, near the recorded 204629ms reference"
    );
    let first_upper_mark = attempt
        .views
        .iter()
        .find(|(_, view)| view.area.is_some_and(|area| area.index == 0) && view.marks[0] == 1)
        .unwrap()
        .0;
    let first_above_sixty =
        first_above_sixty.expect("the recorded first swing crosses sixty degrees");
    assert!(
        first_upper_mark < first_above_sixty,
        "upper mark {first_upper_mark}ms must precede the deep swing at {first_above_sixty}ms"
    );

    let (_, before_loss) = attempt
        .views
        .iter()
        .rev()
        .find(|(at, _)| *at < LOST_AT)
        .unwrap();
    assert_eq!(before_loss.stage, Stage::LowScan);
    assert_eq!(before_loss.marks.iter().sum::<u8>(), 1);
    let lost_views: Vec<_> = attempt
        .views
        .iter()
        .filter(|(at, _)| *at >= LOST_AT)
        .collect();
    assert!(lost_views.len() > 1_000);
    for (at, view) in &lost_views {
        assert_eq!(view.stage, Stage::LowScan);
        assert_eq!(view.failure, None, "{at}");
        assert_eq!(view.hint, Some(SetupHint::TrackingLost), "{at}");
        assert!(view.aim.is_some() && view.orientation.is_some(), "{at}");
        assert_eq!(
            view.marks, before_loss.marks,
            "lost poses cannot earn marks"
        );
        assert!(!view.armed, "{at}");
        assert_eq!(view.lost.is_some(), *at >= SHOW_AT, "{at}");
    }
    let first_lost = lost_views.first().unwrap().1;
    assert!(
        lost_views
            .iter()
            .any(|(_, view)| view.aim != first_lost.aim)
    );
    assert!(
        lost_views
            .iter()
            .any(|(_, view)| view.orientation != first_lost.orientation)
    );
    let first_loss_at = lost_views.first().unwrap().0;
    let first_notice_at = lost_views
        .iter()
        .find(|(_, view)| view.lost.is_some())
        .unwrap()
        .0;

    let sends_before_timeout = attempt.sends.len();
    let mut stop_time = None;
    for at_ms in (last_at + 100..=STOP_AT + 100).step_by(100) {
        attempt.feed(at_ms, SetupInput::Tick);
        let view = attempt.setup.view();
        if at_ms < STOP_AT {
            assert_eq!(
                view.failure, None,
                "must wait the full continuous loss limit"
            );
        } else {
            assert_eq!(view.failure, Some(Failure::TrackingNotRecovered));
            stop_time = Some(at_ms);
            break;
        }
    }
    assert!(stop_time.is_some_and(|at| (STOP_AT..=STOP_AT + 100).contains(&at)));
    assert_eq!(attempt.sends.len(), sends_before_timeout);
    assert_eq!(attempt.setup.view().start_sent, StartSent::Maybe);
    assert_eq!(
        attempt.setup.display(MapView::Ready, CalibrationView::Done),
        (MapView::Needed, CalibrationView::NeedsMap)
    );
    for input in [
        SetupInput::Tick,
        SetupInput::Button(host),
        SetupInput::Cancel,
    ] {
        attempt.feed(STOP_AT + 1_000, input);
    }
    assert_eq!(attempt.sends.len(), sends_before_timeout);
    assert!(attempt.logs.iter().all(|line| line.starts_with("setup:")));
    assert!(attempt.logs.len() < 200, "never log every pose");
    println!(
        "Recorded setup: {pose_count} poses; SC at {}ms; area 0 at {low_started_at}ms; upper mark at {first_upper_mark}ms; first over sixty at {first_above_sixty}ms; loss at {}ms; notice at {}ms; stopped at {}ms; {} bounded log rows",
        center_sends[0].at_ms,
        first_loss_at,
        first_notice_at,
        stop_time.unwrap(),
        attempt.logs.len(),
    );
}
