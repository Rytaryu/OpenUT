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

fn lost_scan() -> SetupView {
    use openut_runtime::setup::SetupHint;
    let mut view = Setup::new(SetupConfig::default()).view();
    view.stage = Stage::LowScan;
    view.step = 4;
    view.area = Some(SetupArea {
        index: 0,
        height: ScanHeight::Low,
        wall: 0,
    });
    view.armed = true;
    view.hint = Some(SetupHint::TrackingLost);
    view
}

fn lost_pose(view: &mut SetupView, angle: f64) {
    use openut_runtime::setup::scan::Aim;
    use openut_space::Quat;
    // This is the snapshot contract for status 3/4 with a usable orientation.
    view.aim = Some(Aim { x: angle, y: 0.0 });
    view.orientation = Some(Quat::yaw(angle.to_radians()));
}

#[test]
fn lost_snapshots_keep_the_grey_model_rotating_and_ignore_loss_metadata() {
    use openut_runtime::setup::{SetupHint, SetupLost};
    let mut view = lost_scan();
    let mut previous = None;
    for angle in [0.0, 45.0, 90.0] {
        lost_pose(&mut view, angle);
        let ctx = egui::Context::default();
        let mut art = Art::default();
        let shapes = paint(&ctx, &mut art, &view, 1.0, false);
        if let Some(previous) = previous {
            assert_ne!(shapes, previous, "a changed usable aim must move the model");
        }
        previous = Some(shapes.clone());

        view.lost = Some(SetupLost {
            elapsed_s: 5,
            remaining_s: 15,
        });
        let announced = paint(
            &egui::Context::default(),
            &mut Art::default(),
            &view,
            1.0,
            false,
        );
        assert_eq!(
            shapes, announced,
            "loss metadata must not change the existing artwork"
        );
        view.lost = None;

        // The same muted palette is already used for an existing scan hint.
        view.hint = Some(SetupHint::MoveSlowly);
        let muted = paint(
            &egui::Context::default(),
            &mut Art::default(),
            &view,
            1.0,
            false,
        );
        assert_eq!(shapes, muted);
        view.hint = None;
        let tracking = paint(
            &egui::Context::default(),
            &mut Art::default(),
            &view,
            1.0,
            false,
        );
        assert_ne!(shapes, tracking, "tracking loss must keep the muted model");
        view.hint = Some(SetupHint::TrackingLost);
        assert!(
            !shapes.iter().any(|shape| matches!(shape,
                Shape::Path(path) if path.stroke == egui::epaint::PathStroke::new(10.0, WAIT)
            )),
            "loss must not show a blue counting arc even if armed was retained briefly"
        );
    }
    for animate in [false, true] {
        let ctx = egui::Context::default();
        let mut art = Art::default();
        lost_pose(&mut view, 0.0);
        let before = paint(&ctx, &mut art, &view, 2.0, animate);
        lost_pose(&mut view, 60.0);
        let after = paint(&ctx, &mut art, &view, 2.1, animate);
        assert_ne!(
            before, after,
            "live lost poses must move with animation={animate}"
        );
    }
}

#[test]
fn an_unusable_orientation_returns_to_the_neutral_model_without_smoothing() {
    let mut view = lost_scan();
    lost_pose(&mut view, 90.0);
    let ctx = egui::Context::default();
    let mut art = Art::default();
    let rotated = paint(&ctx, &mut art, &view, 1.0, true);
    // Unusable statuses or a missing/zero quaternion produce neither view value.
    view.aim = None;
    view.orientation = None;
    let unavailable = paint(&ctx, &mut art, &view, 1.01, true);
    let neutral = paint(
        &egui::Context::default(),
        &mut Art::default(),
        &view,
        1.01,
        true,
    );
    assert_ne!(rotated, unavailable);
    assert_eq!(unavailable, neutral);
}
