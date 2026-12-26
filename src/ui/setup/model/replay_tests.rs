//! The recorded loss must reach the same presentation as a fresh snapshot.

use openut::language::Language;
use std::collections::VecDeque;
use std::io::Cursor;

use openut_core::event::PoseStatus;
use openut_dongle::decode::DongleEvent;
use openut_dongle::record::TrackerLabel;
use openut_dongle::replay::Replay;
use openut_runtime::setup::{
    Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput,
};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};
use openut_space::Quat;

use super::*;

const RECORDING: &str =
    include_str!("../../../../tests/fixtures/dongle/k6-setup-2026-12-05/host-lost.record.jsonl");

fn feed(setup: &mut Setup, at_ms: u64, input: SetupInput) {
    let mut output = VecDeque::from(setup.apply(at_ms, input));
    while let Some(effect) = output.pop_front() {
        if let SetupOutput::Send(send) = effect {
            // No device is opened. Acknowledge each intent before the next input.
            output.extend(setup.apply(
                at_ms,
                SetupInput::SendResult {
                    seq: send.seq,
                    outcome: SendOutcome::Sent,
                },
            ));
        }
    }
}

fn status(raw: i8) -> PoseStatus {
    match raw {
        value if value < 0 => PoseStatus::Other(i64::from(value)),
        value => match value & 15 {
            2 => PoseStatus::Ok,
            3 => PoseStatus::Lost,
            4 => PoseStatus::RecentlyLost,
            other => PoseStatus::Other(i64::from(other)),
        },
    }
}

#[test]
fn recorded_host_loss_replaces_the_hint_and_ends_with_the_adopted_failure_copy() {
    let host = SetupConnection {
        target: Target {
            slot: Slot::new(0).unwrap(),
            label: TrackerLabel('A'),
        },
        conn: ConnId(1),
    };
    let mut setup = Setup::new(SetupConfig::default());
    for input in [
        SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        }),
        SetupInput::Connected(host),
        SetupInput::CurrentHost(Some(host)),
    ] {
        feed(&mut setup, 186_000, input);
    }

    let mut recording = Replay::new(Cursor::new(RECORDING)).unwrap();
    let mut poses = 0;
    let mut last_at = 186_000;
    let mut first_notice = None;
    let mut noticed = 0;
    let mut first_orientation = None;
    let mut changed_orientation = false;
    while let Some(step) = recording.read_step().unwrap() {
        let at = step.mono_us / 1_000;
        assert!(at >= last_at);
        last_at = at;
        if let Some(DongleEvent::Pose { tracker, sample }) = step.event {
            assert_eq!(tracker, host.target.label);
            let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
            feed(
                &mut setup,
                at,
                SetupInput::Pose {
                    connection: host,
                    status: status(sample.tracking_status),
                    orientation: Quat::new(w, x, y, z).normalized(),
                },
            );
            poses += 1;
            if poses == 1 {
                feed(&mut setup, at, SetupInput::Start);
            }
            if let Some(pressed) = sample.power_button_pressed() {
                feed(
                    &mut setup,
                    at,
                    SetupInput::ButtonState {
                        connection: host,
                        pressed,
                    },
                );
            }
        } else {
            feed(&mut setup, at, SetupInput::Tick);
        }
        let view = setup.view();
        let Some(screen) = present(Language::Ja, &view, None) else {
            continue;
        };
        assert_eq!(screen, present(Language::Ja, &view, None).unwrap());
        if at < 209_010 {
            assert!(!screen.lost, "no announced loss before the delay: {at}");
            if at >= 208_510 {
                assert_eq!(
                    screen.hint.unwrap().replace('|', ""),
                    "トラッカーのカメラを部屋に向けてください"
                );
            }
        } else {
            first_notice.get_or_insert(at);
            noticed += 1;
            assert!(screen.lost, "recorded sustained loss: {at}");
            assert_eq!(
                screen.heading.replace('|', ""),
                "トラッカーが位置を見失いました"
            );
            assert_eq!(
                screen.detail.unwrap().replace('|', ""),
                "胸の高さで、トラッカーをコンピューターに向けて、動かさずに持ってください"
            );
            assert_eq!(screen.hint, None);
            assert_eq!(screen.mark, Mark::Fault);
            assert_eq!(screen.steps[usize::from(view.step) - 1], StepState::Current);
            assert_eq!(screen.buttons, CANCEL);
            assert!(matches!(screen.picture, Picture::Scan(_)));
            assert_eq!(view.marks.iter().sum::<u8>(), 1);
            assert!(view.aim.is_some() && view.orientation.is_some());
            let first = first_orientation.get_or_insert(view.orientation);
            changed_orientation |= *first != view.orientation;
        }
    }
    assert_eq!(poses, 4_738);
    assert_eq!(recording.stats().malformed_reports, 0);
    assert_eq!(first_notice, Some(209_014));
    assert!(noticed > 1_000 && changed_orientation);

    let mut stopped = None;
    for at in (last_at + 100..=228_610).step_by(100) {
        feed(&mut setup, at, SetupInput::Tick);
        let view = setup.view();
        let screen = present(Language::Ja, &view, None).unwrap();
        if view.failure.is_none() {
            assert!(screen.lost);
            continue;
        }
        assert_eq!(view.failure, Some(Failure::TrackingNotRecovered));
        assert!(!screen.lost);
        assert_eq!(
            screen.heading.replace('|', ""),
            "トラッカーが位置を取り戻せませんでした"
        );
        assert_eq!(
            screen.detail.unwrap().replace('|', ""),
            "もう一度セットアップしてください"
        );
        assert_eq!(screen.buttons, RESTART);
        assert_eq!(screen.mark, Mark::Fault);
        assert_eq!(screen.steps[usize::from(view.step) - 1], StepState::Stopped);
        stopped = Some(at);
        break;
    }
    assert_eq!(stopped, Some(228_594));
}
