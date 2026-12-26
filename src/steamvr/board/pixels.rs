//! Rasterize the approved calibration dashboard with local Japanese fonts.

use std::path::Path;

use crate::calib_flow::devices::{CalibrationDeviceKind, CalibrationDeviceState};
use crate::calib_flow::{CalibrationStatus, CalibrationView};
use crate::language::Language;
use crate::steamvr::font;
use crate::text::calibration;
use fontdue::Font;

use super::layout::{self, FigureEight, Rect};
use super::model::{self, Center, Mark};

#[cfg(test)]
mod tests;

pub(super) const WIDTH: u32 = layout::SCREEN.width as u32;
pub(super) const HEIGHT: u32 = layout::SCREEN.height as u32;
pub(super) const THUMBNAIL: u32 = 128;

const BG: [u8; 3] = [0x14, 0x18, 0x21];
const PANEL: [u8; 3] = [0x1c, 0x21, 0x2b];
const PANEL_2: [u8; 3] = [0x26, 0x2c, 0x38];
const LINE: [u8; 3] = [0x2f, 0x36, 0x44];
const INK: [u8; 3] = [0xec, 0xef, 0xf4];
const INK_2: [u8; 3] = [0xa2, 0xab, 0xba];
const MUTED: [u8; 3] = [0x8b, 0x94, 0xa4];
const IDLE: [u8; 3] = [0x6b, 0x75, 0x88];
const DARK_BODY: [u8; 3] = [0x25, 0x2b, 0x36];
const ON_INK: [u8; 3] = [0x10, 0x13, 0x1a];
const OK: [u8; 3] = [0x45, 0xc4, 0x86];
const WAIT: [u8; 3] = [0x4b, 0xa3, 0xff];
const FAULT: [u8; 3] = [0xff, 0x72, 0x66];
const REQUIRED: &str =
    "キャリブレーション動位置回設定重ね済終八字残秒保存結果容量確認準備片手下押描";

type Point = (f32, f32);

pub(super) struct DashboardFont {
    regular: Font,
    bold: Option<Font>,
}

impl DashboardFont {
    fn face(&self, bold: bool) -> &Font {
        if bold {
            self.bold.as_ref().unwrap_or(&self.regular)
        } else {
            &self.regular
        }
    }

    fn synthetic_bold(&self, bold: bool) -> bool {
        bold && self.bold.is_none()
    }
}

fn load_bold(path: &Path, family: &str) -> Option<Font> {
    let bytes = std::fs::read(path).ok()?;
    let face = font::load_font(&bytes, family, REQUIRED)?;
    // Do not silently use a different face from a font collection as Bold.
    face.name()
        .is_some_and(|name| name.eq_ignore_ascii_case(family))
        .then_some(face)
}

pub(super) fn system_font() -> Option<DashboardFont> {
    font_in(&font::system_fonts_dir()?)
}

pub(super) fn font_in(path: &Path) -> Option<DashboardFont> {
    [
        (
            "yugothm.ttc",
            "Yu Gothic UI",
            "yugothb.ttc",
            "Yu Gothic UI Bold",
        ),
        ("meiryo.ttc", "Meiryo", "meiryob.ttc", "Meiryo Bold"),
        ("msgothic.ttc", "MS Gothic", "", ""),
    ]
    .into_iter()
    .find_map(|(file, family, bold_file, bold_family)| {
        let bytes = std::fs::read(path.join(file)).ok()?;
        let regular = font::load_font(&bytes, family, REQUIRED)?;
        let bold = (!bold_file.is_empty())
            .then(|| load_bold(&path.join(bold_file), bold_family))
            .flatten();
        Some(DashboardFont { regular, bold })
    })
}

#[cfg(test)]
pub(super) fn load_font(bytes: &[u8], family: &str) -> Option<DashboardFont> {
    Some(DashboardFont {
        regular: font::load_font(bytes, family, REQUIRED)?,
        bold: None,
    })
}

pub(super) fn button_text_widths(
    language: Language,
    font: &DashboardFont,
    view: CalibrationView,
    pre_retry: bool,
) -> [Option<f32>; 2] {
    let screen = model::screen_for(language, view, pre_retry);
    [screen.button, screen.side]
        .map(|button| button.map(|button| text_width(font, button.label, 32.0, true)))
}

pub(super) fn hovered_buttons(
    language: Language,
    font: &DashboardFont,
    view: CalibrationView,
    pre_retry: bool,
    pointer: Option<(f32, f32)>,
) -> [bool; 2] {
    let screen = model::screen_for(language, view, pre_retry);
    let widths = button_text_widths(language, font, view, pre_retry);
    std::array::from_fn(|index| {
        [screen.button, screen.side][index]
            .zip(widths[index])
            .is_some_and(|(button, width)| {
                pointer.is_some_and(|(x, y)| {
                    layout::control_rect(width, button.filled, index == 1).contains(x, y)
                })
            })
    })
}

#[cfg(test)]
pub(super) fn button_text_width(
    language: Language,
    font: &DashboardFont,
    view: CalibrationView,
) -> Option<f32> {
    button_text_widths(language, font, view, false)[0]
}

pub(super) fn same_content(
    language: Language,
    left: CalibrationView,
    right: CalibrationView,
) -> bool {
    same_screen(language, left, false, right, false)
}

pub(super) fn same_screen(
    language: Language,
    left: CalibrationView,
    left_retry: bool,
    right: CalibrationView,
    right_retry: bool,
) -> bool {
    model::screen_for(language, left, left_retry) == model::screen_for(language, right, right_retry)
        && model::cards_for(left, left_retry) == model::cards_for(right, right_retry)
        && progress_values(left) == progress_values(right)
}

fn progress_values(view: CalibrationView) -> Option<(u8, bool, u64, u64)> {
    match view.status {
        CalibrationStatus::Collecting {
            progress,
            counting,
            counted_ms,
            remaining_s,
            ..
        } => Some((progress, counting, counted_ms, remaining_s)),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn board(
    language: Language,
    font: &DashboardFont,
    view: CalibrationView,
    frame: u64,
    interval_ms: u64,
    hovered: bool,
) -> Vec<u8> {
    board_with_controls(
        language,
        font,
        view,
        false,
        frame,
        interval_ms,
        [hovered, false],
    )
}

pub(super) fn board_with_controls(
    language: Language,
    font: &DashboardFont,
    view: CalibrationView,
    pre_retry: bool,
    frame: u64,
    interval_ms: u64,
    hovered: [bool; 2],
) -> Vec<u8> {
    let mut canvas = Canvas::new(WIDTH, HEIGHT, Some(BG));
    let screen = model::screen_for(language, view, pre_retry);
    canvas.state_mark(layout::STATUS_MARK, screen.mark, mark_color(screen.mark));
    canvas.text(font, screen.headline, layout::HEADLINE, 44.0, true, INK);
    canvas.text(font, screen.action, layout::ACTION, 30.0, false, INK_2);

    for (index, card) in model::cards_for(view, pre_retry).into_iter().enumerate() {
        let Some(rect) = layout::card_rect(index) else {
            break;
        };
        let fill = if card.outlined { PANEL_2 } else { PANEL };
        canvas.rounded(rect, 12.0, fill);
        if card.outlined {
            canvas.outline(rect, 12.0, 3.0, WAIT);
        }
        let connected = card.device.state != CalibrationDeviceState::Disconnected;
        let body = if !connected {
            DARK_BODY
        } else if card.dimmed {
            MUTED
        } else {
            INK
        };
        let detail = if connected { PANEL } else { IDLE };
        let angle = layout::rock_angle(frame, interval_ms, card.device.moving);
        let transform = Transform::new((rect.x + 48.0, rect.y + 36.0), 1.25, angle);
        match card.device.kind {
            CalibrationDeviceKind::LeftController => {
                canvas.controller(transform, true, body, detail, connected)
            }
            CalibrationDeviceKind::RightController => {
                canvas.controller(transform, false, body, detail, connected)
            }
            CalibrationDeviceKind::Tracker => canvas.tracker(transform, body, detail, connected),
        }
        let mark = Rect::new(rect.x + 36.0, rect.y + 70.0, 24.0, 24.0);
        match card.device.state {
            CalibrationDeviceState::Tracking => canvas.state_mark(mark, Mark::Ok, OK),
            CalibrationDeviceState::Waiting => canvas.state_mark(mark, Mark::Waiting, WAIT),
            CalibrationDeviceState::Fault => canvas.state_mark(mark, Mark::Fault, FAULT),
            CalibrationDeviceState::Disconnected => {
                canvas.ring((mark.x + 12.0, mark.y + 12.0), 8.64, 2.88, IDLE)
            }
        }
    }

    if screen.center != Center::None {
        canvas.rounded(layout::MIDDLE, 16.0, PANEL);
    }
    match screen.center {
        Center::Steps => {
            let count = screen.step_labels.len();
            for index in 0..count {
                if screen.highlighted_step == Some(index)
                    && let Some(rect) = layout::step_frame(index, count)
                {
                    canvas.rounded(rect, 12.0, PANEL_2);
                    canvas.outline(rect, 12.0, 3.0, WAIT);
                }
                if let Some(rect) = layout::step_picture(index, count) {
                    if index == 0 {
                        canvas.hold_picture(rect);
                    } else {
                        canvas.eight(rect, 4.5, layout::GUIDE_PHASE, true, INK_2);
                    }
                }
                if let Some(rect) = layout::step_text(index, count) {
                    canvas.centered_text(font, screen.step_labels[index], rect, 28.0, false, INK);
                }
            }
            for index in 0..count.saturating_sub(1) {
                if let Some(rect) = layout::chevron(index, count) {
                    canvas.path(
                        &[
                            (rect.x + 4.0, rect.y + 4.0),
                            (rect.x + 14.0, rect.y + 16.0),
                            (rect.x + 4.0, rect.y + 28.0),
                        ],
                        4.0,
                        IDLE,
                    );
                }
            }
        }
        Center::Figure => {
            if let CalibrationStatus::Collecting {
                progress,
                counting,
                counted_ms,
                remaining_s,
                ..
            } = view.status
            {
                canvas.eight(
                    layout::FIGURE_EIGHT,
                    6.0,
                    layout::counted_phase(counted_ms),
                    counting,
                    WAIT,
                );
                canvas.progress(language, font, progress, Some(remaining_s));
            }
        }
        Center::Progress => canvas.progress(language, font, 100, None),
        Center::None => {}
    }
    for (index, button) in [screen.button, screen.side].into_iter().enumerate() {
        let Some(button) = button else { continue };
        let hovered = hovered[index];
        let rect = layout::control_rect(
            text_width(font, button.label, 32.0, true),
            button.filled,
            index == 1,
        );
        if button.filled {
            if hovered {
                canvas.rounded_alpha(
                    Rect::new(
                        rect.x - 4.0,
                        rect.y - 4.0,
                        rect.width + 8.0,
                        rect.height + 8.0,
                    ),
                    16.0,
                    INK,
                    89,
                );
            }
            canvas.rounded(rect, 12.0, INK);
        } else {
            if hovered {
                canvas.rounded(rect, 12.0, PANEL_2);
            }
            canvas.outline(rect, 12.0, 2.0, if hovered { INK } else { IDLE });
        }
        canvas.centered_text(
            font,
            button.label,
            rect,
            32.0,
            true,
            if button.filled { ON_INK } else { INK },
        );
    }
    canvas.pixels
}

pub(super) fn thumbnail() -> Vec<u8> {
    let mut canvas = Canvas::new(THUMBNAIL, THUMBNAIL, None);
    let center = (64.0, 64.0);
    // notify.md 5.2: cut the top-right quarter from the ring, not from the
    // centre dot. The even pixel size puts both cuts on pixel boundaries.
    canvas.shape(Rect::new(0.0, 0.0, 128.0, 128.0), OK, 255, |p| {
        let radius = (p.0 - center.0).hypot(p.1 - center.1);
        let ring = if p.0 > center.0 && p.1 < center.1 {
            f32::INFINITY
        } else {
            (radius - 128.0 * 0.34).abs() - 128.0 * 0.08
        };
        ring.min(radius - 128.0 * 0.13)
    });
    canvas.pixels
}

fn mark_color(mark: Mark) -> [u8; 3] {
    match mark {
        Mark::Ok => OK,
        Mark::Waiting => WAIT,
        Mark::Fault => FAULT,
    }
}

fn text_width(font: &DashboardFont, text: &str, size: f32, bold: bool) -> f32 {
    let synthetic = font.synthetic_bold(bold);
    let font = font.face(bold);
    text.chars()
        .map(|ch| font.metrics(ch, size).advance_width)
        .sum::<f32>()
        + if synthetic { 1.0 } else { 0.0 }
}

fn text_baseline(font: &DashboardFont, size: f32, line_height: f32, bold: bool) -> f32 {
    let metrics = font.face(bold).horizontal_line_metrics(size);
    let ascent = metrics.map_or(size, |m| m.ascent);
    let descent = metrics.map_or(0.0, |m| m.descent);
    (line_height - (ascent - descent)) / 2.0 + ascent
}

fn box_distance(p: Point, rect: Rect, radius: f32) -> f32 {
    let qx = (p.0 - rect.x - rect.width / 2.0).abs() - (rect.width / 2.0 - radius);
    let qy = (p.1 - rect.y - rect.height / 2.0).abs() - (rect.height / 2.0 - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

fn segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let e = (b.0 - a.0, b.1 - a.1);
    let squared = e.0 * e.0 + e.1 * e.1;
    let t = if squared > 0.0 {
        (((p.0 - a.0) * e.0 + (p.1 - a.1) * e.1) / squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.0 - a.0 - e.0 * t).hypot(p.1 - a.1 - e.1 * t)
}

#[derive(Clone, Copy)]
struct Transform {
    center: Point,
    scale: f32,
    sin: f32,
    cos: f32,
}
impl Transform {
    fn new(center: Point, scale: f32, degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self {
            center,
            scale,
            sin,
            cos,
        }
    }
    fn point(self, p: Point) -> Point {
        let (x, y) = ((p.0 - 30.0) * self.scale, (p.1 - 24.0) * self.scale);
        (
            self.center.0 + self.cos * x - self.sin * y,
            self.center.1 + self.sin * x + self.cos * y,
        )
    }
    fn local(self, p: Point) -> Point {
        let (x, y) = (p.0 - self.center.0, p.1 - self.center.1);
        (
            (self.cos * x + self.sin * y) / self.scale + 30.0,
            (-self.sin * x + self.cos * y) / self.scale + 24.0,
        )
    }
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}
impl Canvas {
    fn new(width: u32, height: u32, background: Option<[u8; 3]>) -> Self {
        let color = background.map_or([0, 0, 0, 0], |[r, g, b]| [r, g, b, 255]);
        Self {
            width: width as usize,
            height: height as usize,
            pixels: color.repeat(width as usize * height as usize),
        }
    }
    fn shape(
        &mut self,
        bounds: Rect,
        color: [u8; 3],
        opacity: u8,
        distance: impl Fn(Point) -> f32,
    ) {
        let x0 = bounds.x.floor().max(0.0) as usize;
        let x1 = (bounds.x + bounds.width)
            .ceil()
            .max(0.0)
            .min(self.width as f32) as usize;
        let y0 = bounds.y.floor().max(0.0) as usize;
        let y1 = (bounds.y + bounds.height)
            .ceil()
            .max(0.0)
            .min(self.height as f32) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let alpha = ((0.5 - distance((x as f32 + 0.5, y as f32 + 0.5))).clamp(0.0, 1.0)
                    * f32::from(opacity))
                .round() as u8;
                self.blend(x, y, color, alpha);
            }
        }
    }
    fn rounded(&mut self, rect: Rect, radius: f32, color: [u8; 3]) {
        self.rounded_alpha(rect, radius, color, 255);
    }
    fn rounded_alpha(&mut self, rect: Rect, radius: f32, color: [u8; 3], opacity: u8) {
        self.shape(rect, color, opacity, |p| box_distance(p, rect, radius));
    }
    fn outline(&mut self, rect: Rect, radius: f32, width: f32, color: [u8; 3]) {
        self.shape(rect, color, 255, |p| {
            (box_distance(p, rect, radius) + width / 2.0).abs() - width / 2.0
        });
    }
    fn circle(&mut self, center: Point, radius: f32, color: [u8; 3]) {
        self.shape(
            Rect::new(
                center.0 - radius - 1.0,
                center.1 - radius - 1.0,
                radius * 2.0 + 2.0,
                radius * 2.0 + 2.0,
            ),
            color,
            255,
            |p| (p.0 - center.0).hypot(p.1 - center.1) - radius,
        );
    }
    fn ring(&mut self, center: Point, radius: f32, width: f32, color: [u8; 3]) {
        let outer = radius + width / 2.0 + 1.0;
        self.shape(
            Rect::new(center.0 - outer, center.1 - outer, outer * 2.0, outer * 2.0),
            color,
            255,
            |p| ((p.0 - center.0).hypot(p.1 - center.1) - radius).abs() - width / 2.0,
        );
    }
    fn path(&mut self, points: &[Point], width: f32, color: [u8; 3]) {
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let pad = width / 2.0 + 1.0;
            self.shape(
                Rect::new(
                    a.0.min(b.0) - pad,
                    a.1.min(b.1) - pad,
                    (a.0 - b.0).abs() + pad * 2.0,
                    (a.1 - b.1).abs() + pad * 2.0,
                ),
                color,
                255,
                |p| segment_distance(p, a, b) - width / 2.0,
            );
        }
    }
    fn state_mark(&mut self, rect: Rect, mark: Mark, color: [u8; 3]) {
        let s = rect.width;
        let center = (rect.x + s / 2.0, rect.y + s / 2.0);
        let r = s * 0.42;
        match mark {
            Mark::Ok => self.circle(center, r, color),
            Mark::Waiting => {
                self.ring(center, r - s * 0.06, s * 0.12, color);
                self.shape(rect, color, 255, |p| {
                    ((p.0 - center.0).hypot(p.1 - center.1) - r).max(p.0 - center.0)
                });
            }
            Mark::Fault => {
                let a = (rect.x + s * 0.5, rect.y + s * 0.1);
                let b = (rect.x + s * 0.94, rect.y + s * 0.9);
                let c = (rect.x + s * 0.06, rect.y + s * 0.9);
                self.shape(rect, color, 255, |p| {
                    let edge = segment_distance(p, a, b)
                        .min(segment_distance(p, b, c))
                        .min(segment_distance(p, c, a));
                    let cross =
                        |u: Point, v: Point| (v.0 - u.0) * (p.1 - u.1) - (v.1 - u.1) * (p.0 - u.0);
                    let inside = cross(a, b) >= 0.0 && cross(b, c) >= 0.0 && cross(c, a) >= 0.0;
                    if inside {
                        -edge - s * 0.06
                    } else {
                        edge - s * 0.06
                    }
                });
                self.rounded(
                    Rect::new(center.0 - s * 0.055, rect.y + s * 0.36, s * 0.11, s * 0.28),
                    s * 0.05,
                    ON_INK,
                );
                self.circle((center.0, rect.y + s * 0.75), s * 0.065, ON_INK);
            }
        }
    }
    fn transformed(
        &mut self,
        transform: Transform,
        bounds: Rect,
        color: [u8; 3],
        distance: impl Fn(Point) -> f32,
    ) {
        let points = [
            transform.point((bounds.x, bounds.y)),
            transform.point((bounds.x + bounds.width, bounds.y)),
            transform.point((bounds.x, bounds.y + bounds.height)),
            transform.point((bounds.x + bounds.width, bounds.y + bounds.height)),
        ];
        let x = points.iter().map(|p| p.0).fold(f32::INFINITY, f32::min) - 1.0;
        let y = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min) - 1.0;
        let right = points.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max) + 1.0;
        let bottom = points.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max) + 1.0;
        self.shape(Rect::new(x, y, right - x, bottom - y), color, 255, |p| {
            distance(transform.local(p)) * transform.scale
        });
    }
    fn tracker(&mut self, tr: Transform, body: [u8; 3], detail: [u8; 3], connected: bool) {
        let outer = Rect::new(6.0, 4.0, 48.0, 40.0);
        self.transformed(tr, outer, body, |p| box_distance(p, outer, 15.0));
        if !connected {
            self.transformed(tr, Rect::new(5.0, 3.0, 50.0, 42.0), IDLE, |p| {
                box_distance(p, outer, 15.0).abs() - 0.75
            });
        }
        let inner = Rect::new(15.0, 12.5, 30.0, 23.0);
        self.transformed(tr, inner, detail, |p| {
            box_distance(p, inner, 8.0).abs() - 1.0
        });
        for center in [(10.5, 24.0), (49.5, 24.0)] {
            self.transformed(tr, Rect::new(center.0 - 2.0, 22.0, 4.0, 4.0), detail, |p| {
                (p.0 - center.0).hypot(p.1 - center.1) - 1.8
            });
        }
    }
    fn controller(
        &mut self,
        tr: Transform,
        left: bool,
        body: [u8; 3],
        detail: [u8; 3],
        connected: bool,
    ) {
        if !connected {
            self.controller_parts(tr, left, IDLE, 3.0);
        }
        self.controller_parts(tr, left, body, 0.0);
        self.transformed(tr, Rect::new(0.0, 0.0, 60.0, 48.0), detail, |mut p| {
            if left {
                p.0 = 60.0 - p.0;
            }
            (p.0 - 25.5).hypot(p.1 - 13.5) - 3.6
        });
    }
    fn controller_parts(&mut self, tr: Transform, left: bool, color: [u8; 3], grow: f32) {
        let mut curve = Vec::with_capacity(33);
        for index in 0..=32 {
            let t = index as f32 / 32.0;
            let u = 1.0 - t;
            let x = 33.0 * u * u * u + 150.0 * u * u * t + 150.0 * u * t * t + 34.0 * t * t * t;
            let y = 6.0 * u * u * u + 18.0 * u * u * t + 120.0 * u * t * t + 45.0 * t * t * t;
            curve.push(tr.point((if left { 60.0 - x } else { x }, y)));
        }
        self.path(&curve, (4.5 + grow) * tr.scale, color);
        self.transformed(tr, Rect::new(0.0, -1.0, 60.0, 50.0), color, |mut p| {
            if left {
                p.0 = 60.0 - p.0;
            }
            let handle = Rect::new(
                21.0 - grow / 2.0,
                20.0 - grow / 2.0,
                12.0 + grow,
                27.0 + grow,
            );
            box_distance(p, handle, 6.0 + grow / 2.0)
                .min((p.0 - 27.0).hypot(p.1 - 15.0) - 11.0 - grow / 2.0)
        });
    }
    fn hold_picture(&mut self, rect: Rect) {
        let s = 1.6;
        self.controller(
            Transform::new((rect.x + 32.0 * s, rect.y + 24.0 * s), s, 0.0),
            true,
            INK,
            PANEL,
            true,
        );
        let tr = Transform::new((rect.x + 50.0 * s, rect.y + 40.0 * s), s, 0.0);
        let outer = Rect::new(6.0, 4.0, 48.0, 40.0);
        self.transformed(tr, Rect::new(3.5, 1.5, 53.0, 45.0), PANEL, |p| {
            box_distance(p, outer, 15.0) - 2.5
        });
        self.tracker(tr, INK, PANEL, true);
    }
    fn eight(&mut self, rect: Rect, line: f32, phase: f32, counting: bool, mark: [u8; 3]) {
        let curve = FigureEight::new(rect.width, rect.height, line);
        let shift = |p: Point| (rect.x + p.0, rect.y + p.1);
        self.path(
            &curve
                .points()
                .iter()
                .copied()
                .map(shift)
                .collect::<Vec<_>>(),
            line,
            IDLE,
        );
        let dot = shift(curve.at(phase));
        if counting {
            self.path(
                &curve
                    .span(phase - layout::TRAIL_LENGTH, phase)
                    .into_iter()
                    .map(shift)
                    .collect::<Vec<_>>(),
                line,
                mark,
            );
            self.circle(dot, line * 2.5, mark);
        } else {
            self.circle(dot, line * 2.5, PANEL);
            self.ring(dot, line * 2.1, line * 0.8, INK_2);
        }
    }
    fn progress(
        &mut self,
        language: Language,
        font: &DashboardFont,
        progress: u8,
        remaining: Option<u64>,
    ) {
        let p = progress.min(100);
        self.text(
            font,
            &calibration::progress(language, p),
            layout::PROGRESS,
            56.0,
            true,
            INK,
        );
        if let Some(remaining) = remaining {
            let text = calibration::remaining(language, remaining);
            let width = text_width(font, &text, 30.0, false);
            let y = layout::PROGRESS.y + text_baseline(font, 56.0, 68.0, true)
                - text_baseline(font, 30.0, 42.0, false);
            self.text(
                font,
                &text,
                Rect::new(layout::PROGRESS.x + 440.0 - width, y, width, 42.0),
                30.0,
                false,
                INK_2,
            );
        }
        self.rounded(layout::PROGRESS_BAR, 8.0, LINE);
        if p > 0 {
            self.rounded(
                Rect::new(
                    layout::PROGRESS_BAR.x,
                    layout::PROGRESS_BAR.y,
                    440.0 * f32::from(p) / 100.0,
                    16.0,
                ),
                8.0_f32.min(220.0 * f32::from(p) / 100.0),
                WAIT,
            );
        }
    }
    fn centered_text(
        &mut self,
        font: &DashboardFont,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: [u8; 3],
    ) {
        let width = text_width(font, text, size, bold);
        self.text(
            font,
            text,
            Rect::new(
                rect.x + (rect.width - width) / 2.0,
                rect.y,
                width,
                rect.height,
            ),
            size,
            bold,
            color,
        );
    }
    fn text(
        &mut self,
        font: &DashboardFont,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: [u8; 3],
    ) {
        // Fontdue supplies the face's metrics; the row's extra leading is split equally.
        let baseline = rect.y + text_baseline(font, size, rect.height, bold);
        let synthetic = font.synthetic_bold(bold);
        let font = font.face(bold);
        let mut pen = rect.x;
        for ch in text.chars() {
            let (glyph, coverage) = font.rasterize(ch, size);
            let origin_x = pen + glyph.xmin as f32;
            let origin_y = baseline - glyph.ymin as f32 - glyph.height as f32;
            for (index, alpha) in coverage.into_iter().enumerate() {
                let x = (origin_x + (index % glyph.width) as f32).round() as i32;
                let y = (origin_y + (index / glyph.width) as f32).round() as i32;
                if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) {
                    self.blend(x, y, color, alpha);
                    if synthetic {
                        self.blend(x + 1, y, color, alpha);
                    }
                }
            }
            pen += glyph.advance_width;
        }
    }
    fn blend(&mut self, x: usize, y: usize, color: [u8; 3], alpha: u8) {
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let index = (y * self.width + x) * 4;
        let a = u32::from(alpha);
        let old = u32::from(self.pixels[index + 3]);
        let out = a + (old * (255 - a) + 127) / 255;
        for (output, input) in self.pixels[index..index + 3].iter_mut().zip(color) {
            *output =
                ((u32::from(input) * a + u32::from(*output) * old * (255 - a) / 255 + out / 2)
                    / out) as u8;
        }
        self.pixels[index + 3] = out as u8;
    }
}
