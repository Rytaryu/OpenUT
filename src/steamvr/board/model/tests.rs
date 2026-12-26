use super::*;
use crate::calib_flow::CalibrationStart;

fn view(status: CalibrationStatus) -> CalibrationView {
    CalibrationView {
        status,
        has_calibration: false,
        needs_recalibration: false,
        devices: Default::default(),
        start: Some(CalibrationStart::LaserOnly),
        pair: None,
    }
}

fn collecting(hint: Option<CalibrationHint>, pair: Option<CalibrationPair>) -> CalibrationView {
    CalibrationView {
        pair,
        ..view(CalibrationStatus::Collecting {
            progress: 35,
            counting: true,
            counted_ms: 2_000,
            hint,
            remaining_s: 15,
            pair,
        })
    }
}

fn device(
    kind: CalibrationDeviceKind,
    id: Option<u32>,
    state: CalibrationDeviceState,
) -> CalibrationDevice {
    CalibrationDevice {
        kind,
        id,
        state,
        moving: false,
    }
}

#[test]
fn main_roster_cards_drive_completion_and_keep_a_disconnected_saving_pair() {
    use crate::calib_flow::devices::{CalibrationDevices, TrackerDevice, TrackerRow};
    use openut_core::{display::UserState, state::Connection, tracker::Serial};
    use std::time::Duration;

    let now = Duration::from_secs(10);
    let mut rows: Vec<_> = ["SYNTHETIC_A", "SYNTHETIC_B"]
        .into_iter()
        .enumerate()
        .map(|(slot, serial)| TrackerRow {
            serial: Some(Serial(serial.to_owned())),
            slot: Some(slot as u8),
            connection: Connection::Dongle,
            standby: false,
            state: Some(UserState::Ok),
        })
        .collect();
    let mut trackers: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| TrackerDevice {
            device: (1 - index) as u32,
            serial: row.serial.clone(),
            slot: row.slot,
            name_number: (2 - index) as u64,
            connected: true,
            last_pose_at: now,
            tracking_state: 2,
            moving: false,
        })
        .collect();
    let mut input = pair_view();
    input.status = CalibrationStatus::Completed {
        position_rms_m: 0.01,
        sample_count: 100,
    };
    input.devices = CalibrationDevices::build(&[], &rows, &trackers, now);
    assert_eq!(screen(Language::Ja, input).headline, "準備ができました");
    rows[1].connection = Connection::Disconnected;
    rows[1].state = Some(UserState::Fault);
    trackers[1].connected = false;
    trackers[1].slot = None;
    input.devices = CalibrationDevices::build(&[], &rows, &trackers, now);
    assert_eq!(
        screen(Language::Ja, input).action,
        "線で囲んだトラッカーの案内を、メインウィンドウで確かめてください"
    );
    assert!(cards(input)[3].outlined);
    rows[0].state = Some(UserState::Waiting);
    input.devices = CalibrationDevices::build(&[], &rows, &trackers, now);
    assert_eq!(
        screen(Language::Ja, input).action,
        "線で囲んだトラッカーを、カメラを外向きにして、胸の前に持ってください"
    );
    assert!(cards(input)[2].outlined);
    assert!(!cards(input)[3].outlined);

    let mut input = pair_view();
    input.status = CalibrationStatus::Saving;
    rows[0].connection = Connection::Disconnected;
    rows[0].state = None;
    trackers[0].connected = false;
    trackers[0].slot = None;
    let controllers = input.devices.controllers;
    input.devices = CalibrationDevices::build(&[], &rows, &trackers, now);
    input.devices.controllers = controllers;
    assert_eq!(input.devices.trackers[0].unwrap().id, Some(1));
    assert_eq!(
        input.devices.trackers[0].unwrap().state,
        CalibrationDeviceState::Disconnected
    );
    assert_eq!(
        cards(input)
            .iter()
            .map(|card| card.outlined)
            .collect::<Vec<_>>(),
        [false, true, true, false]
    );
}

#[test]
fn needed_and_recalibration_show_two_steps_and_a_filled_start_for_every_start_method() {
    for (status, headline) in [
        (CalibrationStatus::Needed, "キャリブレーションが必要です"),
        (
            CalibrationStatus::NeedsRecalibration,
            "キャリブレーションのやり直しが必要です",
        ),
    ] {
        for start in [
            None,
            Some(CalibrationStart::LaserOnly),
            Some(CalibrationStart::ByButton),
        ] {
            let shown = screen(
                Language::Ja,
                CalibrationView {
                    start,
                    ..view(status)
                },
            );
            assert_eq!(shown.mark, Mark::Waiting);
            assert_eq!(shown.headline, headline);
            assert_eq!(shown.center, Center::Steps);
            assert_eq!(shown.highlighted_step, None);
            assert_eq!(
                shown.action,
                "トラッカー1台とコントローラーを、片手で重ねて持ってください"
            );
            assert_eq!(
                shown.button,
                Some(Button {
                    label: START,
                    filled: true,
                    action: ButtonAction::Start
                })
            );
            assert_eq!(shown.step_labels, ["片手で重ねて持つ", "八の字を描く"]);
            assert!(!shown.action.contains("トラッカーのボタンを押"));
            assert!(
                shown
                    .step_labels
                    .iter()
                    .all(|label| !label.contains("ボタン"))
            );
        }
    }
}

#[test]
fn empty_rosters_keep_both_controller_cards_at_the_same_place_in_every_screen() {
    use super::super::layout::{Rect, card_rect};
    let expected = [
        (
            device(
                CalibrationDeviceKind::LeftController,
                None,
                CalibrationDeviceState::Disconnected,
            ),
            false,
            false,
            Some(Rect::new(64.0, 190.0, 96.0, 100.0)),
        ),
        (
            device(
                CalibrationDeviceKind::RightController,
                None,
                CalibrationDeviceState::Disconnected,
            ),
            false,
            false,
            Some(Rect::new(172.0, 190.0, 96.0, 100.0)),
        ),
    ];
    for status in [
        CalibrationStatus::Needed,
        CalibrationStatus::NeedsRecalibration,
        collecting(None, None).status,
        CalibrationStatus::Saving,
        CalibrationStatus::Completed {
            position_rms_m: 0.01,
            sample_count: 100,
        },
        CalibrationStatus::Calibrated,
        CalibrationStatus::Failed(CalibrationFailure::Small),
        CalibrationStatus::Failed(CalibrationFailure::SpaceUnavailable),
        CalibrationStatus::Failed(CalibrationFailure::SaveFailed),
    ] {
        for start in [
            None,
            Some(CalibrationStart::LaserOnly),
            Some(CalibrationStart::ByButton),
        ] {
            for pre_retry in [false, true] {
                let input = CalibrationView {
                    start,
                    ..view(status)
                };
                let actual: Vec<_> = cards_for(input, pre_retry)
                    .into_iter()
                    .enumerate()
                    .map(|(index, card)| {
                        (card.device, card.outlined, card.dimmed, card_rect(index))
                    })
                    .collect();
                assert_eq!(actual, expected, "{status:?} / {start:?} / {pre_retry}");
            }
        }
    }
}

#[test]
fn replaying_controller_arrivals_and_departures_keeps_the_two_slots_visible() {
    use std::time::Duration;

    use crate::calib_flow::ControllerHand;
    use crate::calib_flow::devices::{CalibrationDevices, ControllerDevice};
    use CalibrationDeviceState::{Disconnected, Tracking, Waiting};

    let left = ControllerDevice {
        device: 3,
        hand: Some(ControllerHand::Left),
        connected: true,
        valid: true,
        tracking_result: 200,
        moving: false,
    };
    let right_waiting = ControllerDevice {
        device: 5,
        hand: Some(ControllerHand::Right),
        valid: false,
        ..left
    };
    let completed = CalibrationStatus::Completed {
        position_rms_m: 0.01,
        sample_count: 100,
    };
    let events = [
        (
            CalibrationStatus::Needed,
            vec![],
            [Disconnected, Disconnected],
        ),
        (
            collecting(None, None).status,
            vec![left],
            [Tracking, Disconnected],
        ),
        (
            CalibrationStatus::Saving,
            vec![left, right_waiting],
            [Tracking, Waiting],
        ),
        (completed, vec![], [Disconnected, Disconnected]),
        (
            CalibrationStatus::Calibrated,
            vec![],
            [Disconnected, Disconnected],
        ),
    ];
    for (second, (status, controllers, expected)) in events.into_iter().enumerate() {
        let input = CalibrationView {
            start: None,
            devices: CalibrationDevices::build(
                &controllers,
                &[],
                &[],
                Duration::from_secs(second as u64),
            ),
            ..view(status)
        };
        let actual = cards(input);
        assert_eq!(actual.len(), 2, "event {second}");
        assert_eq!(actual[0].device.kind, CalibrationDeviceKind::LeftController);
        assert_eq!(
            actual[1].device.kind,
            CalibrationDeviceKind::RightController
        );
        assert_eq!(actual[0].device.state, expected[0], "event {second}");
        assert_eq!(actual[1].device.state, expected[1], "event {second}");
        assert!(actual.iter().all(|card| !card.outlined && !card.dimmed));
        if matches!(
            status,
            CalibrationStatus::Completed { .. } | CalibrationStatus::Calibrated
        ) {
            assert_eq!(screen(Language::Ja, input).mark, Mark::Waiting);
        }
    }
}

#[test]
fn collecting_only_changes_the_hint_line_and_offers_cancel() {
    for (hint, action) in [
        (None, MOVE),
        (Some(CalibrationHint::Small), SMALL),
        (Some(CalibrationHint::Apart), APART),
    ] {
        let shown = screen(Language::Ja, collecting(hint, None));
        assert_eq!(shown.mark, Mark::Waiting);
        assert_eq!(shown.headline, "キャリブレーション中です");
        assert_eq!(shown.action, action);
        assert_eq!(shown.center, Center::Figure);
        assert_eq!(shown.highlighted_step, None);
        assert_eq!(shown.button, None);
        assert_eq!(
            shown.side,
            Some(Button {
                label: "やめる",
                filled: false,
                action: ButtonAction::Cancel
            })
        );
    }
    for hint in [None, Some("Small"), Some("Apart"), Some("Other"), Some("")] {
        assert_eq!(
            hint_line(Language::Ja, hint),
            match hint {
                Some("Small") => SMALL,
                Some("Apart") => APART,
                _ => MOVE,
            }
        );
    }
}

#[test]
fn saving_and_calibrated_have_no_steps_or_failure_emphasis() {
    let saving = screen(Language::Ja, view(CalibrationStatus::Saving));
    assert_eq!(saving.mark, Mark::Waiting);
    assert_eq!(saving.headline, "キャリブレーション中です");
    assert_eq!(saving.action, "そのまま待ってください");
    assert_eq!(saving.center, Center::Progress);
    assert_eq!(saving.button, None);
    assert_eq!(saving.highlighted_step, None);

    let calibrated = screen(Language::Ja, view(CalibrationStatus::Calibrated));
    assert_eq!(calibrated.mark, Mark::Waiting);
    assert_eq!(calibrated.headline, "キャリブレーション済みです");
    assert_eq!(calibrated.action, "位置がずれたら、やり直してください");
    assert_eq!(calibrated.center, Center::None);
    assert_eq!(
        calibrated.side,
        Some(Button {
            label: "やり直す",
            filled: false,
            action: ButtonAction::Retry
        })
    );
}

#[test]
fn every_current_failure_uses_the_approved_action_and_step() {
    for (reason, action, step, center) in [
        (
            CalibrationFailure::NoMotion,
            MOVE,
            Some("八の字を描く"),
            Center::Steps,
        ),
        (
            CalibrationFailure::Small,
            SMALL,
            Some("八の字を描く"),
            Center::Steps,
        ),
        (
            CalibrationFailure::Uncorrelated,
            APART,
            Some("片手で重ねて持つ"),
            Center::Steps,
        ),
        (
            CalibrationFailure::ScaleOutOfRange,
            APART,
            Some("片手で重ねて持つ"),
            Center::Steps,
        ),
        (
            CalibrationFailure::GripSlipped,
            "トラッカーとコントローラーがずれないように持ってください",
            Some("片手で重ねて持つ"),
            Center::Steps,
        ),
        (
            CalibrationFailure::AxisMismatch,
            "もう一度やり直してください",
            None,
            Center::Steps,
        ),
        (
            CalibrationFailure::AxisConflict,
            "もう一度やり直して、また失敗したら、問題を報告してください",
            None,
            Center::Steps,
        ),
        (
            CalibrationFailure::SpaceChanged,
            "プレイエリアを変えずに、もう一度やり直してください",
            None,
            Center::Steps,
        ),
        (
            CalibrationFailure::SpaceUnavailable,
            "SteamVRを再起動してください",
            None,
            Center::None,
        ),
    ] {
        for start in [
            None,
            Some(CalibrationStart::LaserOnly),
            Some(CalibrationStart::ByButton),
        ] {
            let shown = screen(
                Language::Ja,
                CalibrationView {
                    start,
                    ..view(CalibrationStatus::Failed(reason))
                },
            );
            assert_eq!(shown.mark, Mark::Fault, "{reason:?}");
            assert_eq!(shown.headline, "キャリブレーションできませんでした");
            assert_eq!(shown.action, action, "{reason:?}");
            assert_eq!(
                shown.highlighted_step.map(|index| shown.step_labels[index]),
                step,
                "{reason:?} / {start:?}"
            );
            assert_eq!(shown.center, center, "{reason:?}");
            assert_eq!(
                shown.button,
                Some(Button {
                    label: "キャリブレーションを始める",
                    filled: true,
                    action: ButtonAction::Start,
                })
            );
            assert_eq!(shown.step_labels, ["片手で重ねて持つ", "八の字を描く"]);
            assert!(!shown.action.contains("トラッカーのボタンを押"));
            if matches!(
                reason,
                CalibrationFailure::Small | CalibrationFailure::NoMotion
            ) {
                assert_eq!(shown.highlighted_step, Some(1));
            }
        }
    }
}

#[test]
fn save_failure_preserves_previous_result_copy_and_retries_the_save_only() {
    for has_calibration in [false, true] {
        let shown = screen(
            Language::Ja,
            CalibrationView {
                has_calibration,
                ..view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed))
            },
        );
        assert_eq!(shown.mark, Mark::Fault);
        assert_eq!(shown.headline, "結果を保存できませんでした");
        assert_eq!(
            shown.action,
            if has_calibration {
                "前の結果を使っています。空き容量を確かめて、もう一度保存してください"
            } else {
                "空き容量を確かめて、もう一度保存してください"
            }
        );
        assert_eq!(shown.center, Center::None);
        assert_eq!(shown.highlighted_step, None);
        assert_eq!(shown.button, None);
        assert_eq!(
            shown.side,
            Some(Button {
                label: "もう一度保存する",
                filled: true,
                action: ButtonAction::RetrySave
            })
        );
    }
}

#[test]
fn unknown_failure_names_and_missing_reason_show_retry_steps_without_a_frame() {
    for reason in [
        None,
        Some("TimedOut"),
        Some("MoreRotation"),
        Some("Unsolved"),
        Some("unknown"),
        Some(""),
        Some("constructor"),
    ] {
        let shown = failure(Language::Ja, reason, true);
        assert_eq!(shown.mark, Mark::Fault);
        assert_eq!(shown.headline, "キャリブレーションできませんでした");
        assert_eq!(shown.action, "もう一度、ゆっくり八の字を描いてください");
        assert_eq!(shown.center, Center::Steps);
        assert_eq!(shown.highlighted_step, None);
        assert_eq!(
            shown.button,
            Some(Button {
                label: "キャリブレーションを始める",
                filled: true,
                action: ButtonAction::Start,
            })
        );
        assert_eq!(shown.step_labels, ["片手で重ねて持つ", "八の字を描く"]);
    }
}

#[test]
fn completion_uses_waiting_then_fault_then_ready_and_ignores_disconnected_trackers() {
    use CalibrationDeviceState::{Disconnected, Fault, Tracking, Waiting};
    for (states, mark, headline, action, framed) in [
        (
            vec![],
            Mark::Waiting,
            "キャリブレーションが完了しました",
            CHECK_POSITION,
            vec![],
        ),
        (
            vec![Disconnected],
            Mark::Waiting,
            "キャリブレーションが完了しました",
            CHECK_POSITION,
            vec![],
        ),
        (
            vec![Tracking, Disconnected],
            Mark::Ok,
            "準備ができました",
            CHECK_POSITION,
            vec![],
        ),
        (
            vec![Tracking, Tracking],
            Mark::Ok,
            "準備ができました",
            CHECK_POSITION,
            vec![],
        ),
        (
            vec![Fault, Waiting, Tracking, Disconnected, Waiting],
            Mark::Waiting,
            "キャリブレーションが完了しました",
            "線で囲んだトラッカーを、カメラを外向きにして、胸の前に持ってください",
            vec![1, 4],
        ),
        (
            vec![Tracking, Fault, Disconnected, Fault],
            Mark::Waiting,
            "キャリブレーションが完了しました",
            "線で囲んだトラッカーの案内を、メインウィンドウで確かめてください",
            vec![1, 3],
        ),
    ] {
        let mut input = view(CalibrationStatus::Completed {
            position_rms_m: 0.01,
            sample_count: 100,
        });
        for (index, state) in states.into_iter().enumerate() {
            input.devices.trackers[index] = Some(device(
                CalibrationDeviceKind::Tracker,
                Some(index as u32),
                state,
            ));
        }
        let shown = screen(Language::Ja, input);
        assert_eq!(
            (shown.mark, shown.headline, shown.action),
            (mark, headline, action)
        );
        assert_eq!(shown.center, Center::None);
        assert_eq!(shown.button, None);
        assert_eq!(
            shown.side,
            Some(Button {
                label: "完了",
                filled: true,
                action: ButtonAction::Finish
            })
        );
        let completed_cards = cards(input);
        input.status = CalibrationStatus::Calibrated;
        let calibrated = screen(Language::Ja, input);
        assert_eq!(calibrated.mark, mark);
        assert_eq!(calibrated.headline, "キャリブレーション済みです");
        assert_eq!(
            calibrated.action,
            if framed.is_empty() {
                "位置がずれたら、やり直してください"
            } else {
                action
            }
        );
        assert_eq!(calibrated.button, None);
        assert_eq!(calibrated.side, Some(restart_button(Language::Ja)));
        assert_eq!(cards(input), completed_cards);
        let retry = screen_for(Language::Ja, input, true);
        assert_eq!(retry.headline, "キャリブレーションをやり直します");
        assert_eq!(retry.mark, Mark::Waiting);
        assert_eq!(
            retry.action,
            screen(Language::Ja, view(CalibrationStatus::Needed)).action
        );
        assert_eq!(
            retry.step_labels,
            screen(Language::Ja, view(CalibrationStatus::Needed)).step_labels
        );
        assert_eq!(retry.center, Center::Steps);
        assert_eq!(retry.button, Some(start_button(Language::Ja)));
        assert_eq!(
            retry.side,
            Some(Button {
                label: "戻る",
                filled: false,
                action: ButtonAction::Back
            })
        );
        assert!(
            cards_for(input, true)
                .iter()
                .all(|card| !card.outlined && !card.dimmed)
        );
        for (index, card) in cards(input).into_iter().enumerate() {
            let outlined = index >= 2 && framed.contains(&(index - 2));
            assert_eq!(card.outlined, outlined);
            assert_eq!(card.dimmed, !framed.is_empty() && !outlined);
        }
    }
}

fn pair_view() -> CalibrationView {
    let mut input = collecting(
        None,
        Some(CalibrationPair {
            tracker: 1,
            controller: Some(5),
        }),
    );
    input.devices.controllers = [
        device(
            CalibrationDeviceKind::LeftController,
            Some(3),
            CalibrationDeviceState::Tracking,
        ),
        device(
            CalibrationDeviceKind::RightController,
            Some(5),
            CalibrationDeviceState::Tracking,
        ),
    ];
    input.devices.trackers[0] = Some(device(
        CalibrationDeviceKind::Tracker,
        Some(1),
        CalibrationDeviceState::Tracking,
    ));
    input.devices.trackers[1] = Some(device(
        CalibrationDeviceKind::Tracker,
        Some(5),
        CalibrationDeviceState::Waiting,
    ));
    input
}

#[test]
fn pair_frames_match_kind_and_identifier_in_collecting_and_saving() {
    let mut input = pair_view();
    for saving in [false, true] {
        if saving {
            input.status = CalibrationStatus::Saving;
        }
        let shown = cards(input);
        assert_eq!(
            shown.iter().map(|card| card.outlined).collect::<Vec<_>>(),
            [false, true, true, false]
        );
        assert_eq!(
            shown.iter().map(|card| card.dimmed).collect::<Vec<_>>(),
            [true, false, false, true]
        );
        assert_eq!(
            shown
                .iter()
                .map(|card| card.device.kind)
                .collect::<Vec<_>>(),
            [
                CalibrationDeviceKind::LeftController,
                CalibrationDeviceKind::RightController,
                CalibrationDeviceKind::Tracker,
                CalibrationDeviceKind::Tracker,
            ]
        );
    }
}

#[test]
fn a_pressed_tracker_is_framed_before_a_controller_is_selected_without_dimming_controllers() {
    for ids in [[None, None], [Some(3), None], [Some(3), Some(5)]] {
        for saving in [false, true] {
            let mut input = pair_view();
            input.pair = Some(CalibrationPair {
                tracker: 1,
                controller: None,
            });
            input.start = Some(CalibrationStart::ByButton);
            if saving {
                input.status = CalibrationStatus::Saving;
            }
            for (controller, id) in input.devices.controllers.iter_mut().zip(ids) {
                controller.id = id;
                if id.is_none() {
                    controller.state = CalibrationDeviceState::Disconnected;
                }
            }
            let shown = cards(input);
            assert_eq!(
                shown.iter().map(|card| card.outlined).collect::<Vec<_>>(),
                [false, false, true, false],
                "controller ids={ids:?}, saving={saving}"
            );
            assert_eq!(
                shown.iter().map(|card| card.dimmed).collect::<Vec<_>>(),
                [false, false, false, true],
                "controller ids={ids:?}, saving={saving}"
            );
        }
    }
}

#[test]
fn an_unlisted_controller_only_frames_the_tracker_and_keeps_controllers_undimmed() {
    for controller in [9, u32::MAX] {
        let mut input = pair_view();
        input.pair = Some(CalibrationPair {
            tracker: 1,
            controller: Some(controller),
        });
        let shown = cards(input);
        assert_eq!(
            shown.iter().map(|card| card.outlined).collect::<Vec<_>>(),
            [false, false, true, false]
        );
        assert_eq!(
            shown.iter().map(|card| card.dimmed).collect::<Vec<_>>(),
            [false, false, false, true]
        );
    }
    let mut input = pair_view();
    input.devices.controllers[1].id = None;
    input.devices.controllers[1].state = CalibrationDeviceState::Disconnected;
    let shown = cards(input);
    assert_eq!(
        shown.iter().map(|card| card.outlined).collect::<Vec<_>>(),
        [false, false, true, false]
    );
    assert_eq!(
        shown.iter().map(|card| card.dimmed).collect::<Vec<_>>(),
        [false, false, false, true]
    );
}

#[test]
fn absent_tracker_or_pair_never_frames_or_dims_any_card() {
    let mut input = pair_view();
    for controller in [None, Some(5)] {
        input.pair = Some(CalibrationPair {
            tracker: 7,
            controller,
        });
        assert!(
            cards(input)
                .iter()
                .all(|card| !card.outlined && !card.dimmed)
        );
    }
    input = collecting(None, None);
    input.devices = pair_view().devices;
    assert!(
        cards(input)
            .iter()
            .all(|card| !card.outlined && !card.dimmed)
    );
}

#[test]
fn retry_presentation_is_only_available_while_calibrated() {
    for status in [
        CalibrationStatus::Needed,
        CalibrationStatus::NeedsRecalibration,
        CalibrationStatus::Saving,
        CalibrationStatus::Failed(CalibrationFailure::Small),
        CalibrationStatus::Completed {
            position_rms_m: 0.01,
            sample_count: 100,
        },
    ] {
        let input = view(status);
        assert_eq!(
            screen_for(Language::Ja, input, true),
            screen(Language::Ja, input)
        );
        assert_eq!(cards_for(input, true), cards(input));
    }
}
