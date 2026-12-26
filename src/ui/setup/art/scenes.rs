//! Explain where to stand, where to aim, and how to hold the tracker.

use eframe::egui::{Align2, FontId, StrokeKind};

use super::*;

type Point = (f32, f32);

struct Person {
    head: Point,
    torso: [Point; 2],
    left_leg: [Point; 3],
    right_leg: [Point; 3],
    arm: [Point; 3],
    tracker: Point,
}

const STANDING: Person = Person {
    head: (290.0, 96.0),
    torso: [(290.0, 120.0), (290.0, 222.0)],
    left_leg: [(290.0, 222.0), (283.0, 276.0), (276.0, 330.0)],
    right_leg: [(290.0, 222.0), (297.0, 276.0), (304.0, 330.0)],
    arm: [(290.0, 142.0), (266.0, 166.0), (252.0, 160.0)],
    tracker: (238.0, 160.0),
};

const CROUCHING: Person = Person {
    head: (306.0, 190.0),
    torso: [(304.0, 212.0), (312.0, 268.0)],
    left_leg: [(312.0, 268.0), (276.0, 280.0), (282.0, 330.0)],
    right_leg: [(312.0, 268.0), (300.0, 284.0), (320.0, 330.0)],
    arm: [(306.0, 228.0), (282.0, 250.0), (266.0, 244.0)],
    tracker: (252.0, 244.0),
};

fn person(crouch: f32) -> Person {
    let move_point = |(x, y), (tx, ty)| (x + (tx - x) * crouch, y + (ty - y) * crouch);
    let move_path =
        |a: [Point; 3], b: [Point; 3]| std::array::from_fn(|index| move_point(a[index], b[index]));
    Person {
        head: move_point(STANDING.head, CROUCHING.head),
        torso: std::array::from_fn(|index| {
            move_point(STANDING.torso[index], CROUCHING.torso[index])
        }),
        left_leg: move_path(STANDING.left_leg, CROUCHING.left_leg),
        right_leg: move_path(STANDING.right_leg, CROUCHING.right_leg),
        arm: move_path(STANDING.arm, CROUCHING.arm),
        tracker: move_point(STANDING.tracker, CROUCHING.tracker),
    }
}

fn tracker_glyph(canvas: &Canvas<'_>, (x, y): Point, size: f32) {
    // The reusable row glyph has a 45 × 36 box. The setup drawing uses 60 × 48.
    crate::ui::desktop::render::draw_tracker_scaled(
        canvas.painter,
        canvas.point(x - 30.0 * size, y - 24.0 * size),
        INK,
        PANEL,
        canvas.scale * size * (60.0 / 45.0),
    );
}

pub(super) fn identify(canvas: &Canvas<'_>, blinking: bool, alpha: f32) {
    tracker_glyph(canvas, (196.0, 230.0), 2.8);
    let painter = canvas.painter;
    let center = canvas.point(284.0, 118.0);
    let size = 68.0 * canvas.scale;
    let color = opacity(OK, alpha);
    painter.circle_filled(center, if blinking { 0.2 } else { 0.3 } * size, color);
    if blinking {
        for start in [20.0, 110.0, 200.0, 290.0] {
            arc(
                painter,
                center,
                0.42 * size,
                start,
                start + 50.0,
                Stroke::new(0.09 * size, color),
            );
        }
    }
}

pub(super) fn side(
    language: Language,
    canvas: &Canvas<'_>,
    picture: Picture,
    level_ok: bool,
    elapsed: f64,
    animate: bool,
) {
    let t = if animate {
        (elapsed / 0.6).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let t = t * t * (3.0 - 2.0 * t);
    let crouch = match picture {
        Picture::Lower => t,
        Picture::Raise => 1.0 - t,
        _ => 0.0,
    };
    side_at(
        language, canvas, picture, level_ok, elapsed, animate, crouch,
    );
}

pub(super) fn recovery(
    language: Language,
    canvas: &Canvas<'_>,
    crouched: bool,
    elapsed: f64,
    animate: bool,
) {
    side_at(
        language,
        canvas,
        Picture::HoldStill,
        false,
        elapsed,
        animate,
        if crouched { 1.0 } else { 0.0 },
    );
}

fn side_at(
    language: Language,
    canvas: &Canvas<'_>,
    picture: Picture,
    level_ok: bool,
    elapsed: f64,
    animate: bool,
    crouch: f32,
) {
    let painter = canvas.painter;
    let person = person(crouch);

    canvas.path(&[(16.0, 330.0), (384.0, 330.0)], 3.0, LINE);
    for line in [
        [(28.0, 258.0), (128.0, 258.0)],
        [(38.0, 258.0), (38.0, 330.0)],
        [(118.0, 258.0), (118.0, 330.0)],
        [(78.0, 238.0), (78.0, 252.0)],
        [(62.0, 254.0), (94.0, 254.0)],
    ] {
        canvas.path(&line, 5.0, INK_2);
    }
    painter.rect(
        canvas.rect(50.0, 176.0, 56.0, 62.0),
        6.0 * canvas.scale,
        PANEL,
        Stroke::new(5.0 * canvas.scale, INK_2),
        StrokeKind::Middle,
    );

    let (tx, ty) = person.tracker;
    let gaze = match picture {
        Picture::Center if level_ok => OK,
        Picture::Center => IDLE,
        _ => WAIT,
    };
    canvas.dashed(&[(tx - 14.0, ty), (108.0, 206.0)], 4.0, gaze, 10.0, 8.0);
    painter.circle_filled(
        canvas.point(person.head.0, person.head.1),
        19.0 * canvas.scale,
        INK_2,
    );
    canvas.path(&person.torso, 12.0, INK_2);
    for leg in [person.left_leg, person.right_leg] {
        canvas.path(&leg, 11.0, INK_2);
    }
    canvas.path(&person.arm, 9.0, INK_2);
    tracker_glyph(canvas, person.tracker, 0.5);

    match picture {
        Picture::HoldStill => {
            let start = -90.0
                + if animate {
                    360.0 * (elapsed as f32).fract()
                } else {
                    0.0
                };
            arc(
                painter,
                canvas.point(tx, ty),
                30.0 * canvas.scale,
                start,
                start + 270.0,
                Stroke::new(5.0 * canvas.scale, WAIT),
            );
        }
        Picture::Center => {
            dimensions(language, canvas, ty);
            plan(canvas);
        }
        Picture::Lower => vertical_arrow(canvas, 130.0, 250.0, -18.0),
        Picture::Raise => vertical_arrow(canvas, 250.0, 130.0, 18.0),
        _ => {}
    }
}

fn vertical_arrow(canvas: &Canvas<'_>, from: f32, to: f32, tip: f32) {
    canvas.path(&[(360.0, from), (360.0, to)], 7.0, WAIT);
    canvas.path(
        &[(344.0, to + tip), (360.0, to), (376.0, to + tip)],
        7.0,
        WAIT,
    );
}

fn dimensions(language: Language, canvas: &Canvas<'_>, tracker_y: f32) {
    for rule in [
        [(78.0, 362.0), (290.0, 362.0)],
        [(78.0, 354.0), (78.0, 370.0)],
        [(290.0, 354.0), (290.0, 370.0)],
        [(372.0, tracker_y), (372.0, 330.0)],
        [(364.0, tracker_y), (380.0, tracker_y)],
        [(364.0, 330.0), (380.0, 330.0)],
    ] {
        canvas.path(&rule, 2.5, IDLE);
    }
    let font = FontId::new(
        18.0 * canvas.scale,
        crate::ui::desktop::fonts::bold_family(),
    );
    canvas.painter.text(
        canvas.point(184.0, 394.0),
        Align2::CENTER_BOTTOM,
        text::setup::distance_about_150_cm(language),
        font.clone(),
        INK,
    );
    canvas.painter.text(
        canvas.point(396.0, tracker_y - 12.0),
        Align2::RIGHT_BOTTOM,
        text::setup::height_minimum_120_cm(language),
        font,
        INK,
    );
}

fn plan(canvas: &Canvas<'_>) {
    let painter = canvas.painter;
    painter.rect_filled(
        canvas.rect(24.0, 32.0, 152.0, 108.0),
        10.0 * canvas.scale,
        BG,
    );
    canvas.dashed(&[(100.0, 42.0), (100.0, 130.0)], 1.5, IDLE, 5.0, 5.0);
    canvas.dashed(&[(64.0, 86.0), (166.0, 86.0)], 1.5, IDLE, 5.0, 5.0);
    room::computer_icon(painter, canvas.point(34.0, 77.0), canvas.scale);
    let center = canvas.point(100.0, 86.0);
    painter.circle(
        center,
        17.0 * canvas.scale,
        BG,
        Stroke::new(2.5 * canvas.scale, WAIT),
    );
    painter.circle_filled(center, 9.0 * canvas.scale, WAIT);
}
