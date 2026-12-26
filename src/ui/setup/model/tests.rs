use openut_runtime::setup::scan::ScanHeight;
use openut_runtime::setup::{AreaOutcome, Setup, SetupArea, SetupConfig};

use super::*;

const JA: Language = Language::Ja;

fn snapshot(stage: Stage, step: u8) -> SetupView {
    let mut view = Setup::new(SetupConfig::default()).view();
    view.stage = stage;
    view.step = step;
    view.can_cancel = true;
    view
}

#[test]
fn scan_model_uses_wrist_roll_and_area_rotation_verbatim_or_stands_straight() {
    use openut_space::{Quat, Vec3};
    let (sin, cos) = (30.0_f64.to_radians() * 0.5).sin_cos();
    let roll = Quat::new(cos, 0.0, 0.0, -sin);
    let up = Quat::new(
        std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
    );
    for index in 0..8 {
        let mut view = snapshot(
            if index < 4 {
                Stage::LowScan
            } else {
                Stage::HighScan
            },
            if index < 4 { 4 } else { 5 },
        );
        view.area = Some(area(index));
        for (aim, orientation) in [
            (Aim { x: 0.0, y: 0.0 }, roll),
            (Aim { x: 0.0, y: 90.0 }, up),
        ] {
            view.aim = Some(aim);
            view.orientation = Some(orientation);
            let target = scan_model_orientation(view.aim, view.orientation);
            for axis in [
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
            ] {
                assert!((target.rotate(axis) - orientation.rotate(axis)).norm() < 1e-9);
            }
        }
        view.aim = None;
        assert_eq!(
            scan_model_orientation(view.aim, view.orientation),
            Quat::IDENTITY
        );
        view.aim = Some(Aim { x: 0.0, y: 0.0 });
        view.orientation = None;
        assert_eq!(
            scan_model_orientation(view.aim, view.orientation),
            Quat::IDENTITY
        );
    }
}

#[test]
fn low_or_missing_map_quality_uses_approved_copy_with_a_fault_picture() {
    for (reason, key, heading) in [
        (
            Failure::MapQualityLow,
            "quality",
            "スキャンが|足りないので、|トラッカーマップを|保存しませんでした",
        ),
        (
            Failure::MapQualityMissing,
            "qualityMissing",
            "トラッカーマップの|品質を|確認できなかったので、|保存しませんでした",
        ),
    ] {
        let mut view = snapshot(Stage::Result, 6);
        view.failure = Some(reason);
        let shown = screen(&view);
        assert_eq!(shown.heading, heading);
        assert_eq!(shown.heading, mock_word("fail: {", key));
        assert_eq!(
            shown.detail,
            Some("もう一度|セットアップしてください".into())
        );
        assert_eq!(shown.detail, Some(mock_word("failNext: {", key).into()));
        assert_eq!(shown.mark, Mark::Fault);
        assert_eq!(shown.picture, Picture::Fault);
        assert_eq!(shown.room, None);
        assert_eq!(shown.steps[5], StepState::Stopped);
        assert_eq!(shown.buttons, RESTART);
        assert_eq!(shown.focus, Some(Action::Retry));
        let stopped =
            present_with_restart(Language::Ja, &view, None, Some(Failure::DongleStopped)).unwrap();
        assert_eq!(
            stopped.heading,
            failed(Language::Ja, Failure::DongleStopped, None).heading
        );
        assert_eq!(stopped.picture, Picture::Fault);
        assert_eq!(stopped.buttons, CLOSE);
    }
}

fn area(index: u8) -> SetupArea {
    SetupArea {
        index,
        height: if index < 4 {
            ScanHeight::Low
        } else {
            ScanHeight::High
        },
        wall: index % 4,
    }
}

fn screen(view: &SetupView) -> Screen {
    present(Language::Ja, view, None).expect("visible setup stage")
}

fn mock_word(section: &str, key: &str) -> &'static str {
    let source = include_str!("../../../../docs/design/ui/mock/text.js");
    let setup = source.split_once("    setup: {").expect("setup words").1;
    let section = if section.is_empty() {
        setup
    } else {
        setup.split_once(section).expect("setup word section").1
    };
    let word = section
        .split_once(&format!("{key}: \""))
        .expect("approved setup word")
        .1
        .split_once('"')
        .expect("end of approved setup word")
        .0;
    let design = include_str!("../../../../docs/design/ui/setup.md").replace('|', "");
    assert!(
        design.contains(&word.replace('|', "")),
        "approved setup word must also appear in the design: {word}"
    );
    word
}

#[test]
fn holding_and_centering_words_match_the_approved_mock_character_for_character() {
    for (stage, step, key, expected) in [
        (
            Stage::Starting,
            2,
            "starting",
            "トラッカーを|コンピューターに|向けて、|動かさずに|持ってください",
        ),
        (
            Stage::Center,
            3,
            "center",
            "部屋の中心で、|電源ボタンを押してください",
        ),
        (
            Stage::LowIntro,
            4,
            "lowIntro",
            "しゃがんで、|トラッカーを|コンピューターに|向けてください",
        ),
        (
            Stage::HighIntro,
            5,
            "highIntro",
            "立ち上がって、|トラッカーを|コンピューターに|向けてください",
        ),
    ] {
        assert_eq!(screen(&snapshot(stage, step)).heading, expected);
        assert_eq!(mock_word("", key), expected);
    }
    let expected = "胸の高さで、|トラッカーを|コンピューターに|向けてください";
    assert_eq!(
        screen(&snapshot(Stage::Center, 3)).detail,
        Some(expected.into())
    );
    assert_eq!(mock_word("", "centerNote"), expected);
}

#[test]
fn scan_and_camera_words_match_the_approved_mock_character_for_character() {
    let expected = "トラッカーを|上、|下、|左、|右に|振ってください";
    for index in 0..8 {
        let (stage, step) = if index < 4 {
            (Stage::LowScan, 4)
        } else {
            (Stage::HighScan, 5)
        };
        for armed in [false, true] {
            let mut view = snapshot(stage, step);
            view.area = Some(area(index));
            view.armed = armed;
            assert_eq!(screen(&view).heading, expected);
        }
    }
    assert_eq!(mock_word("", "scan"), expected);

    let mut view = snapshot(Stage::LowScan, 4);
    view.hint = Some(SetupHint::TrackingLost);
    let expected = "トラッカーのカメラを|部屋に向けてください";
    assert_eq!(screen(&view).hint, Some(expected));
    assert_eq!(mock_word("      hint: {", "room"), expected);

    view.failure = Some(Failure::NotTracking);
    let expected = "トラッカーの|カメラを|部屋に|向けて、|もう一度やり直してください";
    assert_eq!(screen(&view).detail, Some(expected.into()));
    assert_eq!(mock_word("      failNext: {", "noPose"), expected);
}

#[test]
fn setup_steps_keep_their_places_and_only_identify_esc_cancels() {
    assert_eq!(title(Language::Ja), "トラッカーのセットアップ");
    let cases = [
        (Stage::Identify, 1, Picture::Identify),
        (Stage::Starting, 2, Picture::HoldStill),
        (Stage::Center, 3, Picture::Center),
        (Stage::LowIntro, 4, Picture::Lower),
        (Stage::LowScan, 4, Picture::Scan(ScanCue::Swing)),
        (Stage::HighIntro, 5, Picture::Raise),
        (Stage::HighScan, 5, Picture::Scan(ScanCue::Swing)),
        (Stage::Refining, 6, Picture::Room),
        (Stage::Result, 6, Picture::Result),
    ];
    for (stage, step, picture) in cases {
        let setup = screen(&snapshot(stage, step));
        let index = usize::from(step - 1);
        assert_eq!(
            setup.steps[index],
            StepState::Current,
            "{}",
            step_labels(Language::Ja)[index]
        );
        assert!(
            setup.steps[..index]
                .iter()
                .all(|state| *state == StepState::Done)
        );
        assert!(
            setup.steps[index + 1..]
                .iter()
                .all(|state| *state == StepState::Upcoming)
        );
        assert_eq!(setup.picture, picture);
        assert_eq!(
            setup.buttons,
            &[Button {
                action: Action::Cancel,
                filled: false
            }]
        );
        assert_eq!(setup.focus, None);
        assert_eq!(
            setup.escape,
            (stage == Stage::Identify).then_some(Action::Cancel)
        );
    }
    let identify = screen(&snapshot(Stage::Identify, 1));
    assert_eq!(
        identify
            .detail
            .expect("map removal warning")
            .replace('|', ""),
        "ボタンを押すと、いまのトラッカーマップは消えます"
    );
    let mut locked = snapshot(Stage::Center, 3);
    locked.can_cancel = false;
    assert!(screen(&locked).buttons.is_empty());
}

#[test]
fn saving_and_save_outcomes_keep_the_result_and_choose_controls() {
    let mut view = snapshot(Stage::Saving, 6);
    view.saving = Some(Saving::Saving);
    let saving = screen(&view);
    assert_eq!(saving.picture, Picture::Result);
    assert_eq!(saving.mark, Mark::Busy);
    assert!(saving.buttons.is_empty());
    assert_eq!((saving.focus, saving.escape), (None, None));

    view.stage = Stage::SaveUnconfirmed;
    view.saving = Some(Saving::Unconfirmed);
    let waiting = screen(&view);
    assert_eq!(waiting.picture, Picture::Result);
    assert_eq!(waiting.steps[5], StepState::Current);
    assert_eq!(waiting.mark, Mark::Wait);
    assert_eq!(
        waiting.buttons,
        &[Button {
            action: Action::Close,
            filled: false
        }]
    );
    assert_eq!((waiting.focus, waiting.escape), (None, Some(Action::Close)));

    view.saving = Some(Saving::Unknown);
    let unknown = screen(&view);
    assert_eq!(unknown.picture, Picture::Result);
    assert_eq!(unknown.steps[5], StepState::Stopped);
    assert_eq!(unknown.mark, Mark::Fault);
    assert_eq!(unknown.buttons, RESTART);
    assert_eq!(
        (unknown.focus, unknown.escape),
        (Some(Action::Retry), Some(Action::Close))
    );

    view.stage = Stage::Done;
    view.saving = Some(Saving::Saved);
    let saved = screen(&view);
    assert_eq!(saved.picture, Picture::Result);
    assert_eq!(saved.steps, [StepState::Done; 6]);
    assert_eq!(saved.mark, Mark::Ok);
    assert_eq!(
        saved.buttons,
        &[Button {
            action: Action::Close,
            filled: true
        }]
    );
    assert_eq!(
        (saved.focus, saved.escape),
        (Some(Action::Close), Some(Action::Close))
    );
    assert!(
        saved
            .detail
            .expect("calibration guidance")
            .contains("SteamVR")
    );

    view.stage = Stage::SaveUnconfirmed;
    view.saving = Some(Saving::Failed);
    view.failure = Some(Failure::SaveFailed);
    let failed = screen(&view);
    assert_eq!(failed.picture, Picture::Result);
    assert_eq!(failed.steps[5], StepState::Stopped);
    assert_eq!(
        failed.heading.replace('|', ""),
        "トラッカーマップを保存できませんでした"
    );
    assert_eq!(
        (failed.focus, failed.escape),
        (Some(Action::Retry), Some(Action::Close))
    );
}

#[test]
fn cancelled_start_stays_uncertain_until_runtime_reports_a_result() {
    let mut view = snapshot(Stage::Starting, 2);
    view.cancelled = true;
    let cases = [
        (
            StartSent::Pending,
            "トラッカーマップが残っているかを確かめています",
            Picture::Wait,
            Mark::Wait,
            None,
            [false, false],
        ),
        (
            StartSent::No,
            "トラッカーマップは、始める前のままです",
            Picture::None,
            Mark::None,
            Some(Action::Close),
            [true, false],
        ),
        (
            StartSent::Maybe,
            "トラッカーマップがありません",
            Picture::Fault,
            Mark::Fault,
            Some(Action::Retry),
            [false, true],
        ),
    ];
    for (sent, heading, picture, mark, focus, filled) in cases {
        view.start_sent = sent;
        let cancelled = screen(&view);
        assert_eq!(cancelled.steps[1], StepState::Stopped);
        assert_eq!(cancelled.heading.replace('|', ""), heading);
        assert_eq!(cancelled.picture, picture);
        assert_eq!(cancelled.mark, mark);
        assert_eq!(cancelled.focus, focus);
        assert_eq!(cancelled.escape, Some(Action::Close));
        assert_eq!(
            cancelled.buttons,
            &[
                Button {
                    action: Action::Close,
                    filled: filled[0]
                },
                Button {
                    action: Action::Retry,
                    filled: filled[1]
                },
            ]
        );
        assert_eq!(cancelled.room, None);
    }
    let idle = snapshot(Stage::Idle, 0);
    assert!(present(Language::Ja, &idle, None).is_none());
    assert_eq!(
        [
            Action::Cancel.label(Language::Ja),
            Action::Close.label(Language::Ja),
            Action::Retry.label(Language::Ja)
        ],
        ["取り消す", "閉じる", "やり直す"]
    );
}

#[test]
fn failures_preserve_the_stop_reason_without_making_a_map_claim() {
    let cases = [
        (
            Failure::HostDisconnected,
            "トラッカー2（…TEST）の接続が切れました",
            RESTART,
        ),
        (
            Failure::HubRunning,
            "VIVE Hubが起動したので、セットアップを止めました",
            CLOSE,
        ),
        (
            Failure::DongleRemoved,
            "ドングルが外れたので、セットアップを止めました",
            CLOSE,
        ),
        (
            Failure::NotTracking,
            "トラッカーが位置を出せませんでした",
            RESTART,
        ),
        (
            Failure::TimedOut,
            "セットアップが時間内に終わりませんでした",
            RESTART,
        ),
    ];
    for (failure, heading, buttons) in cases {
        for sent in [
            StartSent::NotYet,
            StartSent::Pending,
            StartSent::No,
            StartSent::Maybe,
        ] {
            let mut view = snapshot(Stage::LowScan, 4);
            view.failure = Some(failure);
            view.start_sent = sent;
            let stopped = present(Language::Ja, &view, Some("トラッカー2（…TEST）")).unwrap();
            assert_eq!(stopped.heading.replace('|', ""), heading);
            assert_eq!(stopped.mark, Mark::Fault);
            assert_eq!(stopped.picture, Picture::Fault);
            assert_eq!(stopped.steps[3], StepState::Stopped);
            assert_eq!(stopped.buttons, buttons);
            assert_eq!(
                stopped.focus,
                Some(if buttons == CLOSE {
                    Action::Close
                } else {
                    Action::Retry
                })
            );
            assert_eq!(stopped.escape, Some(Action::Close));
            assert_eq!(stopped.room, None);
        }
    }
    let mut view = snapshot(Stage::LowScan, 4);
    view.failure = Some(Failure::HostDisconnected);
    assert_eq!(
        screen(&view).heading.replace('|', ""),
        "トラッカーの接続が切れました"
    );
}

#[test]
fn blocked_starts_stay_off_the_setup_screen() {
    let mut view = snapshot(Stage::Idle, 0);
    for (reason, heading) in [
        (Failure::HubRunning, "VIVE Hubが起動しています"),
        (Failure::DongleRemoved, "ドングルが接続されていません"),
        (Failure::NoTrackers, "トラッカーが接続されていません"),
        (
            Failure::AttachedTrackers,
            "OpenUTの起動前につながったトラッカーがあります",
        ),
    ] {
        view.failure = Some(reason);
        assert!(present(Language::Ja, &view, None).is_none());
        let dialog = blocked(JA, reason);
        assert_eq!(dialog.heading.replace('|', ""), heading);
        assert!(!dialog.detail.is_empty());
        if reason == Failure::AttachedTrackers {
            assert_eq!(
                dialog.detail,
                "トラッカーの電源を入れ直してから、やり直してください"
            );
        }
    }
}

#[test]
fn operation_conflicts_and_attached_trackers_have_close_only_guidance() {
    use openut_runtime::operations::Conflict;
    for reason in [
        Failure::Conflict(Conflict::Pairing),
        Failure::Conflict(Conflict::Setup),
        Failure::Conflict(Conflict::Power),
        Failure::Conflict(Conflict::Unpair),
        Failure::AttachedTrackers,
    ] {
        let expected = blocked(JA, reason);
        assert_eq!(blocked(JA, restart_required(reason)), expected);
        let mut view = snapshot(Stage::Idle, 0);
        view.failure = Some(reason);
        assert!(present(Language::Ja, &view, None).is_none());
        view.stage = Stage::LowScan;
        view.step = 4;
        let stopped = present_with_restart(Language::Ja, &view, None, Some(reason)).unwrap();
        assert_eq!(stopped.heading, expected.heading);
        assert_eq!(stopped.detail, Some(expected.detail));
        assert_eq!(stopped.buttons, CLOSE);
        assert_eq!(stopped.focus, Some(Action::Close));
        assert_eq!(stopped.escape, Some(Action::Close));
    }
}

#[test]
fn stopped_reason_aliases_keep_the_same_setup_screen() {
    let mut view = snapshot(Stage::LowScan, 4);
    for (first, second) in [
        (Failure::HubRunning, Failure::HubAppeared),
        (Failure::DongleRemoved, Failure::DongleStopped),
    ] {
        view.failure = Some(first);
        let first_screen = present(Language::Ja, &view, None).unwrap();
        view.failure = Some(second);
        assert_eq!(present(Language::Ja, &view, None).unwrap(), first_screen);
        assert_eq!(first_screen.buttons, CLOSE);
    }
}

fn stop_cases() -> [(Failure, &'static str, &'static str); 3] {
    [
        (
            Failure::HubAppeared,
            "VIVE Hubが起動したので、セットアップを止めました",
            "VIVE Hubを終了してから、OpenUTを再起動してください",
        ),
        (
            Failure::DongleStopped,
            "ドングルが外れたので、セットアップを止めました",
            "ドングルをPCに接続し、OpenUTを再起動してください",
        ),
        (
            Failure::CaptureOverflow,
            "ドングルとの通信に問題が起きたので、セットアップを止めました",
            "OpenUTを再起動してください",
        ),
    ]
}

#[test]
fn latched_stops_use_setup_specific_headings_and_only_the_filled_close_action() {
    for (reason, heading, detail) in stop_cases() {
        assert_ne!(blocked(JA, reason).heading, heading);
        assert_eq!(restart_required(reason), reason);
        let mut view = snapshot(Stage::Idle, 0);
        view.failure = Some(reason);
        assert!(present(Language::Ja, &view, None).is_none());

        view.stage = Stage::LowScan;
        view.step = 4;
        let stopped = present_with_restart(Language::Ja, &view, None, Some(reason)).unwrap();
        assert_eq!(stopped.heading.replace('|', ""), heading);
        assert_eq!(
            stopped.detail.map(|s| s.replace('|', "")),
            Some(detail.to_owned())
        );
        assert_eq!(stopped.mark, Mark::Fault);
        assert_eq!(stopped.picture, Picture::Fault);
        assert_eq!(stopped.steps[3], StepState::Stopped);
        assert_eq!(stopped.buttons, CLOSE);
        assert_eq!(stopped.buttons[0].action.label(Language::Ja), "閉じる");
        assert_eq!(stopped.focus, Some(Action::Close));
        assert_eq!(stopped.escape, Some(Action::Close));
    }
}

#[test]
fn restart_dialogs_use_the_approved_reason_specific_heading_and_details() {
    for (reason, mapped, heading, detail) in [
        (
            Failure::HubRunning,
            Failure::HubAppeared,
            "VIVE Hubが起動したので、操作を止めています",
            "VIVE Hubを終了してから、OpenUTを再起動してください",
        ),
        (
            Failure::DongleRemoved,
            Failure::DongleStopped,
            "ドングルが外れたので、操作を止めています",
            "ドングルをPCに接続し、OpenUTを再起動してください",
        ),
    ] {
        assert_eq!(restart_required(reason), mapped);
        assert_eq!(
            blocked(JA, restart_required(reason)),
            Blocked {
                heading: heading.into(),
                detail: detail.into()
            }
        );
    }
    for reason in [
        Failure::SendingDisabled,
        Failure::NoTrackers,
        Failure::HubAppeared,
        Failure::CaptureOverflow,
        Failure::DongleStopped,
        Failure::HostDisconnected,
        Failure::NotTracking,
        Failure::TimedOut,
    ] {
        assert_eq!(restart_required(reason), reason);
    }
}

#[test]
fn latched_snapshot_cause_replaces_the_actual_gate_failure_screen_and_retry() {
    for gate_failure in [
        Failure::HostDisconnected,
        Failure::NotTracking,
        Failure::TimedOut,
        Failure::SendingDisabled,
    ] {
        for (latched, heading, detail) in stop_cases() {
            for (stage, step) in [
                (Stage::Identify, 1),
                (Stage::LowScan, 4),
                (Stage::Saving, 6),
            ] {
                let mut view = snapshot(stage, step);
                view.failure = Some(gate_failure);
                assert_eq!(present(Language::Ja, &view, None).unwrap().buttons, RESTART);
                let stopped =
                    present_with_restart(Language::Ja, &view, None, Some(latched)).unwrap();
                assert_eq!(stopped.heading.replace('|', ""), heading);
                assert_eq!(
                    stopped.detail.map(|s| s.replace('|', "")),
                    Some(detail.to_owned())
                );
                assert_eq!(stopped.buttons, CLOSE);
                assert_eq!(stopped.focus, Some(Action::Close));
                assert_eq!(stopped.escape, Some(Action::Close));
                assert_eq!(stopped.steps[usize::from(step - 1)], StepState::Stopped);
                assert_eq!(view.failure, Some(gate_failure));
            }
        }
    }
}

#[test]
fn currently_running_hub_replaces_a_previous_stop_reason_on_the_stopped_screen() {
    for first in [
        Failure::HostDisconnected,
        Failure::DongleRemoved,
        Failure::DongleStopped,
        Failure::CaptureOverflow,
    ] {
        let mut view = snapshot(Stage::LowScan, 4);
        view.failure = Some(first);
        let shown =
            present_with_restart(Language::Ja, &view, None, Some(Failure::HubAppeared)).unwrap();
        assert_eq!(shown.heading.replace('|', ""), stop_cases()[0].1);
        assert_eq!(
            shown.detail.map(|s| s.replace('|', "")),
            Some(stop_cases()[0].2.to_owned())
        );
        assert_eq!(shown.buttons, CLOSE);
    }
}

#[test]
fn late_latches_preserve_cancelled_and_saved_map_outcomes_including_stage_ten_save_failure() {
    let mut cases = Vec::new();
    for sent in [StartSent::Maybe, StartSent::Pending, StartSent::No] {
        let mut view = snapshot(Stage::Starting, 2);
        view.cancelled = true;
        view.start_sent = sent;
        cases.push(view);
    }
    let mut saved = snapshot(Stage::Done, 6);
    saved.saving = Some(Saving::Saved);
    cases.push(saved);
    for saving in [Saving::Unconfirmed, Saving::Unknown] {
        let mut view = snapshot(Stage::SaveUnconfirmed, 6);
        view.saving = Some(saving);
        cases.push(view);
    }
    let mut failed = snapshot(Stage::Saving, 6);
    failed.saving = Some(Saving::Failed);
    failed.failure = Some(Failure::SaveFailed);
    cases.push(failed);
    for view in cases {
        let before = present(Language::Ja, &view, None).unwrap();
        for (latched, _, _) in stop_cases() {
            assert_eq!(
                present_with_restart(Language::Ja, &view, None, Some(latched)).unwrap(),
                before,
                "{:?}/{:?}",
                view.stage,
                view.start_sent
            );
            assert_eq!(restart_required(latched), latched);
            assert!(
                blocked(JA, restart_required(latched))
                    .detail
                    .contains("再起動してください")
            );
        }
    }
}

#[test]
fn scan_instructions_follow_area_transitions_without_front_or_arming_prompts() {
    let mut view = snapshot(Stage::HighIntro, 5);
    view.area = Some(area(3)); // The preceding scanner area can remain during the intro.
    assert_eq!(
        screen(&view).room,
        Some(Room {
            current: None,
            next: Some(4)
        })
    );

    view.stage = Stage::HighScan;
    view.area = Some(area(4));
    view.next_area_started = true;
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::Swing));
    assert_eq!(
        screen(&view).room,
        Some(Room {
            current: Some(4),
            next: None
        })
    );

    view.next_area_started = false;
    view.armed = true;
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::Swing));
    view.armed = false;
    view.marks = [1, 0, 0, 0];
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::Swing));

    view.area_done = true;
    view.areas[4] = AreaOutcome::TimedOut;
    let timed_out = screen(&view);
    assert_eq!(timed_out.picture, Picture::Scan(ScanCue::TurnRight));
    assert_eq!(
        timed_out.room,
        Some(Room {
            current: None,
            next: Some(5)
        })
    );
    view.armed = true;
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::TurnRight));
    view.next_area_started = true;
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::Swing));
    view.next_area_started = false;

    view.area = Some(area(7));
    assert_eq!(screen(&view).picture, Picture::Scan(ScanCue::AreaFinished));
    assert_eq!(
        screen(&view).room,
        Some(Room {
            current: None,
            next: None
        })
    );
}

#[test]
fn current_hints_and_result_quality_use_the_design_words() {
    let mut view = snapshot(Stage::Center, 3);
    view.hint = Some(SetupHint::HoldLevel);
    assert_eq!(screen(&view).hint, Some("まっすぐ|持ってください"));
    view.stage = Stage::HighScan;
    view.hint = Some(SetupHint::MoveSlowly);
    assert_eq!(screen(&view).hint, Some("ゆっくり|動かしてください"));
    view.hint = Some(SetupHint::TrackingLost);
    assert_eq!(
        screen(&view).hint,
        Some("トラッカーのカメラを|部屋に向けてください")
    );
    view.stage = Stage::Refining;
    assert_eq!(screen(&view).hint, None);
    assert_eq!(
        [
            AreaQuality::Good,
            AreaQuality::Fair,
            AreaQuality::Poor,
            AreaQuality::Unknown
        ]
        .map(|quality| quality_label(Language::Ja, quality)),
        ["良好", "普通", "悪い", "分からない"]
    );
}

#[test]
fn loss_uses_the_approved_words_and_keeps_the_current_step_without_a_countdown() {
    use openut_runtime::setup::SetupLost;
    let heading = "トラッカーが|位置を|見失いました";
    let detail = "胸の高さで、|トラッカーを|コンピューターに|向けて、|動かさずに持ってください";
    assert_eq!(mock_word("", "lost"), heading);
    assert_eq!(mock_word("", "lostNext"), detail);
    for (stage, step) in [
        (Stage::Center, 3),
        (Stage::LowIntro, 4),
        (Stage::LowScan, 4),
        (Stage::HighIntro, 5),
        (Stage::HighScan, 5),
    ] {
        let mut view = snapshot(stage, step);
        view.hint = Some(SetupHint::TrackingLost);
        let ordinary = screen(&view);
        assert!(!ordinary.lost);
        assert_eq!(
            ordinary.hint,
            Some("トラッカーのカメラを|部屋に向けてください")
        );
        view.lost = Some(SetupLost {
            elapsed_s: 0,
            remaining_s: 20,
        });
        let lost = screen(&view);
        assert!(lost.lost);
        assert_eq!(lost.heading, heading);
        assert_eq!(lost.detail, Some(detail.into()));
        assert_eq!(lost.hint, None);
        assert_eq!(lost.mark, Mark::Fault);
        assert_eq!(lost.picture, ordinary.picture);
        assert_eq!(lost.room, ordinary.room);
        assert_eq!(lost.steps, ordinary.steps);
        assert_eq!(lost.steps[usize::from(step - 1)], StepState::Current);
        assert_eq!(lost.buttons, CANCEL);
        assert_eq!((lost.focus, lost.escape), (None, None));
        view.lost = Some(SetupLost {
            elapsed_s: 19,
            remaining_s: 1,
        });
        assert_eq!(
            screen(&view),
            lost,
            "loss seconds must not change the screen"
        );
        view.lost = None;
        assert_eq!(
            screen(&view),
            ordinary,
            "recovery has no remembered display state"
        );
    }
}

#[test]
fn recovered_scan_instructions_follow_the_current_snapshot_at_every_area() {
    use openut_runtime::setup::SetupLost;
    for index in 0..8 {
        for area_done in [false, true] {
            for armed in [false, true] {
                let stage = if index < 4 {
                    Stage::LowScan
                } else {
                    Stage::HighScan
                };
                let mut view = snapshot(stage, if index < 4 { 4 } else { 5 });
                view.area = Some(area(index));
                view.area_done = area_done;
                view.armed = armed;
                view.marks = [2, 1, 2, 1];
                view.lost = Some(SetupLost {
                    elapsed_s: 4,
                    remaining_s: 16,
                });
                assert_eq!(screen(&view).heading, mock_word("", "lost"));
                view.lost = None;
                view.hint = None;
                let recovered = screen(&view);
                assert!(!recovered.lost);
                assert_eq!(recovered.hint, None);
                let expected = match (area_done, index % 4 == 3) {
                    (false, _) => mock_word("", "scan"),
                    (true, false) => mock_word("", "turn"),
                    (true, true) => mock_word("", "scanned"),
                };
                assert_eq!(
                    recovered.heading, expected,
                    "area={index} done={area_done} armed={armed}"
                );
                assert_eq!(
                    recovered,
                    screen(&view),
                    "missing intermediate frames has no effect"
                );
            }
        }
    }
    for (stage, step, index) in [(Stage::LowScan, 4, 0), (Stage::HighScan, 5, 4)] {
        let mut view = snapshot(stage, step);
        view.area = Some(area(index));
        view.armed = false;
        assert_eq!(screen(&view).heading, mock_word("", "scan"));
        view.armed = true;
        assert_eq!(screen(&view).heading, mock_word("", "scan"));
    }
}

#[test]
fn stale_loss_metadata_never_overrides_cancellation_failure_or_other_stages() {
    use openut_runtime::setup::SetupLost;
    let lost = SetupLost {
        elapsed_s: 19,
        remaining_s: 1,
    };
    for stage in [
        Stage::Identify,
        Stage::Starting,
        Stage::Refining,
        Stage::Result,
        Stage::Saving,
        Stage::Done,
        Stage::SaveUnconfirmed,
    ] {
        let mut view = snapshot(stage, 6);
        let ordinary = screen(&view);
        view.lost = Some(lost);
        assert!(!tracking_lost(&view));
        assert_eq!(screen(&view), ordinary, "{stage:?}");
    }
    for cancelled in [false, true] {
        for failure in [
            None,
            Some(Failure::NotTracking),
            Some(Failure::TrackingNotRecovered),
        ] {
            if !cancelled && failure.is_none() {
                continue;
            }
            let mut view = snapshot(Stage::LowScan, 4);
            view.cancelled = cancelled;
            view.failure = failure;
            let ordinary = screen(&view);
            view.lost = Some(lost);
            assert!(!tracking_lost(&view));
            assert_eq!(screen(&view), ordinary);
        }
    }
}

#[test]
fn tracking_not_recovered_has_its_approved_failure_copy_and_retry_controls() {
    for (stage, step) in [
        (Stage::Center, 3),
        (Stage::LowScan, 4),
        (Stage::HighScan, 5),
    ] {
        let mut view = snapshot(stage, step);
        view.failure = Some(Failure::TrackingNotRecovered);
        let stopped = screen(&view);
        assert_eq!(stopped.heading, mock_word("      fail: {", "lost"));
        assert_eq!(
            stopped.detail,
            Some(mock_word("      failNext: {", "lost").into())
        );
        assert_eq!(stopped.picture, Picture::Fault);
        assert_eq!(stopped.mark, Mark::Fault);
        assert!(!stopped.lost);
        assert_eq!(stopped.hint, None);
        assert_eq!(stopped.buttons, RESTART);
        assert_eq!(
            (stopped.focus, stopped.escape),
            (Some(Action::Retry), Some(Action::Close))
        );
        assert_eq!(stopped.steps[usize::from(step - 1)], StepState::Stopped);
        view.failure = Some(Failure::NotTracking);
        let not_tracking = screen(&view);
        assert_eq!(not_tracking.heading, mock_word("      fail: {", "noPose"));
        assert_eq!(
            not_tracking.detail,
            Some(mock_word("      failNext: {", "noPose").into())
        );
        assert_ne!(stopped, not_tracking);
    }
}
