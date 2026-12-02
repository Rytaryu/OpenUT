//! The four walls of the room, each split into a low and a high area.

use eframe::egui::{Align2, FontId, StrokeKind};
use openut_runtime::setup::scan::AreaQuality;
use openut_runtime::setup::{AreaOutcome, SetupResult};

use super::*;

const ROOM_WIDTH: f32 = 400.0;
const WAIT_FILL: Color32 = Color32::from_rgb(0x35, 0x6b, 0xa6);
const DONE_FILL: Color32 = Color32::from_rgb(0x1e, 0x3a, 0x35);
const TIMEOUT_FILL: Color32 = Color32::from_rgb(0x43, 0x2a, 0x2f);
const OK_IN: Color32 = Color32::from_rgb(0x3e, 0xa7, 0x76);
const FAIR_IN: Color32 = Color32::from_rgb(0xcb, 0x8d, 0x3d);
const FAULT_IN: Color32 = Color32::from_rgb(0xd6, 0x63, 0x5b);

// Left, back, right, front, in the order of the four walls.
// Each corner has a point at the floor, middle, and top.
const CORNERS: [[(f32, f32); 3]; 4] = [
    [(0.0, 209.8), (0.0, 169.2), (0.0, 128.6)],
    [(200.0, 81.3), (200.0, 40.6), (200.0, 0.0)],
    [(400.0, 209.8), (400.0, 169.2), (400.0, 128.6)],
    [(200.0, 338.4), (200.0, 297.7), (200.0, 257.1)],
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cell {
    Todo,
    Current(f32),
    Next,
    Done,
    TimedOut,
    Grade(AreaQuality),
}

fn progress_cells(view: &SetupView, highlight: Room) -> [Cell; 8] {
    let fraction = view.marks.iter().map(|&mark| f32::from(mark)).sum::<f32>() / 8.0;
    std::array::from_fn(|index| match view.areas[index] {
        AreaOutcome::Done => Cell::Done,
        AreaOutcome::TimedOut => Cell::TimedOut,
        AreaOutcome::Todo => {
            if Some(index as u8) == highlight.current {
                Cell::Current(fraction.clamp(0.0, 1.0))
            } else if Some(index as u8) == highlight.next {
                Cell::Next
            } else {
                Cell::Todo
            }
        }
    })
}

pub(super) fn progress(
    painter: &Painter,
    rect: Rect,
    highlight: Room,
    view: &SetupView,
    blink: f32,
) {
    let cells = progress_cells(view, highlight);
    let size = fit(rect.width(), rect.height());
    let origin = pos2(rect.left(), rect.bottom() - size.y);
    draw_box(painter, origin, size.x, &cells, false, blink);
}

pub(super) fn refining(painter: &Painter, rect: Rect, view: &SetupView) {
    let size = fit(rect.width(), rect.height());
    draw_box(
        painter,
        rect.center() - size / 2.0,
        size.x,
        &progress_cells(
            view,
            Room {
                current: None,
                next: None,
            },
        ),
        true,
        1.0,
    );
}

fn fit(width: f32, height: f32) -> Vec2 {
    let height = height.min(width / ROOM_ASPECT).max(0.0);
    vec2(height * ROOM_ASPECT, height)
}

pub(super) fn result(painter: &Painter, rect: Rect, data: &SetupResult) {
    let summary = format!("スキャンの結果：{}", quality_label(data.overall));
    let kind = match data.overall {
        AreaQuality::Good => Some(Mark::Ok),
        AreaQuality::Fair => Some(Mark::Fair),
        AreaQuality::Poor => Some(Mark::Fault),
        AreaQuality::Unknown => None,
    };
    let top = rect.top() + 11.0;
    if let Some(kind) = kind {
        mark(
            painter,
            pos2(rect.left() + 11.0, top),
            22.0,
            kind,
            grade_color(data.overall, false),
            ON_STATE,
        );
    }
    painter.text(
        pos2(rect.left() + if kind.is_some() { 32.0 } else { 0.0 }, top),
        Align2::LEFT_CENTER,
        summary,
        FontId::new(22.0, crate::ui::desktop::fonts::bold_family()),
        INK,
    );

    let size = fit(rect.width(), rect.height() - 92.0);
    let cells = data.areas.map(Cell::Grade);
    draw_box(
        painter,
        rect.center() - size / 2.0,
        size.x,
        &cells,
        true,
        1.0,
    );

    let mut x = rect.left();
    let y = rect.bottom() - 11.0;
    let grades = [
        AreaQuality::Good,
        AreaQuality::Fair,
        AreaQuality::Poor,
        AreaQuality::Unknown,
    ];
    for grade in grades {
        if grade == AreaQuality::Unknown && !data.areas.contains(&grade) {
            continue;
        }
        let swatch = Rect::from_center_size(pos2(x + 11.0, y), vec2(22.0, 22.0));
        painter.rect_filled(swatch, 4.0, grade_color(grade, false));
        grade_mark(painter, swatch.center(), 16.0, grade);
        let text = painter.text(
            pos2(x + 30.0, y),
            Align2::LEFT_CENTER,
            quality_label(grade),
            FontId::proportional(16.0),
            INK,
        );
        x = text.right() + 24.0;
    }
}

fn quality_label(grade: AreaQuality) -> &'static str {
    match grade {
        AreaQuality::Good => "良好",
        AreaQuality::Fair => "普通",
        AreaQuality::Poor => "悪い",
        AreaQuality::Unknown => "分からない",
    }
}

fn grade_color(grade: AreaQuality, inside: bool) -> Color32 {
    match (grade, inside) {
        (AreaQuality::Good, true) => OK_IN,
        (AreaQuality::Fair, true) => FAIR_IN,
        (AreaQuality::Poor, true) => FAULT_IN,
        (AreaQuality::Good, false) => OK,
        (AreaQuality::Fair, false) => FAIR,
        (AreaQuality::Poor, false) => FAULT,
        (AreaQuality::Unknown, _) => PANEL_2,
    }
}

fn grade_mark(painter: &Painter, center: Pos2, size: f32, grade: AreaQuality) {
    let (kind, color) = match grade {
        AreaQuality::Good => return,
        AreaQuality::Fair => (Mark::Fair, ON_STATE),
        AreaQuality::Poor => (Mark::Fault, ON_STATE),
        AreaQuality::Unknown => (Mark::Unknown, INK_2),
    };
    mark(painter, center, size, kind, color, FAULT);
}

fn draw_box(painter: &Painter, origin: Pos2, width: f32, cells: &[Cell; 8], big: bool, blink: f32) {
    if width <= 0.0 {
        return;
    }
    let canvas = Canvas {
        painter,
        origin,
        scale: width / ROOM_WIDTH,
    };
    let floor = CORNERS.map(|corner| canvas.point(corner[0].0, corner[0].1));
    painter.add(Shape::convex_polygon(
        floor.to_vec(),
        BG,
        Stroke::new(1.5, LINE),
    ));
    for wall in 0..2 {
        draw_wall(&canvas, wall, cells, big, blink);
    }
    let computer_scale = canvas.scale * if big { 2.1 } else { 2.3 };
    let computer = canvas.point(128.0, 163.5) - vec2(12.0, 19.0) * computer_scale;
    computer_icon(painter, computer, computer_scale);
    let feet = canvas.point(200.0, 218.8);
    let head = canvas.point(200.0, 137.6);
    let height = feet.y - head.y;
    painter.add(Shape::ellipse_filled(
        feet,
        vec2(0.30, 0.30 * 40_f32.to_radians().sin()) * height,
        LINE,
    ));
    round_line(
        painter,
        &[
            feet - vec2(0.0, 0.08 * height),
            head + vec2(0.0, 0.36 * height),
        ],
        Stroke::new(0.24 * height, INK_2),
    );
    painter.circle_filled(head + vec2(0.0, 0.1 * height), 0.13 * height, INK_2);
    for wall in 2..4 {
        draw_wall(&canvas, wall, cells, big, blink);
    }
}

fn draw_wall(canvas: &Canvas<'_>, wall: usize, cells: &[Cell; 8], big: bool, blink: f32) {
    let painter = canvas.painter;
    let pair = [cells[wall], cells[wall + 4]];
    let quad = |row: usize| {
        let a = CORNERS[wall];
        let b = CORNERS[(wall + 1) % CORNERS.len()];
        [a[row], b[row], b[row + 1], a[row + 1]].map(|(x, y)| canvas.point(x, y))
    };
    let points = [quad(0), quad(1)];
    for (&cell, points) in pair.iter().zip(points) {
        let fill = match cell {
            Cell::Done => DONE_FILL,
            Cell::TimedOut => TIMEOUT_FILL,
            Cell::Grade(grade) => grade_color(grade, wall < 2),
            _ => BG,
        };
        painter.add(Shape::convex_polygon(
            points.to_vec(),
            fill,
            Stroke::new(if big { 2.5 } else { 2.0 }, PANEL),
        ));
        if let Cell::Current(fraction) = cell
            && fraction > 0.0
        {
            let [a, b, c, d] = points;
            painter.add(Shape::convex_polygon(
                vec![a, b, b.lerp(c, fraction), a.lerp(d, fraction)],
                WAIT_FILL,
                Stroke::NONE,
            ));
        }
    }
    for (&cell, points) in pair.iter().zip(points) {
        let center = points[0].lerp(points[2], 0.5);
        let size = if big { 22.0 } else { 18.0 };
        match cell {
            Cell::Current(_) => {
                painter.add(Shape::closed_line(points.to_vec(), Stroke::new(2.5, WAIT)))
            }
            Cell::Next => {
                let [a, b, c, d] = points;
                painter.extend(Shape::dashed_line(
                    &[a, b, c, d, a],
                    Stroke::new(2.5, opacity(WAIT, blink)),
                    6.0,
                    4.0,
                ));
                continue;
            }
            Cell::Grade(grade) => {
                grade_mark(painter, center, size, grade);
                continue;
            }
            _ => painter.add(Shape::closed_line(points.to_vec(), Stroke::new(1.0, IDLE))),
        };
        if cell == Cell::Done {
            mark(painter, center, size, Mark::Check, OK, ON_STATE);
        } else if cell == Cell::TimedOut {
            mark(painter, center, size, Mark::Fault, FAULT, ON_STATE);
        }
    }
}

pub(super) fn computer_icon(painter: &Painter, origin: Pos2, scale: f32) {
    let point = |x, y| origin + vec2(x, y) * scale;
    let stroke = Stroke::new(2.0 * scale, INK_2);
    painter.rect(
        Rect::from_min_size(point(1.5, 1.5), vec2(21.0, 12.0) * scale),
        2.0 * scale,
        BG,
        stroke,
        StrokeKind::Middle,
    );
    round_line(painter, &[point(12.0, 13.5), point(12.0, 16.5)], stroke);
    round_line(painter, &[point(7.0, 17.0), point(17.0, 17.0)], stroke);
}

#[cfg(test)]
mod tests {
    use openut_runtime::setup::{Setup, SetupConfig};

    use super::*;

    #[test]
    fn room_rebuilds_finished_current_and_next_faces_from_the_latest_snapshot() {
        let mut view = Setup::new(SetupConfig::default()).view();
        view.areas[0] = AreaOutcome::Done;
        view.areas[1] = AreaOutcome::TimedOut;
        view.marks = [2, 1, 0, 1];
        assert_eq!(
            progress_cells(
                &view,
                Room {
                    current: Some(2),
                    next: Some(3)
                }
            ),
            [
                Cell::Done,
                Cell::TimedOut,
                Cell::Current(0.5),
                Cell::Next,
                Cell::Todo,
                Cell::Todo,
                Cell::Todo,
                Cell::Todo,
            ]
        );
    }
}
