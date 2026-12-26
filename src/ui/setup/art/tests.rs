use openut::language::Language;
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
    let screen = model::present(Language::Ja, view, None).expect("visible setup stage");
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(area),
            time: Some(time),
            ..Default::default()
        },
        |ui| {
            art.paint_right(
                Language::Ja,
                ui,
                area,
                screen.picture,
                view,
                SetupConfig::default().scan.reach_angles(),
                animate,
            )
        },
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
fn lost_snapshots_keep_the_grey_model_rotating_and_announce_only_after_the_threshold() {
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
        assert_ne!(
            shapes, announced,
            "announced loss must visibly replace the ordinary scan"
        );
        assert!(
            announced.iter().any(|shape| matches!(shape,
                Shape::Circle(circle) if circle.radius == 34.0 && circle.fill == BG
            )),
            "the moving model must have the approved fault badge backdrop"
        );
        assert!(announced.iter().any(|shape| matches!(shape,
            Shape::Circle(circle) if circle.radius == 184.0 && circle.stroke.color == LINE.gamma_multiply(0.55)
        )), "the scan ring must be dimmed to 0.55");
        view.lost = Some(SetupLost {
            elapsed_s: 19,
            remaining_s: 1,
        });
        let other_seconds = paint(
            &egui::Context::default(),
            &mut Art::default(),
            &view,
            1.0,
            false,
        );
        assert_eq!(
            announced, other_seconds,
            "seconds must never change the picture"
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

#[test]
fn announced_loss_uses_the_stage_posture_without_dimensions_or_direction_arrows() {
    use openut_runtime::setup::SetupLost;
    for (stage, step, head) in [
        (Stage::Center, 3, pos2(290.0, 96.0)),
        (Stage::LowIntro, 4, pos2(306.0, 190.0)),
        (Stage::HighIntro, 5, pos2(290.0, 96.0)),
    ] {
        let mut view = lost_scan();
        view.stage = stage;
        view.step = step;
        view.lost = Some(SetupLost {
            elapsed_s: 1,
            remaining_s: 19,
        });
        let shapes = paint(
            &egui::Context::default(),
            &mut Art::default(),
            &view,
            1.0,
            false,
        );
        assert!(
            shapes.iter().any(|shape| matches!(shape,
                Shape::Circle(circle) if circle.center == head && circle.radius == 19.0
            )),
            "the stage must hold the tracker at chest height in its existing posture: {stage:?}"
        );
        assert!(
            !shapes.iter().any(|shape| matches!(shape, Shape::Text(_))),
            "recovery has no distance labels"
        );
        assert!(
            !shapes.iter().any(|shape| matches!(shape,
                Shape::LineSegment { stroke, .. } if stroke.width == 7.0
            )),
            "recovery must not tell the person to rise or crouch"
        );
        assert!(
            shapes.iter().any(|shape| matches!(shape,
                Shape::Path(path) if path.stroke.width == 5.0 && path.stroke.color == egui::epaint::ColorMode::Solid(WAIT)
            )),
            "the holding illustration keeps its processing arc"
        );
    }
}

#[test]
fn loss_suppresses_finished_area_glow_and_turn_arrow_and_recovery_is_stateless() {
    use openut_runtime::setup::SetupLost;
    let ctx = egui::Context::default();
    let mut art = Art::default();
    let mut view = lost_scan();
    view.area = Some(SetupArea {
        index: 1,
        height: ScanHeight::Low,
        wall: 1,
    });
    view.marks = [2; 4];
    view.area_done = true;
    view.armed = true;
    view.hint = None;
    view.lost = Some(SetupLost {
        elapsed_s: 1,
        remaining_s: 19,
    });
    let lost = paint(&ctx, &mut art, &view, 1.0, true);
    assert!(
        lost.iter().any(|shape| matches!(shape, Shape::Mesh(_))),
        "a completed area still shows the moving model while lost"
    );
    assert!(lost.iter().any(|shape| matches!(shape,
        Shape::Circle(circle) if circle.radius == 184.0 && circle.stroke.width == 10.0 && circle.stroke.color == OK.gamma_multiply(0.55)
    )));
    assert!(!has_ring(&lost, 24.0), "lost rings never glow");
    assert!(
        !lost.iter().any(|shape| matches!(shape,
            Shape::LineSegment { stroke, .. } if stroke.width == 20.0 && stroke.color == INK
        )),
        "loss must replace the right-turn arrow with the model"
    );
    view.lost = None;
    let recovered = paint(&ctx, &mut art, &view, 1.2, false);
    let fresh = paint(
        &egui::Context::default(),
        &mut Art::default(),
        &view,
        1.2,
        false,
    );
    assert_eq!(
        recovered, fresh,
        "a loss seen earlier must not affect recovery from the current snapshot"
    );
    assert!(recovered.iter().any(|shape| matches!(shape,
        Shape::LineSegment { stroke, .. } if stroke.width == 20.0 && stroke.color == INK
    )));
}

#[test]
fn intro_room_is_dimmed_and_its_next_wall_does_not_blink_during_loss() {
    use openut_runtime::setup::SetupLost;
    let mut view = lost_scan();
    view.stage = Stage::HighIntro;
    view.step = 5;
    view.lost = Some(SetupLost {
        elapsed_s: 1,
        remaining_s: 19,
    });
    let room = model::Room {
        current: None,
        next: Some(4),
    };
    let capture = |view: &SetupView, now| {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(now),
                ..Default::default()
            },
            |ui| {
                paint_room(
                    ui,
                    Rect::from_min_size(Pos2::ZERO, vec2(280.0, 240.0)),
                    room,
                    view,
                    true,
                );
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|shape| shape.shape)
            .collect::<Vec<_>>()
    };
    let first = capture(&view, 0.0);
    assert_eq!(first, capture(&view, 0.8));
    view.lost = None;
    assert_ne!(first, capture(&view, 0.0));
    assert_ne!(capture(&view, 0.0), capture(&view, 0.8));
}
