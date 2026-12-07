use std::cell::RefCell;

use super::*;

const FAILURE: &str = "設定を読み込めませんでした。";
const USAGE: &str =
    "openut [--autostart] [--record] [--config FILE] | openut --log-watch\nopenut --help";
const TRY: &str = "--tryはなくなりました。\n引数を付けずに起動してください";

fn context() -> Context {
    Context {
        scene: Scene::Desktop,
        autostart: false,
        desktop: DesktopState::default(),
        restarted: false,
        updated: false,
    }
}

#[test]
fn desktop_errors_cover_both_sides_of_the_first_frame_and_keep_busy_text() {
    let busy = crate::paths::TrackerNamesLoadNotice::Busy.message();
    assert_eq!(
        busy,
        "OpenUTはすでに起動しています\nトレイのOpenUTのアイコンから開いてください"
    );
    for opened in [false, true] {
        let mut input = context();
        input.desktop.window_opened = opened;
        assert_eq!(message(input, busy).as_deref(), Some(busy));
        assert_eq!(
            message(input, FAILURE).as_deref(),
            Some("エラーのため、OpenUTを終了します\n設定を読み込めませんでした。")
        );
    }
}

#[test]
fn background_suppression_ends_after_the_window_has_ever_opened() {
    let mut input = context();
    input.autostart = true;
    assert_eq!(message(input, FAILURE), None);
    input.desktop.window_opened = true;
    assert!(message(input, FAILURE).is_some());
}

#[test]
fn argument_failures_are_visible_but_subcommand_failures_remain_console_only() {
    for autostart in [false, true] {
        let mut input = context();
        input.autostart = autostart;
        input.scene = Scene::Arguments;
        assert_eq!(
            message(input, USAGE),
            Some(format!("起動の引数が正しくありません\n{USAGE}"))
        );
        input.scene = Scene::RemovedTry;
        assert_eq!(message(input, TRY).as_deref(), Some(TRY));
        input.scene = Scene::Subcommand;
        assert_eq!(message(input, FAILURE), None);
    }
}

#[test]
fn relaunch_failures_override_background_and_subcommand_rules_only_before_opening() {
    for autostart in [false, true] {
        for scene in [Scene::Desktop, Scene::Subcommand, Scene::Arguments] {
            let mut input = context();
            input.autostart = autostart;
            input.scene = scene;
            input.restarted = true;
            assert_eq!(
                message(input, FAILURE),
                Some(crate::restart::early_error_message(FAILURE))
            );
            input.updated = true;
            assert_eq!(
                message(input, FAILURE),
                Some(crate::restart::update::early_error_message(FAILURE))
            );
        }
    }
    let mut input = context();
    input.restarted = true;
    input.updated = true;
    input.desktop.window_opened = true;
    assert_eq!(
        message(input, FAILURE).unwrap(),
        format!("エラーのため、OpenUTを終了します\n{FAILURE}")
    );
}

#[test]
fn current_user_exit_choices_never_create_a_second_dialog_even_in_a_relaunched_background_run() {
    for end in [
        DesktopEnd::UserQuit,
        DesktopEnd::Restart,
        DesktopEnd::Update,
    ] {
        for opened in [false, true] {
            let input = Context {
                autostart: true,
                restarted: true,
                updated: true,
                desktop: DesktopState {
                    window_opened: opened,
                    end,
                },
                ..context()
            };
            assert_eq!(message(input, FAILURE), None);
        }
    }
}

#[test]
fn a_fake_exit_cannot_run_until_the_visible_dialog_has_closed() {
    let trace = RefCell::new(Vec::new());
    let code = finish_with(
        context(),
        FAILURE,
        |text| {
            assert!(text.ends_with(FAILURE));
            trace.borrow_mut().push("dialog");
            trace.borrow_mut().push("dismissed");
        },
        || {
            assert_eq!(*trace.borrow(), ["dialog", "dismissed"]);
            trace.borrow_mut().push("exit:1");
            1
        },
    );
    assert_eq!(code, 1);
    assert_eq!(*trace.borrow(), ["dialog", "dismissed", "exit:1"]);
}

#[test]
fn user_quit_cleanup_error_is_logged_as_fixed_text_without_a_dialog() {
    let logged = RefCell::new(Vec::new());
    assert!(
        native_cleanup_with(Ok::<(), &str>(()), |line| logged
            .borrow_mut()
            .push(line.to_owned()))
        .is_ok()
    );
    assert!(logged.borrow().is_empty());
    let error = native_cleanup_with(Err("synthetic-private-native-detail"), |line| {
        logged.borrow_mut().push(line.to_owned())
    })
    .unwrap_err();
    assert_eq!(
        *logged.borrow(),
        ["ウィンドウとトレイの処理が途中で終了しました。"]
    );
    assert!(!error.contains("synthetic-private-native-detail"));
    let mut input = context();
    input.desktop = DesktopState {
        window_opened: true,
        end: DesktopEnd::UserQuit,
    };
    let code = finish_with(
        input,
        &error,
        |_| panic!("an explicit quit must not show another dialog"),
        || {
            assert_eq!(logged.borrow().len(), 1);
            1
        },
    );
    assert_eq!(code, 1);
}

#[test]
fn saved_startup_and_window_events_replay_notification_decisions_in_order() {
    let mut input = context();
    let mut last_ms = None;
    let mut decisions = 0;
    for line in include_str!("../../tests/fixtures/startup-errors/events.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 3);
        let ms = fields[0].parse::<u64>().unwrap();
        assert!(last_ms.is_none_or(|last| last < ms));
        last_ms = Some(ms);
        match fields[1] {
            "manual" => input = context(),
            "autostart" => {
                input = Context {
                    autostart: true,
                    ..context()
                }
            }
            "updated-autostart" => {
                input = Context {
                    autostart: true,
                    updated: true,
                    ..context()
                }
            }
            "restarted-subcommand" => {
                input = Context {
                    scene: Scene::Subcommand,
                    restarted: true,
                    ..context()
                }
            }
            "subcommand" => {
                input = Context {
                    scene: Scene::Subcommand,
                    ..context()
                }
            }
            "open" => input.desktop.window_opened = true,
            // Hiding changes visibility, not whether the window has ever opened.
            "hide" => assert!(input.desktop.window_opened),
            "quit" => input.desktop.end = DesktopEnd::UserQuit,
            "restart" => input.desktop.end = DesktopEnd::Restart,
            "error" => {
                let expected = match fields[2] {
                    "generic" => Some(format!("エラーのため、OpenUTを終了します\n{FAILURE}")),
                    "updated" => Some(crate::restart::update::early_error_message(FAILURE)),
                    "restarted" => Some(crate::restart::early_error_message(FAILURE)),
                    "none" => None,
                    value => panic!("unknown expected notification: {value}"),
                };
                assert_eq!(message(input, FAILURE), expected, "event at {ms} ms");
                decisions += 1;
            }
            event => panic!("unknown synthetic event: {event}"),
        }
    }
    assert_eq!(decisions, 9);
}
