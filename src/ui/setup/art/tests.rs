use openut_runtime::setup::scan::ScanHeight;
use openut_runtime::setup::{
    AreaOutcome, Failure, Setup, SetupArea, SetupConfig, Stage, StartSent,
};

use super::super::model;
use super::*;

fn finished_area(index: u8, outcome: AreaOutcome, marks: [u8; 4]) -> SetupView {
    let mut view = Setup::new(SetupConfig::default()).view();
    let (stage, step, height) = match index {
        3 => (Stage::HighIntro, 5, ScanHeight::Low),
        7 => (Stage::Refining, 6, ScanHeight::High),
        _ => unreachable!(),
    };
    view.stage = stage;
    view.step = step;
    view.area = Some(SetupArea {
        index,
        height,
        wall: 3,
    });
    view.areas[usize::from(index)] = outcome;
    view.marks = marks;
    view.area_done = true;
    view
}

fn paint(
    ctx: &egui::Context,
    art: &mut Art,
    view: &SetupView,
    time: f64,
    animate: bool,
) -> Vec<Shape> {
    let area = Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0));
    let screen = model::present(view, None).expect("visible setup stage");
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(area),
            time: Some(time),
            ..Default::default()
        },
        |ui| art.paint_right(ui, area, screen.picture, view, 20.0, animate),
    );
    output.textures_delta.clear();
    output.shapes.into_iter().map(|item| item.shape).collect()
}

fn has_ring(shapes: &[Shape], stroke_width: f32) -> bool {
    shapes.iter().any(|shape| {
        matches!(shape, Shape::Circle(circle) if circle.radius == 184.0 && circle.stroke.width == stroke_width)
    })
}

#[test]
fn last_area_closes_and_glows_even_when_the_first_frame_is_the_next_stage() {
    for index in [3, 7] {
        let ctx = egui::Context::default();
        let mut art = Art::default();
        let mut view = finished_area(index, AreaOutcome::Done, [2; 4]);
        view.next_area_started = true;
        let shapes = paint(&ctx, &mut art, &view, 1.0, true);
        assert!(has_ring(&shapes, 10.0));
        assert!(has_ring(&shapes, 24.0));
        view.next_area_started = false;
        let shapes = paint(&ctx, &mut art, &view, 1.3, true);
        assert!(has_ring(&shapes, 24.0));
        let shapes = paint(&ctx, &mut art, &view, 1.7, true);
        assert!(!has_ring(&shapes, 10.0));
        assert!(!has_ring(&shapes, 24.0));
    }
}

#[test]
fn final_timeout_preserves_partial_arcs_and_disabled_motion_keeps_a_static_ring() {
    for index in [3, 7] {
        let ctx = egui::Context::default();
        let mut art = Art::default();
        let view = finished_area(index, AreaOutcome::TimedOut, [2, 1, 0, 0]);
        let shapes = paint(&ctx, &mut art, &view, 1.0, true);
        assert!(!has_ring(&shapes, 24.0));
        assert!(!has_ring(&shapes, 10.0));
        let partial_arc = egui::epaint::PathStroke::new(10.0, OK);
        assert_eq!(
            shapes
                .iter()
                .filter(|shape| matches!(shape, Shape::Path(path) if path.stroke == partial_arc))
                .count(),
            2
        );
        let shapes = paint(&ctx, &mut art, &view, 1.7, true);
        assert!(!has_ring(&shapes, 4.0));

        let mut art = Art::default();
        let view = finished_area(index, AreaOutcome::Done, [2; 4]);
        let shapes = paint(&ctx, &mut art, &view, 2.0, false);
        assert!(has_ring(&shapes, 10.0));
        assert!(!has_ring(&shapes, 24.0));
    }
}

#[test]
fn a_stop_immediately_replaces_the_lingering_completion_picture() {
    for failure in [Some(Failure::TimedOut), None] {
        let ctx = egui::Context::default();
        let mut art = Art::default();
        let mut view = finished_area(7, AreaOutcome::Done, [2; 4]);
        assert!(has_ring(&paint(&ctx, &mut art, &view, 1.0, true), 24.0));
        view.failure = failure;
        view.cancelled = failure.is_none();
        view.start_sent = StartSent::Maybe;
        let shapes = paint(&ctx, &mut art, &view, 1.1, true);
        assert!(!has_ring(&shapes, 10.0));
        assert!(!has_ring(&shapes, 24.0));
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Path(path) if path.fill == FAULT))
        );
    }
}
