use std::sync::mpsc::{SyncSender, sync_channel};

use crate::calib_flow::{CalibrationFailure, CalibrationHint};

use super::*;

const HANDLES: OverlayHandles = OverlayHandles {
    dashboard: 41,
    thumbnail: 42,
};

fn connected(epoch: u64) -> ClientState {
    ClientState {
        connected: true,
        connection_epoch: epoch,
        fingerprint: None,
    }
}

fn view(status: CalibrationStatus) -> CalibrationView {
    CalibrationView {
        status,
        has_calibration: false,
        needs_recalibration: false,
        devices: crate::calib_flow::devices::CalibrationDevices::default(),
        start: matches!(
            status,
            CalibrationStatus::Needed
                | CalibrationStatus::NeedsRecalibration
                | CalibrationStatus::Failed(_)
        )
        .then_some(crate::calib_flow::CalibrationStart::LaserOnly),
        pair: match status {
            CalibrationStatus::Collecting { pair, .. } => pair,
            _ => None,
        },
    }
}

fn collecting_view(
    progress: u8,
    remaining_s: u64,
    hint: Option<CalibrationHint>,
) -> CalibrationView {
    view(CalibrationStatus::Collecting {
        progress,
        remaining_s,
        hint,
        counted_ms: 0,
        counting: false,
        pair: None,
    })
}

fn mouse() -> MouseEvent {
    // OpenVR reports bottom-left coordinates, while the rendered button starts at y=304.
    MouseEvent {
        handle: HANDLES.dashboard,
        kind: MouseEventKind::ButtonDown,
        button: LEFT_BUTTON,
        x: 60.0,
        y: pixels::HEIGHT as f32 - 320.0,
    }
}

#[derive(Default)]
struct MockOverlay {
    attempts: Vec<(u64, OverlayCommand)>,
    reply: Option<SyncSender<OverlayResult>>,
    full: bool,
}

impl MockOverlay {
    fn tick(
        &mut self,
        board: &mut BoardOverlay,
        state: ClientState,
        view: CalibrationView,
    ) -> Result<(), BoardError> {
        board.update(
            state,
            view,
            |epoch, command| {
                self.attempts.push((epoch, command.clone()));
                if self.full {
                    return Err(command);
                }
                let (send, receive) = sync_channel(1);
                self.reply = Some(send);
                Ok(receive)
            },
            |view| if view.is_some() { vec![2] } else { vec![1] },
        )
    }

    fn respond(&mut self, result: OverlayResult) {
        self.reply
            .take()
            .expect("a submitted command")
            .send(result)
            .unwrap();
    }

    fn last(&self) -> &(u64, OverlayCommand) {
        self.attempts.last().unwrap()
    }

    fn show(&mut self, board: &mut BoardOverlay, state: ClientState, view: CalibrationView) {
        self.tick(board, state, view).unwrap();
        self.respond(Ok(Some(CreatedOverlay::Dashboard(HANDLES))));
        for _ in 0..4 {
            self.tick(board, state, view).unwrap();
            self.respond(Ok(None));
        }
        self.tick(board, state, view).unwrap();
    }
}

#[test]
fn configures_one_overlay_and_only_accepts_primary_presses_on_its_visible_button() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(3);
    let needed = view(CalibrationStatus::Needed);
    vr.tick(&mut board, ClientState::default(), needed).unwrap();
    assert!(vr.attempts.is_empty());
    assert_eq!(board.press(state, mouse()), None);

    vr.show(&mut board, state, needed);
    let commands: Vec<_> = vr
        .attempts
        .iter()
        .map(|(epoch, command)| {
            assert_eq!(*epoch, 3);
            command
        })
        .collect();
    assert!(matches!(
        commands.as_slice(),
        [
            OverlayCommand::CreateDashboard { .. },
            OverlayCommand::SetWidth { handle: 41, .. },
            OverlayCommand::SetMouseScale { handle: 41, .. },
            OverlayCommand::SetImage { handle: 42, .. },
            OverlayCommand::SetTextureImage { handle: 41, .. },
        ]
    ));
    assert_eq!(
        commands[2],
        &OverlayCommand::SetMouseScale {
            handle: 41,
            width: pixels::WIDTH as f32,
            height: pixels::HEIGHT as f32
        }
    );
    assert_eq!(board.press(state, mouse()), Some(BoardAction::Start));
    for other in [
        MouseEvent {
            handle: HANDLES.thumbnail,
            ..mouse()
        },
        MouseEvent {
            kind: MouseEventKind::Move,
            ..mouse()
        },
        MouseEvent {
            kind: MouseEventKind::ButtonUp,
            ..mouse()
        },
        MouseEvent {
            button: 2,
            ..mouse()
        },
        MouseEvent { x: 10.0, ..mouse() },
        MouseEvent {
            y: 320.0,
            ..mouse()
        },
        MouseEvent {
            x: f32::NAN,
            ..mouse()
        },
    ] {
        assert_eq!(board.press(state, other), None);
    }
    assert_eq!(board.press(connected(4), mouse()), None);

    let collecting = collecting_view(25, 12, None);
    vr.tick(&mut board, state, collecting).unwrap();
    assert!(matches!(
        vr.last().1,
        OverlayCommand::SetTextureImage { handle: 41, .. }
    ));
    vr.respond(Ok(None));
    vr.tick(&mut board, state, collecting).unwrap();
    assert_eq!(board.press(state, mouse()), Some(BoardAction::Cancel));
    assert_eq!(vr.attempts.len(), 6, "unchanged view does not upload again");

    let saving = view(CalibrationStatus::Saving);
    vr.tick(&mut board, state, saving).unwrap();
    vr.respond(Ok(None));
    vr.tick(&mut board, state, saving).unwrap();
    assert_eq!(board.press(state, mouse()), None);
    assert_eq!(vr.attempts.len(), 7);
}

#[test]
fn gate_changes_replace_a_pending_button_start_hint_without_removing_the_laser_action() {
    use crate::calib_flow::CalibrationStart;
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    let mut by_button = view(CalibrationStatus::Needed);
    by_button.start = Some(CalibrationStart::ByButton);
    vr.show(&mut board, state, by_button);
    let mut pending = view(CalibrationStatus::NeedsRecalibration);
    pending.start = Some(CalibrationStart::ByButton);
    vr.tick(&mut board, state, pending).unwrap();
    let laser = view(CalibrationStatus::NeedsRecalibration);
    vr.tick(&mut board, state, laser).unwrap();
    assert!(!board.uploads_settled(laser));
    for _ in 0..4 {
        if vr.reply.is_some() {
            vr.respond(Ok(None));
        }
        vr.tick(&mut board, state, laser).unwrap();
        if board.uploads_settled(laser) {
            break;
        }
    }
    assert_eq!(board.shown, Some(laser));
    assert!(board.uploads_settled(laser));
    assert_eq!(board.press(state, mouse()), Some(BoardAction::Start));
}

#[test]
fn a_device_card_change_invalidates_the_provisional_dashboard_view() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    let mut current = view(CalibrationStatus::Needed);
    vr.show(&mut board, state, current);
    let previous = current;
    current.devices.controllers[0].id = Some(3);
    current.devices.controllers[0].state =
        crate::calib_flow::devices::CalibrationDeviceState::Waiting;
    assert_ne!(previous, current);
    assert!(!pixels::same_content(previous, current));
    let count = vr.attempts.len();
    vr.tick(&mut board, state, current).unwrap();
    assert_eq!(vr.attempts.len(), count + 1);
    assert!(matches!(board.stage, Stage::Paint(painted) if painted.devices == current.devices));
}

#[test]
fn saving_visibility_uses_only_its_first_successful_image_reply() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    vr.show(&mut board, state, view(CalibrationStatus::Needed));
    assert_eq!(board.take_saving_shown(Duration::ZERO), None);
    let collecting = collecting_view(99, 0, None);
    vr.tick(&mut board, state, collecting).unwrap();
    vr.respond(Ok(None));
    vr.tick(&mut board, state, collecting).unwrap();
    assert_eq!(board.take_saving_shown(Duration::from_millis(20)), None);

    let saving = view(CalibrationStatus::Saving);
    vr.tick(&mut board, state, saving).unwrap();
    assert_eq!(board.take_saving_shown(Duration::from_millis(30)), None);
    vr.respond(Ok(None));
    vr.tick(&mut board, state, saving).unwrap();
    assert_eq!(
        board.take_saving_shown(Duration::from_millis(50)),
        Some(Duration::from_millis(50))
    );
    assert_eq!(board.take_saving_shown(Duration::from_millis(60)), None);

    let failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    vr.tick(&mut board, state, failed).unwrap();
    vr.respond(Ok(None));
    vr.tick(&mut board, state, failed).unwrap();
    assert_eq!(board.press(state, mouse()), Some(BoardAction::RetrySave));
    vr.tick(&mut board, state, saving).unwrap();
    vr.respond(Err("fixture upload failure".to_owned()));
    assert!(vr.tick(&mut board, state, saving).is_err());
    assert_eq!(board.take_saving_shown(Duration::from_millis(100)), None);
}

#[test]
fn reconnection_recreates_the_board_without_sending_an_old_handle_to_the_new_epoch() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let needed = view(CalibrationStatus::Needed);
    vr.show(&mut board, connected(1), needed);
    vr.tick(&mut board, connected(2), needed).unwrap();
    assert!(matches!(
        vr.last(),
        (2, OverlayCommand::CreateDashboard { .. })
    ));
    assert_eq!(board.press(connected(2), mouse()), None);
    vr.tick(&mut board, connected(2), needed).unwrap();
    assert_eq!(vr.attempts.len(), 6, "waits for the in-flight request");
}

#[test]
fn ten_seconds_of_changes_use_the_texture_path_and_preserve_terminal_states() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    vr.show(&mut board, state, view(CalibrationStatus::Needed));

    // Replay ten seconds at 60 Hz. Acknowledging each upload on the next tick
    // exercises the same single-in-flight command path as the real worker.
    for frame in 0..600 {
        let progress = ((frame * 99) / 600) as u8;
        let remaining_s = 10 - frame as u64 / 60;
        vr.tick(
            &mut board,
            state,
            collecting_view(progress, remaining_s, None),
        )
        .unwrap();
        if vr.reply.is_some() {
            vr.respond(Ok(None));
        }
    }
    for terminal in [
        collecting_view(99, 0, None),
        view(CalibrationStatus::Saving),
        view(CalibrationStatus::Completed {
            position_rms_m: 0.01,
            sample_count: 100,
        }),
        view(CalibrationStatus::Failed(CalibrationFailure::Small)),
    ] {
        vr.tick(&mut board, state, terminal).unwrap();
        assert!(
            !board.uploads_settled(terminal),
            "wait for the final GPU upload reply"
        );
        assert!(matches!(
            vr.last().1,
            OverlayCommand::SetTextureImage { handle: 41, .. }
        ));
        vr.respond(Ok(None));
        vr.tick(&mut board, state, terminal).unwrap();
        assert_eq!(board.shown, Some(terminal));
        assert!(board.uploads_settled(terminal));
    }
    assert!(vr.attempts.iter().all(|(_, command)| !matches!(
        command,
        OverlayCommand::SetImage { handle: 41, .. }
            | OverlayCommand::Hide { .. }
            | OverlayCommand::Destroy { .. }
    )));
    let before = vr.attempts.len();
    let unchanged = view(CalibrationStatus::Failed(CalibrationFailure::Small));
    for _ in 0..60 {
        vr.tick(&mut board, state, unchanged).unwrap();
    }
    assert_eq!(
        vr.attempts.len(),
        before,
        "unchanged images are not resubmitted"
    );
}

#[test]
fn slow_uploads_preserve_99_saving_and_both_terminal_outcomes_in_order() {
    for finished in [
        view(CalibrationStatus::Completed {
            position_rms_m: 0.01,
            sample_count: 100,
        }),
        view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
    ] {
        let mut board = BoardOverlay::default();
        let mut vr = MockOverlay::default();
        let state = connected(1);
        vr.show(&mut board, state, view(CalibrationStatus::Needed));
        vr.tick(&mut board, state, collecting_view(98, 1, None))
            .unwrap();
        let milestones = [
            collecting_view(99, 0, None),
            view(CalibrationStatus::Saving),
            finished,
        ];
        for next in milestones {
            vr.tick(&mut board, state, next).unwrap();
        }
        assert_eq!(board.required.len(), 3);
        assert_eq!(vr.attempts.len(), 6, "one upload remains in flight");
        vr.respond(Ok(None));
        for expected in milestones {
            vr.tick(&mut board, state, finished).unwrap();
            assert!(matches!(board.stage, Stage::Paint(paint) if paint == expected));
            assert!(!board.uploads_settled(finished));
            vr.respond(Ok(None));
        }
        vr.tick(&mut board, state, finished).unwrap();
        assert_eq!(board.shown, Some(finished));
        assert!(board.required.is_empty());
        assert!(board.uploads_settled(finished));
    }
}

#[test]
fn a_new_attempt_discards_queued_milestones_from_the_previous_attempt() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    vr.show(&mut board, state, view(CalibrationStatus::Needed));
    vr.tick(&mut board, state, collecting_view(98, 1, None))
        .unwrap();
    vr.tick(&mut board, state, collecting_view(99, 0, None))
        .unwrap();
    vr.tick(&mut board, state, view(CalibrationStatus::Saving))
        .unwrap();
    vr.tick(
        &mut board,
        state,
        view(CalibrationStatus::Failed(CalibrationFailure::Small)),
    )
    .unwrap();
    let restarted = collecting_view(0, 20, None);
    vr.tick(&mut board, state, restarted).unwrap();
    assert!(board.required.is_empty());
    vr.respond(Ok(None));
    vr.tick(&mut board, state, restarted).unwrap();
    assert!(matches!(board.stage, Stage::Paint(paint) if paint == restarted));
}

#[test]
fn partially_created_board_is_removed_and_failure_is_reported_once_per_epoch() {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let state = connected(1);
    let needed = view(CalibrationStatus::Needed);
    vr.tick(&mut board, state, needed).unwrap();
    vr.respond(Ok(Some(CreatedOverlay::Dashboard(HANDLES))));
    vr.tick(&mut board, state, needed).unwrap();
    vr.respond(Err("fixture error".into()));
    vr.full = true;
    assert_eq!(
        vr.tick(&mut board, state, needed),
        Err(BoardError::Overlay("fixture error".into()))
    );
    assert_eq!(
        vr.last(),
        &(
            1,
            OverlayCommand::Destroy {
                handle: HANDLES.dashboard
            }
        )
    );
    vr.full = false;
    vr.tick(&mut board, state, needed).unwrap();
    assert_eq!(
        vr.last(),
        &(
            1,
            OverlayCommand::Destroy {
                handle: HANDLES.dashboard
            }
        )
    );
    vr.tick(&mut board, state, needed).unwrap();
    assert_eq!(vr.attempts.len(), 4);
    assert_eq!(board.press(state, mouse()), None);
    vr.tick(&mut board, connected(2), needed).unwrap();
    assert!(matches!(
        vr.last(),
        (2, OverlayCommand::CreateDashboard { .. })
    ));
}

#[test]
fn reports_an_unsaved_result_and_the_previous_calibration_when_present() {
    let save_failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    let heading = "結果を保存できませんでした";
    assert_eq!(
        pixels::status_text(save_failed),
        (heading, "空き容量を確かめて、もう一度保存してください")
    );
    assert_eq!(
        pixels::status_text(CalibrationView {
            has_calibration: true,
            ..save_failed
        }),
        (
            heading,
            "前の結果を使っています。空き容量を確かめて、もう一度保存してください"
        )
    );
}

#[test]
fn collecting_shows_the_current_figure_eight_instruction() {
    for (hint, instruction) in [
        (None, "ゆっくり八の字を描いてください"),
        (
            Some(CalibrationHint::Small),
            "もっと大きく八の字を描いてください",
        ),
        (
            Some(CalibrationHint::Apart),
            "トラッカーとコントローラーを重ねたまま動かしてください",
        ),
    ] {
        assert_eq!(
            pixels::status_text(collecting_view(20, 13, hint)),
            ("キャリブレーション中です", instruction)
        );
    }
    assert_eq!(
        pixels::status_text(view(CalibrationStatus::Saving)),
        ("キャリブレーション中です", "そのまま待ってください")
    );
}

#[test]
fn calibration_failures_show_the_designed_action() {
    for (reason, instruction) in [
        (
            CalibrationFailure::NoMotion,
            "ゆっくり八の字を描いてください",
        ),
        (
            CalibrationFailure::Small,
            "もっと大きく八の字を描いてください",
        ),
        (
            CalibrationFailure::Uncorrelated,
            "トラッカーとコントローラーを重ねたまま動かしてください",
        ),
        (
            CalibrationFailure::ScaleOutOfRange,
            "トラッカーとコントローラーを重ねたまま動かしてください",
        ),
        (
            CalibrationFailure::GripSlipped,
            "トラッカーとコントローラーがずれないように持ってください",
        ),
        (
            CalibrationFailure::AxisMismatch,
            "もう一度やり直してください",
        ),
        (
            CalibrationFailure::AxisConflict,
            "もう一度やり直して、また失敗したら、問題を報告してください",
        ),
        (
            CalibrationFailure::SpaceChanged,
            "プレイエリアを変えずに、もう一度やり直してください",
        ),
        (
            CalibrationFailure::SpaceUnavailable,
            "SteamVRを起動し直してください",
        ),
    ] {
        assert_eq!(
            pixels::status_text(view(CalibrationStatus::Failed(reason))),
            ("キャリブレーションできませんでした", instruction)
        );
    }
}

#[test]
fn rasterizes_opaque_rgba_when_a_local_japanese_font_is_available() {
    use std::{fs, path::Path};

    assert!(pixels::font_in(Path::new("this-directory-does-not-contain-windows-fonts")).is_none());
    let font = pixels::system_font().or_else(|| {
        let bytes = fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc").ok()?;
        pixels::load_font(&bytes, "Noto Sans CJK JP")
    });
    let Some(font) = font else {
        eprintln!("skipped raster test because no local Japanese font is available");
        return;
    };
    let initial = pixels::board(&font, view(CalibrationStatus::Needed));
    let collecting = pixels::board(&font, collecting_view(20, 20, None));
    assert!(
        collecting != pixels::board(&font, collecting_view(21, 20, None)),
        "the percentage updates while the phase is unchanged"
    );
    assert!(
        collecting != pixels::board(&font, collecting_view(20, 19, None)),
        "the countdown updates while the phase is unchanged"
    );
    let thumbnail = pixels::thumbnail(&font);
    assert_eq!(initial.len(), (pixels::WIDTH * pixels::HEIGHT * 4) as usize);
    assert_eq!(collecting.len(), initial.len());
    assert_eq!(
        thumbnail.len(),
        (pixels::THUMBNAIL * pixels::THUMBNAIL * 4) as usize
    );
    assert_ne!(initial, collecting);
    let save_failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    let first_save = pixels::board(&font, save_failed);
    let previous = pixels::board(
        &font,
        CalibrationView {
            has_calibration: true,
            ..save_failed
        },
    );
    assert_ne!(first_save, previous);
    let completed = pixels::board(
        &font,
        CalibrationView {
            status: CalibrationStatus::Completed {
                position_rms_m: 0.01,
                sample_count: 100,
            },
            has_calibration: true,
            ..save_failed
        },
    );
    assert_ne!(completed, previous);
    assert!(
        initial
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255)
    );
    assert!(
        thumbnail
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[..3] == [244, 248, 252])
    );
}
