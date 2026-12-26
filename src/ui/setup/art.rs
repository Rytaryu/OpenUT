//! Setup illustrations using the geometry in the approved setup mockup.

use std::time::Duration;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};
use openut_runtime::setup::{SetupView, scan::ReachAngles};

use super::model::{Picture, Room, ScanCue};
use openut::language::Language;
use openut::text;

mod room;
mod scan;
mod scenes;
#[cfg(test)]
mod tests;
mod tracker;

const BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x21);
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
const INK: Color32 = Color32::from_rgb(0xec, 0xef, 0xf4);
const INK_2: Color32 = Color32::from_rgb(0xa2, 0xab, 0xba);
const ON_STATE: Color32 = Color32::from_rgb(0x10, 0x13, 0x1a);
const IDLE: Color32 = Color32::from_rgb(0x6b, 0x75, 0x88);
const OK: Color32 = Color32::from_rgb(0x45, 0xc4, 0x86);
const WAIT: Color32 = Color32::from_rgb(0x4b, 0xa3, 0xff);
const FAULT: Color32 = Color32::from_rgb(0xff, 0x72, 0x66);
const FAIR: Color32 = Color32::from_rgb(0xf2, 0xa5, 0x41);

const REPAINT: Duration = Duration::from_millis(33);
const AREA_FINISH_SECONDS: f64 = 0.6;

#[derive(Default)]
pub(super) struct Art {
    picture: Option<Picture>,
    entered: f64,
    scan: scan::Motion,
}

impl Art {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_right(
        &mut self,
        language: Language,
        ui: &egui::Ui,
        rect: Rect,
        picture: Picture,
        setup: &SetupView,
        reach_angles: ReachAngles,
        animate: bool,
    ) {
        let painter = ui.painter().with_clip_rect(rect);
        let canvas = Canvas::square(&painter, rect);
        if canvas.scale <= 0.0 {
            return;
        }
        let now = ui.input(|input| input.time);
        let was_scanning = matches!(self.picture, Some(Picture::Scan(_)));
        if self.picture != Some(picture) {
            self.entered = now;
        }
        self.picture = Some(picture);
        let mut elapsed = (now - self.entered).max(0.0);
        if super::model::tracking_lost(setup)
            && !matches!(
                setup.stage,
                openut_runtime::setup::Stage::LowScan | openut_runtime::setup::Stage::HighScan
            )
        {
            scenes::recovery(
                language,
                &canvas,
                setup.stage == openut_runtime::setup::Stage::LowIntro,
                now,
                animate,
            );
            if animate {
                ui.ctx().request_repaint_after(REPAINT);
            }
            return;
        }
        // The scanner can finish an area and advance the runtime stage in one update.
        // The final ring is drawn from that snapshot even if no earlier scan frame was drawn.
        if setup.area_done
            && matches!(
                (picture, setup.area.map(|area| area.index)),
                (Picture::Raise, Some(3)) | (Picture::Room, Some(7))
            )
        {
            if elapsed < AREA_FINISH_SECONDS {
                self.scan.paint(
                    &canvas,
                    setup,
                    ScanCue::AreaFinished,
                    reach_angles,
                    now,
                    animate,
                );
                let repaint = if animate {
                    REPAINT
                } else {
                    Duration::from_secs_f64(AREA_FINISH_SECONDS - elapsed)
                };
                ui.ctx().request_repaint_after(repaint);
                return;
            }
            elapsed -= AREA_FINISH_SECONDS;
        }
        let repaint = match picture {
            Picture::None => false,
            Picture::Fault => {
                mark(
                    &painter,
                    rect.center(),
                    120.0 * canvas.scale,
                    Mark::Fault,
                    FAULT,
                    ON_STATE,
                );
                false
            }
            Picture::Wait => {
                mark(
                    &painter,
                    rect.center(),
                    120.0 * canvas.scale,
                    Mark::Wait,
                    WAIT,
                    ON_STATE,
                );
                false
            }
            Picture::Identify => {
                let blinking = setup.identify_blinking;
                scenes::identify(&canvas, blinking, blink(now, animate && blinking));
                animate && blinking
            }
            Picture::HoldStill | Picture::Center | Picture::Lower | Picture::Raise => {
                scenes::side(language, &canvas, picture, setup.level_ok, elapsed, animate);
                animate
                    && (picture == Picture::HoldStill
                        || matches!(picture, Picture::Lower | Picture::Raise) && elapsed < 0.6)
            }
            Picture::Scan(cue) => {
                if !was_scanning {
                    self.scan = scan::Motion::default();
                }
                self.scan
                    .paint(&canvas, setup, cue, reach_angles, now, animate)
            }
            Picture::Room => {
                room::refining(&painter, rect, setup);
                false
            }
            Picture::Result => {
                if let Some(result) = &setup.result {
                    room::result(language, &painter, rect, result);
                } else {
                    room::refining(&painter, rect, setup);
                }
                false
            }
        };
        if repaint {
            ui.ctx().request_repaint_after(REPAINT);
        }
    }
}

pub(super) fn paint_room(ui: &egui::Ui, rect: Rect, room: Room, setup: &SetupView, animate: bool) {
    let now = ui.input(|input| input.time);
    let lost = super::model::tracking_lost(setup);
    let mut painter = ui.painter().clone();
    if lost {
        painter.multiply_opacity(0.55);
    }
    room::progress(&painter, rect, room, setup, blink(now, animate && !lost));
    if animate && !lost && room.next.is_some() {
        ui.ctx().request_repaint_after(REPAINT);
    }
}

pub(super) const ROOM_ASPECT: f32 = 400.0 / 338.4;
pub(super) const RECOVERY_ASPECT: f32 = 376.0 / 274.0;

pub(super) fn paint_recovery(
    language: Language,
    ui: &egui::Ui,
    rect: Rect,
    setup: &SetupView,
    animate: bool,
) {
    // The approved crop is (12, 66)..(388, 340) of the existing 400-unit side figure.
    let painter = ui.painter().with_clip_rect(rect);
    let scale = rect.height() / 274.0;
    let canvas = Canvas {
        painter: &painter,
        origin: rect.min - vec2(12.0, 66.0) * scale,
        scale,
    };
    scenes::recovery(
        language,
        &canvas,
        setup.stage == openut_runtime::setup::Stage::LowScan,
        ui.input(|input| input.time),
        animate,
    );
    if animate {
        ui.ctx().request_repaint_after(REPAINT);
    }
}

struct Canvas<'a> {
    painter: &'a Painter,
    origin: Pos2,
    scale: f32,
}

impl<'a> Canvas<'a> {
    fn square(painter: &'a Painter, rect: Rect) -> Self {
        Self {
            painter,
            origin: rect.min,
            scale: rect.width().min(rect.height()) / 400.0,
        }
    }

    fn point(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }

    fn rect(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(self.point(x, y), vec2(width, height) * self.scale)
    }

    fn path(&self, points: &[(f32, f32)], width: f32, color: Color32) {
        let points: Vec<_> = points.iter().map(|&(x, y)| self.point(x, y)).collect();
        round_line(
            self.painter,
            &points,
            Stroke::new(width * self.scale, color),
        );
    }

    fn dashed(&self, points: &[(f32, f32)], width: f32, color: Color32, dash: f32, gap: f32) {
        let points: Vec<_> = points.iter().map(|&(x, y)| self.point(x, y)).collect();
        self.painter.extend(Shape::dashed_line(
            &points,
            Stroke::new(width * self.scale, color),
            dash * self.scale,
            gap * self.scale,
        ));
    }
}

fn blink(now: f64, animate: bool) -> f32 {
    if animate {
        0.825 + 0.175 * (now as f32 * std::f32::consts::TAU / 1.6).cos()
    } else {
        1.0
    }
}

fn opacity(color: Color32, amount: f32) -> Color32 {
    color.gamma_multiply(amount.clamp(0.0, 1.0))
}

fn on_circle(center: Pos2, radius: f32, degrees: f32) -> Pos2 {
    center + Vec2::angled(degrees.to_radians()) * radius
}

fn arc_points(center: Pos2, radius: f32, start: f32, end: f32) -> Vec<Pos2> {
    let count = ((end - start).abs() / 2.0).ceil().max(1.0) as usize;
    (0..=count)
        .map(|index| {
            on_circle(
                center,
                radius,
                start + (end - start) * index as f32 / count as f32,
            )
        })
        .collect()
}

fn arc(painter: &Painter, center: Pos2, radius: f32, start: f32, end: f32, stroke: Stroke) {
    let points = arc_points(center, radius, start, end);
    for point in [points[0], points[points.len() - 1]] {
        painter.circle_filled(point, stroke.width * 0.5, stroke.color);
    }
    painter.add(Shape::line(points, stroke));
}

fn round_line(painter: &Painter, points: &[Pos2], stroke: Stroke) {
    for points in points.windows(2) {
        painter.line_segment([points[0], points[1]], stroke);
    }
    for &point in points {
        painter.circle_filled(point, stroke.width * 0.5, stroke.color);
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Ok,
    Wait,
    Fair,
    Fault,
    Check,
    Unknown,
}

fn mark(painter: &Painter, center: Pos2, size: f32, kind: Mark, color: Color32, detail: Color32) {
    let stroke = (size * 0.12).max(1.5);
    let radius = size * 0.42;
    match kind {
        Mark::Ok => {
            painter.circle_filled(center, radius, color);
        }
        Mark::Wait | Mark::Fair => {
            painter.circle_stroke(center, radius - stroke * 0.5, Stroke::new(stroke, color));
            let start = if matches!(kind, Mark::Wait) {
                90.0
            } else {
                0.0
            };
            painter.add(Shape::convex_polygon(
                arc_points(center, radius, start, start + 180.0),
                color,
                Stroke::NONE,
            ));
        }
        Mark::Fault => {
            painter.add(Shape::convex_polygon(
                vec![
                    center + vec2(0.0, -0.40) * size,
                    center + vec2(0.44, 0.40) * size,
                    center + vec2(-0.44, 0.40) * size,
                ],
                color,
                Stroke::new(size * 0.10, color),
            ));
            painter.rect_filled(
                Rect::from_min_size(center + vec2(-0.055, -0.14) * size, vec2(0.11, 0.28) * size),
                size * 0.05,
                detail,
            );
            painter.circle_filled(center + vec2(0.0, 0.25) * size, size * 0.065, detail);
        }
        Mark::Check => round_line(
            painter,
            &[
                center + vec2(-0.22, 0.02) * size,
                center + vec2(-0.06, 0.18) * size,
                center + vec2(0.24, -0.14) * size,
            ],
            Stroke::new(size * 0.10, color),
        ),
        Mark::Unknown => round_line(
            painter,
            &[
                center - vec2(size * 0.25, 0.0),
                center + vec2(size * 0.25, 0.0),
            ],
            Stroke::new(stroke, color),
        ),
    }
}
