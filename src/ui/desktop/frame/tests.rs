use super::*;
use egui::{Event, PointerButton, ViewportCommand, ViewportEvent, ViewportId};

fn pointer(at: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(at),
        Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn run(
    ctx: &Context,
    frame: &mut Frame,
    events: Vec<Event>,
    time: f64,
    maximized: bool,
    close_requested: bool,
    modal: bool,
) -> (bool, egui::FullOutput) {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120.0, 672.0))),
        events,
        time: Some(time),
        ..Default::default()
    };
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.maximized = Some(maximized);
    if close_requested {
        viewport.events.push(ViewportEvent::Close);
    }
    let mut close = false;
    let mut output = ctx.run_ui(input, |ui| {
        frame.reserve(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label("body");
        });
        #[cfg(feature = "unverified-commands")]
        if modal {
            let result = show_modal(ui, egui::Modal::new(Id::unique("frame-test-modal")), |ui| {
                ui.set_width(300.0);
                ui.label("dialog");
                let _ = ui.button("dialog button");
            });
            assert_eq!(result.backdrop_response.rect.top(), 32.0);
            assert_eq!(result.backdrop_response.rect.bottom(), 672.0);
            assert!(result.response.rect.top() >= 32.0);
        }
        #[cfg(not(feature = "unverified-commands"))]
        let _ = modal;
        close |= frame.show(ui, Overall::Waiting);
    });
    output.textures_delta.clear();
    (close, output)
}

fn commands(output: &egui::FullOutput) -> &[ViewportCommand] {
    &output.viewport_output[&ViewportId::ROOT].commands
}

#[test]
fn native_frame_builder_and_content_reservation_match_both_modes() {
    for mode in [WindowFrame::Custom, WindowFrame::System] {
        let builder = viewport(
            egui::ViewportBuilder::default()
                .with_inner_size([1120.0, 640.0])
                .with_min_inner_size([1000.0, 600.0]),
            mode,
        );
        assert_eq!(builder.decorations, Some(mode == WindowFrame::System));
        assert_eq!(
            builder.inner_size,
            Some(vec2(1120.0, 640.0 + mode.height()))
        );
        assert_eq!(
            builder.min_inner_size,
            Some(vec2(1000.0, 600.0 + mode.height()))
        );
        let ctx = Context::default();
        let mut frame = Frame::new(mode);
        run(&ctx, &mut frame, vec![], 0.0, false, false, false);
        assert_eq!(content_rect(&ctx).top(), mode.height());
    }
}

#[test]
fn native_buttons_and_egui_close_request_emit_intent_once() {
    for modal in [false, true] {
        for close_requested in [false, true] {
            let ctx = Context::default();
            let mut frame = Frame::new(WindowFrame::Custom);
            run(&ctx, &mut frame, vec![], 0.0, false, false, modal);
            run(&ctx, &mut frame, vec![], 0.1, false, false, modal);
            let at = pos2(1097.0, 16.0);
            run(
                &ctx,
                &mut frame,
                pointer(at, true),
                1.0,
                false,
                false,
                modal,
            );
            let (close, output) = run(
                &ctx,
                &mut frame,
                pointer(at, false),
                1.1,
                false,
                close_requested,
                modal,
            );
            assert!(
                close,
                "the strip close button must stay usable while a dialog is open"
            );
            if close_requested {
                assert!(matches!(commands(&output), [ViewportCommand::CancelClose]));
            } else {
                assert!(commands(&output).is_empty());
            }
            let (close, _) = run(&ctx, &mut frame, vec![], 1.2, false, false, modal);
            assert!(!close);
            assert_ne!(
                ctx.memory(|memory| memory.focused()),
                Some(Id::unique(("window-frame-button", "終了")))
            );
        }
    }
    for (x, maximized, expected) in [(1005.0, false, 0), (1051.0, false, 1), (1051.0, true, 2)] {
        let ctx = Context::default();
        let mut frame = Frame::new(WindowFrame::Custom);
        run(&ctx, &mut frame, vec![], 0.0, maximized, false, false);
        run(&ctx, &mut frame, vec![], 0.1, maximized, false, false);
        run(
            &ctx,
            &mut frame,
            pointer(pos2(x, 16.0), true),
            1.0,
            maximized,
            false,
            false,
        );
        let (close, output) = run(
            &ctx,
            &mut frame,
            pointer(pos2(x, 16.0), false),
            1.1,
            maximized,
            false,
            false,
        );
        assert!(!close);
        match expected {
            0 => assert!(matches!(
                commands(&output),
                [ViewportCommand::Minimized(true)]
            )),
            1 => assert!(matches!(
                commands(&output),
                [ViewportCommand::Maximized(true)]
            )),
            _ => assert!(matches!(
                commands(&output),
                [ViewportCommand::Maximized(false)]
            )),
        }
    }
}

#[test]
fn native_resize_commands_and_cursors_cover_all_eight_directions() {
    for (at, resize) in [
        (pos2(6.0, 6.0), Resize::NorthWest),
        (pos2(560.0, 3.0), Resize::North),
        (pos2(1114.0, 6.0), Resize::NorthEast),
        (pos2(1117.0, 336.0), Resize::East),
        (pos2(1114.0, 666.0), Resize::SouthEast),
        (pos2(560.0, 669.0), Resize::South),
        (pos2(6.0, 666.0), Resize::SouthWest),
        (pos2(3.0, 336.0), Resize::West),
    ] {
        for maximized in [false, true] {
            let ctx = Context::default();
            let mut frame = Frame::new(WindowFrame::Custom);
            run(&ctx, &mut frame, vec![], 0.0, maximized, false, false);
            let (_, output) = run(
                &ctx,
                &mut frame,
                pointer(at, true),
                1.0,
                maximized,
                false,
                false,
            );
            if maximized {
                assert!(
                    !commands(&output)
                        .iter()
                        .any(|command| matches!(command, ViewportCommand::BeginResize(_)))
                );
            } else {
                assert!(
                    matches!(commands(&output), [ViewportCommand::BeginResize(value)] if *value == resize_direction(resize))
                );
                assert_eq!(output.platform_output.cursor_icon, cursor(resize));
            }
        }
    }
}

#[test]
fn native_drag_and_double_click_route_to_window_commands() {
    let ctx = Context::default();
    let mut frame = Frame::new(WindowFrame::Custom);
    run(&ctx, &mut frame, vec![], 0.0, false, false, false);
    run(&ctx, &mut frame, vec![], 0.1, false, false, false);
    run(
        &ctx,
        &mut frame,
        pointer(pos2(300.0, 16.0), true),
        1.0,
        false,
        false,
        false,
    );
    let (_, output) = run(
        &ctx,
        &mut frame,
        vec![Event::PointerMoved(pos2(330.0, 16.0))],
        1.1,
        false,
        false,
        false,
    );
    assert!(matches!(commands(&output), [ViewportCommand::StartDrag]));
    let ctx = Context::default();
    let mut frame = Frame::new(WindowFrame::Custom);
    run(&ctx, &mut frame, vec![], 0.0, true, false, false);
    run(&ctx, &mut frame, vec![], 0.1, true, false, false);
    for (time, pressed) in [(1.0, true), (1.05, false), (1.1, true)] {
        run(
            &ctx,
            &mut frame,
            pointer(pos2(300.0, 16.0), pressed),
            time,
            true,
            false,
            false,
        );
    }
    let (_, output) = run(
        &ctx,
        &mut frame,
        pointer(pos2(300.0, 16.0), false),
        1.15,
        true,
        false,
        false,
    );
    assert!(matches!(
        commands(&output),
        [ViewportCommand::Maximized(false)]
    ));
}

#[test]
fn native_egui_close_guard_survives_multipass_in_both_frame_modes() {
    for mode in [WindowFrame::Custom, WindowFrame::System] {
        let ctx = Context::default();
        let mut frame = Frame::new(mode);
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120.0, 672.0))),
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .events
            .push(ViewportEvent::Close);
        let mut intents = 0;
        let mut passes = 0;
        let mut output = ctx.run_ui(input, |ui| {
            frame.reserve(ui);
            if frame.show(ui, Overall::Waiting) {
                intents += 1;
            }
            passes += 1;
            if ctx.current_pass_index() == 0 {
                ctx.request_discard("exercise native close intent across sizing passes");
            }
        });
        assert!(passes >= 2);
        assert_eq!(intents, 1);
        assert!(
            commands(&output)
                .iter()
                .any(|command| matches!(command, ViewportCommand::CancelClose))
        );
        output.textures_delta.clear();
    }
}

#[test]
fn native_strip_keeps_os_logical_dimensions_during_setup_zoom() {
    let ctx = Context::default();
    let zoom = 1.75;
    ctx.set_zoom_factor(zoom);
    let mut frame = Frame::new(WindowFrame::Custom);
    run(&ctx, &mut frame, vec![], 0.0, false, false, false);
    run(&ctx, &mut frame, vec![], 0.1, false, false, false);
    let (_, output) = run(&ctx, &mut frame, vec![], 0.2, false, false, false);
    assert!((content_rect(&ctx).top() * zoom - HEIGHT).abs() < 0.001);
    let button_rects = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(shape)
                if (shape.rect.width() * zoom - BUTTON_WIDTH).abs() < 0.001
                    && (shape.rect.height() * zoom - HEIGHT).abs() < 0.001 =>
            {
                Some(shape.rect)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(button_rects.len(), 3);
    let text = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(shape) if shape.galley.text() == "OpenUT" => Some(shape),
            _ => None,
        })
        .unwrap();
    assert!((text.galley.job.sections[0].format.font_id.size * zoom - 12.0).abs() < 0.001);
    let right = ctx.content_rect().right();
    for (point, expected) in [
        (pos2(3.0 / zoom, 300.0 / zoom), Some(Resize::West)),
        (pos2(6.1 / zoom, 300.0 / zoom), None),
        (
            pos2(right - 11.0 / zoom, 11.0 / zoom),
            Some(Resize::NorthEast),
        ),
        (pos2(right - 13.0 / zoom, 7.0 / zoom), None),
    ] {
        let (_, output) = run(
            &ctx,
            &mut frame,
            pointer(point, true),
            1.0,
            false,
            false,
            false,
        );
        match expected {
            Some(direction) => {
                assert!(
                    matches!(commands(&output), [ViewportCommand::BeginResize(value)] if *value == resize_direction(direction))
                );
                assert_eq!(output.platform_output.cursor_icon, cursor(direction));
            }
            None => assert!(commands(&output).is_empty()),
        }
        run(
            &ctx,
            &mut frame,
            pointer(point, false),
            1.1,
            false,
            false,
            false,
        );
    }
}
