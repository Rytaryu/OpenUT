use crate::language::Language;
use std::sync::mpsc::{SyncSender, sync_channel};

use crate::calib_flow::{CalibrationFailure, CalibrationHint};

use super::*;

mod calibration_poll;

const HANDLES: OverlayHandles = OverlayHandles {
    dashboard: 41,
    thumbnail: 42,
};

fn connected(epoch: u64) -> ClientState {
    ClientState {
        connected: true,
        connection_epoch: epoch,
        fingerprint: None,
        ..ClientState::default()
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
    // OpenVR reports bottom-left coordinates, while the rendered button starts at y=584.
    MouseEvent {
        handle: HANDLES.dashboard,
        kind: MouseEventKind::ButtonDown,
        button: LEFT_BUTTON,
        x: 90.0,
        y: pixels::HEIGHT as f32 - 610.0,
    }
}

#[derive(Default)]
struct MockOverlay {
    attempts: Vec<(u64, OverlayCommand)>,
    reply: Option<SyncSender<OverlayResult>>,
    full: bool,
    now: Duration,
    frames: Vec<(Duration, CalibrationView, u64, u64, bool)>,
}

impl MockOverlay {
    fn tick(
        &mut self,
        board: &mut BoardOverlay,
        state: ClientState,
        view: CalibrationView,
    ) -> Result<(), BoardError> {
        self.tick_at(
            board,
            self.now + Duration::from_millis(100),
            true,
            state,
            view,
        )
    }

    fn tick_at(
        &mut self,
        board: &mut BoardOverlay,
        now: Duration,
        visible: bool,
        state: ClientState,
        view: CalibrationView,
    ) -> Result<(), BoardError> {
        self.now = now;
        board.update_at(
            now,
            visible,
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
            |view, _pre_retry, frame, interval, hovered| {
                if let Some(view) = view {
                    self.frames.push((now, view, frame, interval, hovered[0]));
                    vec![2]
                } else {
                    vec![1]
                }
            },
        )
    }

    fn respond(&mut self, result: OverlayResult) {
        let result = if result == Ok(None)
            && matches!(self.last().1, OverlayCommand::SetTextureImage { .. })
        {
            Ok(Some(CreatedOverlay::ImageUploaded {
                path: ImagePath::Texture,
                elapsed: Duration::from_millis(5),
            }))
        } else {
            result
        };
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
    assert_eq!(board.press(state, mouse(), Some(128.0)), None);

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
    assert_eq!(
        board.press(state, mouse(), Some(128.0)),
        Some(BoardAction::Start)
    );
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
        assert_eq!(board.press(state, other, Some(128.0)), None);
    }
    assert_eq!(board.press(connected(4), mouse(), Some(128.0)), None);

    let collecting = collecting_view(25, 12, None);
    vr.tick(&mut board, state, collecting).unwrap();
    assert!(matches!(
        vr.last().1,
        OverlayCommand::SetTextureImage { handle: 41, .. }
    ));
    vr.respond(Ok(None));
    vr.tick(&mut board, state, collecting).unwrap();
    assert_eq!(
        board.press(
            state,
            MouseEvent {
                x: 1150.0,
                ..mouse()
            },
            Some(128.0)
        ),
        Some(BoardAction::Cancel)
    );
    assert_eq!(vr.attempts.len(), 6, "unchanged view does not upload again");

    let saving = view(CalibrationStatus::Saving);
    vr.tick(&mut board, state, saving).unwrap();
    vr.respond(Ok(None));
    vr.tick(&mut board, state, saving).unwrap();
    assert_eq!(board.press(state, mouse(), Some(128.0)), None);
    assert_eq!(vr.attempts.len(), 7);
}

#[test]
fn start_method_changes_keep_the_pending_view_valid_and_the_laser_action_available() {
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
    assert!(
        vr.reply.is_some(),
        "the previous hint upload is still pending"
    );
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
    // The completed ByButton image is also the current LaserOnly image now.
    // No replacement upload is needed merely because the shortcut became unavailable.
    assert_eq!(board.shown, Some(pending));
    assert!(pixels::same_content(Language::Ja, pending, laser));
    assert!(board.uploads_settled(laser));
    assert_eq!(
        board.press(state, mouse(), Some(128.0)),
        Some(BoardAction::Start)
    );
}

#[test]
fn every_start_method_keeps_the_visible_dashboard_start_action() {
    use crate::calib_flow::CalibrationStart;
    for status in [
        CalibrationStatus::Needed,
        CalibrationStatus::NeedsRecalibration,
        CalibrationStatus::Failed(CalibrationFailure::Small),
        CalibrationStatus::Failed(CalibrationFailure::NoMotion),
    ] {
        for start in [
            None,
            Some(CalibrationStart::LaserOnly),
            Some(CalibrationStart::ByButton),
        ] {
            let mut board = BoardOverlay::default();
            let mut vr = MockOverlay::default();
            let state = connected(1);
            let current = CalibrationView {
                start,
                ..view(status)
            };
            vr.show(&mut board, state, current);
            assert_eq!(
                board.press(state, mouse(), Some(128.0)),
                Some(BoardAction::Start),
                "{status:?} / {start:?}"
            );
        }
    }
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
    assert!(!pixels::same_content(Language::Ja, previous, current));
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
    assert_eq!(
        board.press(
            state,
            MouseEvent {
                x: 1150.0,
                ..mouse()
            },
            Some(128.0)
        ),
        Some(BoardAction::RetrySave)
    );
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
    assert_eq!(board.press(connected(2), mouse(), Some(128.0)), None);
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
    assert_eq!(board.press(state, mouse(), Some(128.0)), None);
    vr.tick(&mut board, connected(2), needed).unwrap();
    assert!(matches!(
        vr.last(),
        (2, OverlayCommand::CreateDashboard { .. })
    ));
}

#[test]
fn rasterizes_an_opaque_dashboard_when_a_local_japanese_font_is_available() {
    use std::{fs, path::Path};
    assert_eq!(WIDTH_M, 2.5);
    assert!(pixels::font_in(Path::new("this-directory-does-not-contain-windows-fonts")).is_none());
    let font = pixels::system_font().or_else(|| {
        let bytes = fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc").ok()?;
        pixels::load_font(&bytes, "Noto Sans CJK JP")
    });
    let Some(font) = font else {
        return;
    };
    let initial = pixels::board(
        Language::Ja,
        &font,
        view(CalibrationStatus::Needed),
        0,
        100,
        false,
    );
    assert_eq!(initial.len(), 1280 * 720 * 4);
    assert!(
        initial
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255)
    );
    assert_eq!(pixels::thumbnail().len(), 128 * 128 * 4);

    use crate::calib_flow::CalibrationStart;
    for status in [
        CalibrationStatus::Needed,
        CalibrationStatus::NeedsRecalibration,
        CalibrationStatus::Failed(CalibrationFailure::Small),
        CalibrationStatus::Failed(CalibrationFailure::NoMotion),
    ] {
        let mut current = view(status);
        // Keep the roster equally available even while the start policy is unknown.
        current.devices.controllers[0].id = Some(17);
        let expected = pixels::board(Language::Ja, &font, current, 0, 100, false);
        for start in [None, Some(CalibrationStart::ByButton)] {
            current.start = start;
            assert_eq!(
                pixels::board(Language::Ja, &font, current, 0, 100, false),
                expected,
                "the rendered instructions and filled button must match: {status:?} / {start:?}"
            );
        }
    }
}

fn ready_board() -> BoardOverlay {
    BoardOverlay {
        epoch: Some(1),
        handles: Some(HANDLES),
        stage: Stage::Ready,
        ..BoardOverlay::default()
    }
}

fn moving_view() -> CalibrationView {
    let mut current = view(CalibrationStatus::Needed);
    current.devices.controllers[0].moving = true;
    current.devices.controllers[0].state =
        crate::calib_flow::devices::CalibrationDeviceState::Tracking;
    current.devices.controllers[0].id = Some(3);
    current
}

fn upload_cycle(vr: &mut MockOverlay, board: &mut BoardOverlay, current: CalibrationView, ms: u64) {
    upload_cycle_with_path(vr, board, current, ms, ImagePath::Texture);
}

fn upload_cycle_with_path(
    vr: &mut MockOverlay,
    board: &mut BoardOverlay,
    current: CalibrationView,
    ms: u64,
    path: ImagePath,
) {
    let at = vr.now + board.pacing.rate.minimum_interval();
    vr.tick_at(board, at, true, connected(1), current).unwrap();
    assert!(vr.reply.is_some(), "the frame is due");
    vr.respond(Ok(Some(CreatedOverlay::ImageUploaded {
        path,
        elapsed: Duration::from_millis(ms),
    })));
    vr.tick_at(
        board,
        at + Duration::from_millis(ms),
        true,
        connected(1),
        current,
    )
    .unwrap();
}

#[test]
fn moving_icons_draw_at_ten_hz_with_one_upload_in_flight_and_ordered_frames() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    for ms in (0..1000).step_by(5) {
        vr.tick_at(
            &mut board,
            Duration::from_millis(ms),
            true,
            connected(1),
            current,
        )
        .unwrap();
        if vr.reply.is_some() {
            vr.respond(Ok(Some(CreatedOverlay::ImageUploaded {
                path: ImagePath::Texture,
                elapsed: Duration::from_millis(5),
            })));
        }
    }
    assert_eq!(vr.frames.len(), 10);
    for (index, &(at, _, frame, interval, _)) in vr.frames.iter().enumerate() {
        assert_eq!(at, Duration::from_millis(index as u64 * 100));
        assert_eq!(frame, index as u64);
        assert_eq!(interval, 100);
    }
    assert_eq!(board.pacing.rate, RefreshRate::Ten);
}

#[test]
fn slow_uploads_degrade_only_after_ten_new_measurements_and_never_upgrade() {
    for reduced_ms in [5, 20] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        let current = moving_view();
        for _ in 0..9 {
            upload_cycle(&mut vr, &mut board, current, 20);
            assert_eq!(board.pacing.rate, RefreshRate::Ten);
        }
        upload_cycle(&mut vr, &mut board, current, 20);
        assert_eq!(board.pacing.rate, RefreshRate::Five);
        assert!(board.pacing.upload_samples.is_empty());
        for _ in 0..9 {
            upload_cycle(&mut vr, &mut board, current, reduced_ms);
            assert_eq!(board.pacing.rate, RefreshRate::Five);
        }
        upload_cycle(&mut vr, &mut board, current, reduced_ms);
        if reduced_ms == 5 {
            assert_eq!(board.pacing.rate, RefreshRate::Five);
        } else {
            assert_eq!(board.pacing.rate, RefreshRate::Still);
            // The static mode paints its new fixed tilt once, then only value changes.
            vr.tick_at(
                &mut board,
                vr.now + Duration::from_millis(200),
                true,
                connected(1),
                current,
            )
            .unwrap();
            vr.respond(Ok(None));
            vr.tick_at(
                &mut board,
                vr.now + Duration::from_millis(5),
                true,
                connected(1),
                current,
            )
            .unwrap();
            let before = vr.frames.len();
            vr.tick_at(
                &mut board,
                vr.now + Duration::from_secs(1),
                true,
                connected(1),
                current,
            )
            .unwrap();
            assert_eq!(vr.frames.len(), before);
            for progress in 0..10 {
                let mut changed = collecting_view(progress, 20, None);
                changed.devices = current.devices;
                upload_cycle(&mut vr, &mut board, changed, 5);
                assert_eq!(board.pacing.rate, RefreshRate::Still);
            }
        }
        vr.tick_at(
            &mut board,
            vr.now + Duration::from_secs(1),
            true,
            connected(2),
            current,
        )
        .unwrap();
        assert_eq!(board.pacing.rate, RefreshRate::Ten);
    }
}

#[test]
fn fifteen_milliseconds_is_not_over_the_degradation_threshold() {
    let mut schedule = RedrawSchedule::default();
    for _ in 0..10 {
        assert_eq!(schedule.uploaded(Duration::from_millis(15)), None);
    }
    assert_eq!(schedule.rate, RefreshRate::Ten);
    for _ in 0..6 {
        schedule.uploaded(Duration::from_millis(16));
    }
    assert_eq!(schedule.rate, RefreshRate::Five);
}

#[test]
fn a_late_reply_skips_elapsed_timer_frames_without_moving_the_clock_origin() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), current)
        .unwrap();
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(350),
        true,
        connected(1),
        current,
    )
    .unwrap();
    assert_eq!(vr.frames.last().unwrap().2, 3);
    assert_eq!(board.pacing.next_frame, Some(Duration::from_millis(400)));
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(399),
        true,
        connected(1),
        current,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), 2);
    vr.tick_at(
        &mut board,
        Duration::from_millis(400),
        true,
        connected(1),
        current,
    )
    .unwrap();
    assert_eq!(vr.frames.last().unwrap().2, 4);
    assert_eq!(board.pacing.next_frame, Some(Duration::from_millis(500)));
}

#[test]
fn a_saving_image_acknowledged_after_eight_tenths_uses_its_receive_time() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let saving = view(CalibrationStatus::Saving);
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), saving)
        .unwrap();
    vr.tick_at(
        &mut board,
        Duration::from_millis(799),
        true,
        connected(1),
        saving,
    )
    .unwrap();
    assert_eq!(board.take_saving_shown(Duration::from_millis(799)), None);
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(800),
        true,
        connected(1),
        saving,
    )
    .unwrap();
    assert_eq!(
        board.take_saving_shown(Duration::from_millis(800)),
        Some(Duration::from_millis(800))
    );
    assert_eq!(board.take_saving_shown(Duration::from_millis(801)), None);
}

#[test]
fn a_hidden_overlay_draws_nothing_and_reopens_on_the_current_view() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), current)
        .unwrap();
    let count = vr.frames.len();
    let finished = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    for (ms, current) in [
        (100, collecting_view(99, 0, None)),
        (200, view(CalibrationStatus::Saving)),
        (300, finished),
    ] {
        vr.tick_at(
            &mut board,
            Duration::from_millis(ms),
            false,
            connected(1),
            current,
        )
        .unwrap();
    }
    assert_eq!(vr.frames.len(), count);
    assert!(board.required.is_empty());
    assert_eq!(board.pacing.next_frame, None);
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_secs(3),
        false,
        connected(1),
        finished,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), count);
    assert!(board.uploads_settled(finished));
    vr.tick_at(
        &mut board,
        Duration::from_secs(4),
        true,
        connected(1),
        finished,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), count + 1);
    assert_eq!(vr.frames.last().unwrap().1, finished);
    assert_eq!(vr.frames.last().unwrap().2, 0);
}

#[test]
fn pending_uploads_skip_frames_and_stopping_motion_paints_zero_once() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), current)
        .unwrap();
    for ms in [100, 200, 300, 400] {
        vr.tick_at(
            &mut board,
            Duration::from_millis(ms),
            true,
            connected(1),
            current,
        )
        .unwrap();
    }
    assert_eq!(
        vr.frames.len(),
        1,
        "the first upload still owns the only slot"
    );
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(500),
        true,
        connected(1),
        current,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), 2);
    assert_eq!(vr.frames[1].2, 5, "missed timer instants are skipped");
    vr.respond(Ok(None));
    let mut stopped = current;
    stopped.devices.controllers[0].moving = false;
    vr.tick_at(
        &mut board,
        Duration::from_millis(550),
        true,
        connected(1),
        stopped,
    )
    .unwrap();
    assert_eq!(
        vr.frames.len(),
        2,
        "the rate cap also applies to the final neutral frame"
    );
    vr.tick_at(
        &mut board,
        Duration::from_millis(600),
        true,
        connected(1),
        stopped,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), 3);
    assert_eq!(vr.frames[2].2, 0);
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_secs(2),
        true,
        connected(1),
        stopped,
    )
    .unwrap();
    assert_eq!(vr.frames.len(), 3);
    assert_eq!(board.pacing.next_frame, None);
    vr.tick_at(
        &mut board,
        Duration::from_secs(3),
        true,
        connected(1),
        current,
    )
    .unwrap();
    assert_eq!(vr.frames[3].2, 0);
}

#[test]
fn hover_and_button_actions_use_the_actual_label_width_and_only_primary_down_acts() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = view(CalibrationStatus::Needed);
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), current)
        .unwrap();
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(5),
        true,
        connected(1),
        current,
    )
    .unwrap();
    let rectangle = layout::button_rect(200.0);
    for (x, y, inside) in [
        (rectangle.x, rectangle.y, true),
        (
            rectangle.x + rectangle.width,
            rectangle.y + rectangle.height,
            true,
        ),
        (rectangle.x - 1.0, rectangle.y, false),
        (rectangle.x + rectangle.width + 1.0, rectangle.y, false),
        (rectangle.x, rectangle.y - 1.0, false),
        (rectangle.x, rectangle.y + rectangle.height + 1.0, false),
    ] {
        let event = MouseEvent {
            x,
            y: pixels::HEIGHT as f32 - y,
            ..mouse()
        };
        assert_eq!(
            board.press(connected(1), event, Some(200.0)).is_some(),
            inside
        );
    }
    assert_eq!(
        board.press(
            connected(1),
            MouseEvent {
                kind: MouseEventKind::Move,
                ..mouse()
            },
            Some(200.0)
        ),
        None
    );
    assert!(board.hovered[0]);
    assert_eq!(
        board.press(
            connected(1),
            MouseEvent {
                kind: MouseEventKind::ButtonUp,
                ..mouse()
            },
            Some(200.0)
        ),
        None
    );
    assert_eq!(
        board.press(
            connected(1),
            MouseEvent {
                kind: MouseEventKind::Leave,
                ..mouse()
            },
            Some(200.0)
        ),
        None
    );
    assert!(!board.hovered[0]);
}

#[test]
fn diagnostics_are_finite_bounded_and_include_the_last_acknowledged_upload() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let terminal = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    vr.tick_at(&mut board, Duration::ZERO, true, connected(1), terminal)
        .unwrap();
    assert_eq!(board.diagnostics.uploads.count, 0);
    vr.respond(Ok(Some(CreatedOverlay::ImageUploaded {
        path: ImagePath::Texture,
        elapsed: Duration::from_millis(7),
    })));
    vr.tick_at(
        &mut board,
        Duration::from_millis(8),
        true,
        connected(1),
        terminal,
    )
    .unwrap();
    let diagnostics = board.diagnostics.take();
    assert_eq!(diagnostics.draws, 1);
    assert_eq!(diagnostics.uploads, 1);
    assert_eq!(diagnostics.texture_uploads, 1);
    assert_eq!(diagnostics.raw_uploads, 0);
    assert_eq!(diagnostics.upload_median_ms, 7.0);
    assert_eq!(diagnostics.upload_max_ms, 7.0);
    assert!(
        [
            diagnostics.upload_median_ms,
            diagnostics.upload_max_ms,
            diagnostics.draw_median_ms,
            diagnostics.draw_max_ms,
        ]
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
    );
    assert_eq!(board.diagnostics.take(), DashboardDiagnostics::default());
    let mut samples = Samples::default();
    for ms in 0..10_000 {
        samples.record(Duration::from_millis(ms));
    }
    assert_eq!(samples.count, 10_000);
    assert_eq!(samples.values.len(), MAX_DIAGNOSTIC_SAMPLES);
    assert_eq!(samples.max, Duration::from_millis(9_999));
}

#[test]
fn performance_log_contains_only_counts_and_milliseconds() {
    let statistics = DashboardDiagnostics {
        draws: 100,
        uploads: 99,
        texture_uploads: 70,
        raw_uploads: 29,
        upload_median_ms: 5.0,
        upload_max_ms: 7.0,
        draw_median_ms: 3.0,
        draw_max_ms: 4.0,
        lowered: false,
    };
    assert_eq!(
        statistics_text(&statistics),
        "calibration dashboard draws=100 uploads=99 texture_uploads=70 raw_uploads=29 upload_median_ms=5.000 upload_max_ms=7.000 draw_median_ms=3.000 draw_max_ms=4.000"
    );
}

#[test]
fn resetting_diagnostics_rejects_an_old_hover_upload_for_start_and_save_retry() {
    for (previous, next) in [
        (
            view(CalibrationStatus::Failed(CalibrationFailure::Small)),
            collecting_view(0, 20, None),
        ),
        (
            view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
            view(CalibrationStatus::Saving),
        ),
    ] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        vr.tick_at(&mut board, Duration::ZERO, true, connected(1), previous)
            .unwrap();
        vr.respond(Ok(None));
        vr.tick_at(
            &mut board,
            Duration::from_millis(5),
            true,
            connected(1),
            previous,
        )
        .unwrap();
        board.press(
            connected(1),
            MouseEvent {
                kind: MouseEventKind::Move,
                x: if matches!(
                    previous.status,
                    CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
                ) {
                    1150.0
                } else {
                    90.0
                },
                ..mouse()
            },
            Some(200.0),
        );
        vr.tick_at(
            &mut board,
            Duration::from_millis(100),
            true,
            connected(1),
            previous,
        )
        .unwrap();
        assert!(vr.reply.is_some());
        let before_reset = board.take_diagnostics();
        assert_eq!(before_reset.draws, 2);
        assert_eq!(before_reset.uploads, 1);
        assert_eq!(before_reset.texture_uploads, 1);
        assert_eq!(before_reset.raw_uploads, 0);
        vr.respond(Ok(Some(CreatedOverlay::ImageUploaded {
            path: ImagePath::Raw,
            elapsed: Duration::from_millis(7),
        })));
        vr.tick_at(
            &mut board,
            Duration::from_millis(105),
            true,
            connected(1),
            next,
        )
        .unwrap();
        assert_eq!(board.diagnostics.draws.count, 0);
        assert_eq!(board.diagnostics.uploads.count, 0);
        assert_eq!(board.diagnostics.texture_uploads, 0);
        assert_eq!(board.diagnostics.raw_uploads, 0);
        assert_eq!(board.shown, Some(previous));
        assert_eq!(
            board.log_window.uploads.count, 2,
            "the connection performance sample is still useful"
        );
        assert_eq!(board.log_window.texture_uploads, 1);
        assert_eq!(board.log_window.raw_uploads, 1);
        vr.tick_at(
            &mut board,
            Duration::from_millis(200),
            true,
            connected(1),
            next,
        )
        .unwrap();
        vr.respond(Ok(None));
        vr.tick_at(
            &mut board,
            Duration::from_millis(205),
            true,
            connected(1),
            next,
        )
        .unwrap();
        assert_eq!(board.diagnostics.draws.count, 1);
        assert_eq!(board.diagnostics.uploads.count, 1);
        assert_eq!(board.diagnostics.texture_uploads, 1);
        assert_eq!(board.diagnostics.raw_uploads, 0);
    }
}

#[test]
fn mixed_image_paths_are_counted_in_the_attempt_and_connection_log_then_reset() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    for path in [ImagePath::Texture, ImagePath::Raw, ImagePath::Raw] {
        upload_cycle_with_path(&mut vr, &mut board, current, 5, path);
    }
    let attempt = board.take_diagnostics();
    assert_eq!(attempt.uploads, 3);
    assert_eq!(attempt.texture_uploads, 1);
    assert_eq!(attempt.raw_uploads, 2);
    assert_eq!(board.take_diagnostics(), DashboardDiagnostics::default());

    let window = board.log_window.take();
    assert_eq!(window.uploads, 3);
    assert_eq!(window.texture_uploads, 1);
    assert_eq!(window.raw_uploads, 2);
    assert!(statistics_text(&window).contains("uploads=3 texture_uploads=1 raw_uploads=2"));
    assert_eq!(board.log_window.take(), DashboardDiagnostics::default());

    upload_cycle_with_path(&mut vr, &mut board, current, 6, ImagePath::Raw);
    let next = board.take_diagnostics();
    assert_eq!(next.uploads, 1);
    assert_eq!(next.texture_uploads, 0);
    assert_eq!(next.raw_uploads, 1);
    assert_eq!(board.log_window.raw_uploads, 1);
}

#[test]
fn a_failed_image_reply_does_not_count_as_either_successful_path() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let current = moving_view();
    vr.tick(&mut board, connected(1), current).unwrap();
    vr.respond(Err("synthetic image upload failure".into()));
    assert!(vr.tick(&mut board, connected(1), current).is_err());
    let attempt = board.take_diagnostics();
    assert_eq!(attempt.uploads, 0);
    assert_eq!(attempt.texture_uploads, 0);
    assert_eq!(attempt.raw_uploads, 0);
    assert_eq!(board.log_window.uploads.count, 0);
    assert_eq!(board.log_window.texture_uploads, 0);
    assert_eq!(board.log_window.raw_uploads, 0);
}

fn press_at_ms(board: &mut BoardOverlay, ms: u64, x: f32) -> Option<BoardAction> {
    board.press_at(
        Duration::from_millis(ms),
        connected(1),
        MouseEvent { x, ..mouse() },
        [Some(417.0), Some(128.0)],
    )
}

fn show_at_ms(vr: &mut MockOverlay, board: &mut BoardOverlay, current: CalibrationView, ms: u64) {
    vr.tick_at(
        board,
        Duration::from_millis(ms),
        true,
        connected(1),
        current,
    )
    .unwrap();
    vr.respond(Ok(None));
    vr.tick_at(
        board,
        Duration::from_millis(ms + 5),
        true,
        connected(1),
        current,
    )
    .unwrap();
}

#[test]
fn finish_then_retry_requires_distinct_buttons_and_an_acknowledged_retry_screen() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let completed = view(CalibrationStatus::Completed {
        position_rms_m: 0.01,
        sample_count: 100,
    });
    show_at_ms(&mut vr, &mut board, completed, 0);
    assert_eq!(press_at_ms(&mut board, 5, 90.0), None);
    assert_eq!(
        press_at_ms(&mut board, 5, 1150.0),
        Some(BoardAction::Finish)
    );
    let calibrated = view(CalibrationStatus::Calibrated);
    show_at_ms(&mut vr, &mut board, calibrated, 100);
    assert_eq!(press_at_ms(&mut board, 105, 1150.0), None);
    assert!(board.pre_retry);
    assert!(
        !board.shown_pre_retry,
        "local selection waits for its image ACK"
    );
    assert_eq!(
        press_at_ms(&mut board, 105, 90.0),
        None,
        "no Start before ACK"
    );
    show_at_ms(&mut vr, &mut board, calibrated, 200);
    assert!(board.shown_pre_retry);
    assert_eq!(press_at_ms(&mut board, 205, 1150.0), None);
    assert!(!board.pre_retry, "Back acts immediately after ACK");
    assert_eq!(
        press_at_ms(&mut board, 205, 90.0),
        None,
        "old Start stays inert after Back"
    );
    show_at_ms(&mut vr, &mut board, calibrated, 300);
    assert_eq!(press_at_ms(&mut board, 305, 1150.0), None);
    show_at_ms(&mut vr, &mut board, calibrated, 400);
    assert_eq!(press_at_ms(&mut board, 405, 90.0), Some(BoardAction::Start));
    vr.tick_at(
        &mut board,
        Duration::from_millis(500),
        true,
        connected(1),
        collecting_view(0, 20, None),
    )
    .unwrap();
    assert!(!board.pre_retry);
}

#[test]
fn only_the_acknowledged_image_defines_buttons_and_new_buttons_act_immediately() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let needed = view(CalibrationStatus::Needed);
    show_at_ms(&mut vr, &mut board, needed, 0);
    assert_eq!(press_at_ms(&mut board, 5, 90.0), Some(BoardAction::Start));
    let collecting = collecting_view(0, 20, None);
    vr.tick_at(
        &mut board,
        Duration::from_millis(100),
        true,
        connected(1),
        collecting,
    )
    .unwrap();
    assert_eq!(
        press_at_ms(&mut board, 100, 90.0),
        Some(BoardAction::Start),
        "old image still defines the action"
    );
    assert_eq!(press_at_ms(&mut board, 100, 1150.0), None);
    vr.respond(Ok(None));
    vr.tick_at(
        &mut board,
        Duration::from_millis(105),
        true,
        connected(1),
        collecting,
    )
    .unwrap();
    assert_eq!(press_at_ms(&mut board, 105, 90.0), None);
    assert_eq!(
        press_at_ms(&mut board, 105, 1150.0),
        Some(BoardAction::Cancel)
    );
}

#[test]
fn roster_hover_guidance_and_reopening_allow_immediate_buttons_without_a_time_guard() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    for (ms, current) in [
        (0, view(CalibrationStatus::Needed)),
        (
            100,
            view(CalibrationStatus::Failed(CalibrationFailure::Small)),
        ),
        (200, view(CalibrationStatus::NeedsRecalibration)),
    ] {
        show_at_ms(&mut vr, &mut board, current, ms);
        assert_eq!(
            press_at_ms(&mut board, ms + 5, 90.0),
            Some(BoardAction::Start)
        );
    }
    let mut recal = view(CalibrationStatus::NeedsRecalibration);
    recal.devices.controllers[0].moving = true;
    show_at_ms(&mut vr, &mut board, recal, 300);
    assert_eq!(press_at_ms(&mut board, 305, 90.0), Some(BoardAction::Start));
    vr.tick_at(
        &mut board,
        Duration::from_millis(400),
        false,
        connected(1),
        recal,
    )
    .unwrap();
    assert_eq!(press_at_ms(&mut board, 400, 90.0), None);
    vr.tick_at(
        &mut board,
        Duration::from_millis(401),
        true,
        connected(1),
        recal,
    )
    .unwrap();
    assert_eq!(press_at_ms(&mut board, 401, 90.0), Some(BoardAction::Start));
}

#[test]
fn retry_selection_is_cleared_by_hiding_flow_change_connection_generation_and_recreation() {
    for reset in 0..4 {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        let calibrated = view(CalibrationStatus::Calibrated);
        show_at_ms(&mut vr, &mut board, calibrated, 0);
        press_at_ms(&mut board, 505, 1150.0);
        assert!(board.pre_retry);
        show_at_ms(&mut vr, &mut board, calibrated, 600);
        match reset {
            0 => vr
                .tick_at(
                    &mut board,
                    Duration::from_millis(700),
                    false,
                    connected(1),
                    calibrated,
                )
                .unwrap(),
            1 => vr
                .tick_at(
                    &mut board,
                    Duration::from_millis(700),
                    true,
                    connected(1),
                    view(CalibrationStatus::NeedsRecalibration),
                )
                .unwrap(),
            2 => vr
                .tick_at(
                    &mut board,
                    Duration::from_millis(700),
                    true,
                    connected(2),
                    calibrated,
                )
                .unwrap(),
            3 => {
                board.stage = Stage::Create;
                vr.tick_at(
                    &mut board,
                    Duration::from_millis(700),
                    true,
                    connected(1),
                    calibrated,
                )
                .unwrap();
                vr.respond(Ok(Some(CreatedOverlay::Dashboard(HANDLES))));
                vr.tick_at(
                    &mut board,
                    Duration::from_millis(705),
                    true,
                    connected(1),
                    calibrated,
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(!board.pre_retry, "reset {reset}");
    }
}

#[test]
fn late_retry_image_ack_cannot_restore_a_cancelled_retry_selection() {
    for hidden in [false, true] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        let calibrated = view(CalibrationStatus::Calibrated);
        show_at_ms(&mut vr, &mut board, calibrated, 0);
        press_at_ms(&mut board, 505, 1150.0);
        vr.tick_at(
            &mut board,
            Duration::from_millis(600),
            true,
            connected(1),
            calibrated,
        )
        .unwrap();
        let current = if hidden {
            calibrated
        } else {
            view(CalibrationStatus::NeedsRecalibration)
        };
        vr.tick_at(
            &mut board,
            Duration::from_millis(700),
            !hidden,
            connected(1),
            current,
        )
        .unwrap();
        assert!(!board.pre_retry);
        vr.respond(Ok(None));
        vr.tick_at(
            &mut board,
            Duration::from_millis(800),
            !hidden,
            connected(1),
            current,
        )
        .unwrap();
        assert!(!board.pre_retry);
        assert!(
            board.shown_pre_retry,
            "the late ACK identifies the old image, not a new selection"
        );
        if hidden {
            vr.tick_at(
                &mut board,
                Duration::from_millis(900),
                true,
                connected(1),
                current,
            )
            .unwrap();
        }
        assert_eq!(
            press_at_ms(&mut board, 2000, 90.0),
            None,
            "no stale Start after reset, regardless of elapsed time"
        );
    }
}

#[test]
fn save_retry_acts_at_the_image_ack_boundary_and_only_on_the_right() {
    let mut board = ready_board();
    let mut vr = MockOverlay::default();
    let failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    show_at_ms(&mut vr, &mut board, failed, 0);
    assert_eq!(press_at_ms(&mut board, 5, 90.0), None);
    assert_eq!(
        press_at_ms(&mut board, 5, 1150.0),
        Some(BoardAction::RetrySave)
    );
}

#[test]
fn left_controls_only_start_and_all_other_controls_keep_the_approved_right_geometry() {
    // Representative 32 px label widths keep geometry coverage independent of installed fonts.
    let label_width = |button: model::Button| match button.action {
        model::ButtonAction::Start => 417.0,
        model::ButtonAction::Cancel => 96.0,
        model::ButtonAction::Finish | model::ButtonAction::Back => 64.0,
        model::ButtonAction::Retry => 128.0,
        model::ButtonAction::RetrySave => 257.0,
    };
    let needed = view(CalibrationStatus::Needed);
    let start = layout::control_rect(417.0, true, false);
    for (current, retry) in [
        (needed, false),
        (view(CalibrationStatus::NeedsRecalibration), false),
        (
            view(CalibrationStatus::Failed(CalibrationFailure::Small)),
            false,
        ),
        (collecting_view(35, 15, None), false),
        (view(CalibrationStatus::Saving), false),
        (
            view(CalibrationStatus::Completed {
                position_rms_m: 0.01,
                sample_count: 100,
            }),
            false,
        ),
        (
            view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
            false,
        ),
        (view(CalibrationStatus::Calibrated), false),
        (view(CalibrationStatus::Calibrated), true),
    ] {
        let screen = model::screen_for(Language::Ja, current, retry);
        if let Some(button) = screen.button {
            assert_eq!(button.action, model::ButtonAction::Start);
            assert_eq!(
                layout::control_rect(label_width(button), button.filled, false),
                start
            );
        }
        if let Some(button) = screen.side {
            assert_ne!(button.action, model::ButtonAction::Start);
            let rect = layout::control_rect(label_width(button), button.filled, true);
            assert_eq!(rect.x + rect.width, 1216.0);
            assert_eq!(rect.y + rect.height, 664.0);
            assert_eq!(rect.height, 80.0);
            assert!(
                rect.x > start.x + start.width,
                "right control overlaps Start: {button:?}"
            );
            if button.filled {
                assert!(rect.width >= 240.0);
            }
        }
        if matches!(
            current.status,
            CalibrationStatus::Collecting { .. }
                | CalibrationStatus::Completed { .. }
                | CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        ) {
            assert!(screen.button.is_none());
            assert!(screen.side.is_some());
        }
    }
}

#[test]
fn repeated_presses_at_the_same_position_follow_the_designs_post_click_transition_table() {
    let calibrated = view(CalibrationStatus::Calibrated);
    let completed = view(CalibrationStatus::Completed {
        position_rms_m: 0.01,
        sample_count: 100,
    });
    // The final bool distinguishes safe Retry/Back navigation from an inert position.
    for (name, before, retry, x, first, after, second, final_retry) in [
        (
            "start-needed",
            view(CalibrationStatus::Needed),
            false,
            90.0,
            Some(BoardAction::Start),
            collecting_view(0, 20, None),
            None,
            false,
        ),
        (
            "start-recalibration",
            view(CalibrationStatus::NeedsRecalibration),
            false,
            90.0,
            Some(BoardAction::Start),
            collecting_view(0, 20, None),
            None,
            false,
        ),
        (
            "start-failed",
            view(CalibrationStatus::Failed(CalibrationFailure::Small)),
            false,
            90.0,
            Some(BoardAction::Start),
            collecting_view(0, 20, None),
            None,
            false,
        ),
        (
            "start-retry",
            calibrated,
            true,
            90.0,
            Some(BoardAction::Start),
            collecting_view(0, 20, None),
            None,
            false,
        ),
        (
            "cancel-without-previous",
            collecting_view(0, 20, None),
            false,
            1150.0,
            Some(BoardAction::Cancel),
            view(CalibrationStatus::Needed),
            None,
            false,
        ),
        (
            "cancel-with-previous",
            collecting_view(0, 20, None),
            false,
            1150.0,
            Some(BoardAction::Cancel),
            calibrated,
            None,
            true,
        ),
        (
            "finish",
            completed,
            false,
            1150.0,
            Some(BoardAction::Finish),
            calibrated,
            None,
            true,
        ),
        (
            "retry", calibrated, false, 1150.0, None, calibrated, None, false,
        ),
        (
            "back", calibrated, true, 1150.0, None, calibrated, None, true,
        ),
        (
            "save-retry",
            view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
            false,
            1150.0,
            Some(BoardAction::RetrySave),
            view(CalibrationStatus::Saving),
            None,
            false,
        ),
    ] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        board.pre_retry = retry;
        show_at_ms(&mut vr, &mut board, before, 0);
        assert_eq!(press_at_ms(&mut board, 5, x), first, "first: {name}");
        show_at_ms(&mut vr, &mut board, after, 100);
        assert_eq!(press_at_ms(&mut board, 105, x), second, "second: {name}");
        assert_eq!(board.pre_retry, final_retry, "navigation: {name}");
    }
    for after in [
        completed,
        view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
    ] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        show_at_ms(&mut vr, &mut board, after, 0);
        assert_ne!(press_at_ms(&mut board, 5, 1150.0), Some(BoardAction::Start));
    }
}

#[test]
fn changes_just_before_a_press_follow_the_designs_external_transition_table() {
    let recal = view(CalibrationStatus::NeedsRecalibration);
    let calibrated = view(CalibrationStatus::Calibrated);
    let completed = view(CalibrationStatus::Completed {
        position_rms_m: 0.01,
        sample_count: 100,
    });
    let save_failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    for (name, before, retry, x, after, expected) in [
        (
            "cancel-before-timeout",
            collecting_view(0, 20, None),
            false,
            1150.0,
            view(CalibrationStatus::Failed(CalibrationFailure::Small)),
            None,
        ),
        (
            "cancel-before-fit",
            collecting_view(99, 0, None),
            false,
            1150.0,
            view(CalibrationStatus::Saving),
            None,
        ),
        (
            "start-before-tracker-button",
            view(CalibrationStatus::Needed),
            false,
            90.0,
            collecting_view(0, 20, None),
            None,
        ),
        (
            "start-before-space-change",
            view(CalibrationStatus::Needed),
            false,
            90.0,
            recal,
            Some(BoardAction::Start),
        ),
        (
            "finish-before-space-change",
            completed,
            false,
            1150.0,
            recal,
            None,
        ),
        (
            "retry-before-space-change",
            calibrated,
            false,
            1150.0,
            recal,
            None,
        ),
        (
            "back-before-space-change",
            calibrated,
            true,
            1150.0,
            recal,
            None,
        ),
        (
            "save-retry-before-space-change-no-previous",
            save_failed,
            false,
            1150.0,
            view(CalibrationStatus::Needed),
            None,
        ),
        (
            "save-retry-before-space-change-with-previous",
            save_failed,
            false,
            1150.0,
            recal,
            None,
        ),
    ] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        board.pre_retry = retry;
        show_at_ms(&mut vr, &mut board, before, 0);
        show_at_ms(&mut vr, &mut board, after, 100);
        assert_eq!(press_at_ms(&mut board, 105, x), expected, "{name}");
    }
}

#[test]
fn moved_buttons_still_act_only_on_primary_button_down() {
    for (current, expected) in [
        (collecting_view(0, 20, None), BoardAction::Cancel),
        (
            view(CalibrationStatus::Completed {
                position_rms_m: 0.01,
                sample_count: 100,
            }),
            BoardAction::Finish,
        ),
        (
            view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed)),
            BoardAction::RetrySave,
        ),
    ] {
        let mut board = ready_board();
        let mut vr = MockOverlay::default();
        show_at_ms(&mut vr, &mut board, current, 0);
        for kind in [
            MouseEventKind::Move,
            MouseEventKind::ButtonUp,
            MouseEventKind::Leave,
        ] {
            assert_eq!(
                board.press_at(
                    Duration::from_millis(5),
                    connected(1),
                    MouseEvent {
                        x: 1150.0,
                        kind,
                        ..mouse()
                    },
                    [Some(417.0), Some(128.0)]
                ),
                None
            );
        }
        assert_eq!(press_at_ms(&mut board, 5, 1150.0), Some(expected));
    }
}
