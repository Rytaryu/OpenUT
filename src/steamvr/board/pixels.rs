//! Rasterize the provisional board with fonts installed on the local system.

use std::path::Path;

use crate::calib_flow::{CalibrationFailure, CalibrationHint, CalibrationStatus, CalibrationView};
use crate::steamvr::font;
use fontdue::Font;
use fontdue::layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle};

use super::BoardAction;

pub(super) const WIDTH: u32 = 736;
pub(super) const HEIGHT: u32 = 384;
pub(super) const THUMBNAIL: u32 = 128;

const BACKGROUND: [u8; 3] = [19, 26, 39];
const PANEL: [u8; 3] = [31, 44, 64];
const TEXT: [u8; 3] = [244, 248, 252];
const SECONDARY: [u8; 3] = [187, 204, 223];
const HIGHLIGHT: [u8; 3] = [117, 231, 210];
const INK: [u8; 3] = [14, 35, 43];
const REQUIRED: &str = "キャリブレーション動位置回設定重ね済終八字残秒";

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

const BUTTON: Rect = Rect {
    x: 32,
    y: 304,
    width: 288,
    height: 55,
};

pub(super) fn button_contains(x: f32, y: f32) -> bool {
    (BUTTON.x as f32..(BUTTON.x + BUTTON.width) as f32).contains(&x)
        && (BUTTON.y as f32..(BUTTON.y + BUTTON.height) as f32).contains(&y)
}

pub(super) fn system_font() -> Option<Font> {
    font_in(&font::system_fonts_dir()?)
}

pub(super) fn font_in(path: &Path) -> Option<Font> {
    font::read_font(path, REQUIRED)
}

#[cfg(test)]
pub(super) fn load_font(bytes: &[u8], family: &str) -> Option<Font> {
    font::load_font(bytes, family, REQUIRED)
}

pub(super) fn same_content(left: CalibrationView, right: CalibrationView) -> bool {
    status_text(left) == status_text(right)
        && progress_text_values(left) == progress_text_values(right)
        && show_recalibration_notice(left) == show_recalibration_notice(right)
        && BoardAction::for_view(left) == BoardAction::for_view(right)
        && left.devices == right.devices
        && left.pair == right.pair
        && left.start == right.start
}

fn progress_text_values(view: CalibrationView) -> Option<(u8, Option<u64>)> {
    match view.status {
        CalibrationStatus::Collecting {
            progress,
            remaining_s,
            ..
        } => Some((progress, Some(remaining_s))),
        CalibrationStatus::Saving => Some((100, None)),
        _ => None,
    }
}

fn show_recalibration_notice(view: CalibrationView) -> bool {
    view.needs_recalibration && matches!(view.status, CalibrationStatus::Failed(_))
}

pub(super) fn board(font: &Font, view: CalibrationView) -> Vec<u8> {
    let mut canvas = Canvas::new(WIDTH, HEIGHT);
    canvas.text(
        font,
        "OpenUT  /  キャリブレーション",
        32.0,
        22.0,
        23.0,
        SECONDARY,
    );

    let (heading, detail) = status_text(view);
    canvas.text(font, heading, 32.0, 75.0, 33.0, TEXT);
    let detail_size = if view.has_calibration
        && matches!(
            view.status,
            CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        ) {
        20.0
    } else {
        24.0
    };
    canvas.text(font, detail, 32.0, 136.0, detail_size, SECONDARY);

    if let Some((progress, remaining)) = progress_text_values(view) {
        let progress = match remaining {
            Some(remaining) => format!("{progress}%    残り {remaining} 秒"),
            None => format!("{progress}%"),
        };
        canvas.text(font, &progress, 32.0, 224.0, 20.0, TEXT);
    } else if show_recalibration_notice(view) {
        canvas.text(
            font,
            "もう一度キャリブレーションしてください。",
            32.0,
            232.0,
            20.0,
            TEXT,
        );
    }

    let Some(action) = BoardAction::for_view(view) else {
        return canvas.pixels;
    };
    let (label, fill, text) = match action {
        BoardAction::Start => ("始める", HIGHLIGHT, INK),
        BoardAction::Cancel => ("やめる", PANEL, TEXT),
        BoardAction::RetrySave => ("もう一度保存する", HIGHLIGHT, INK),
    };
    canvas.fill(BUTTON, fill);
    canvas.text(
        font,
        label,
        (BUTTON.x + 20) as f32,
        (BUTTON.y + 9) as f32,
        24.0,
        text,
    );
    canvas.pixels
}

pub(super) fn thumbnail(font: &Font) -> Vec<u8> {
    let mut canvas = Canvas::new(THUMBNAIL, THUMBNAIL);
    canvas.fill(
        Rect {
            x: 19,
            y: 28,
            width: 90,
            height: 5,
        },
        HIGHLIGHT,
    );
    canvas.text(font, "OpenUT", 18.0, 54.0, 23.0, TEXT);
    canvas.pixels
}

pub(super) fn status_text(view: CalibrationView) -> (&'static str, &'static str) {
    match view.status {
        CalibrationStatus::Needed => (
            "キャリブレーションが必要です",
            "トラッカーとコントローラーを用意してください。",
        ),
        CalibrationStatus::Calibrated => (
            "キャリブレーション済み",
            "室内の位置がずれたときは、もう一度行ってください。",
        ),
        CalibrationStatus::Collecting { hint, .. } => (
            "キャリブレーション中です",
            match hint {
                Some(CalibrationHint::Small) => DRAW_LARGER,
                Some(CalibrationHint::Apart) => MOVE_TOGETHER,
                None => DRAW_FIGURE_EIGHT,
            },
        ),
        CalibrationStatus::Saving => ("キャリブレーション中です", "そのまま待ってください"),
        CalibrationStatus::Completed { .. } => (
            "キャリブレーションが終わりました",
            "ダッシュボードを閉じて、トラッカーの位置を確かめてください。",
        ),
        CalibrationStatus::Failed(CalibrationFailure::SaveFailed) => (
            "結果を保存できませんでした",
            if view.has_calibration {
                "前の結果を使っています。空き容量を確かめて、もう一度保存してください"
            } else {
                "空き容量を確かめて、もう一度保存してください"
            },
        ),
        CalibrationStatus::Failed(reason) => {
            ("キャリブレーションできませんでした", failure_text(reason))
        }
        CalibrationStatus::NeedsRecalibration => (
            "キャリブレーションをやり直してください",
            "SteamVR の位置が変わりました。",
        ),
    }
}

const DRAW_FIGURE_EIGHT: &str = "ゆっくり八の字を描いてください";
const DRAW_LARGER: &str = "もっと大きく八の字を描いてください";
const MOVE_TOGETHER: &str = "トラッカーとコントローラーを重ねたまま動かしてください";

fn failure_text(reason: CalibrationFailure) -> &'static str {
    match reason {
        CalibrationFailure::NoMotion => DRAW_FIGURE_EIGHT,
        CalibrationFailure::Small => DRAW_LARGER,
        CalibrationFailure::Uncorrelated | CalibrationFailure::ScaleOutOfRange => MOVE_TOGETHER,
        CalibrationFailure::GripSlipped => {
            "トラッカーとコントローラーがずれないように持ってください"
        }
        CalibrationFailure::AxisMismatch => "もう一度やり直してください",
        CalibrationFailure::AxisConflict => {
            "もう一度やり直して、また失敗したら、問題を報告してください"
        }
        CalibrationFailure::SpaceChanged => "プレイエリアを変えずに、もう一度やり直してください",
        CalibrationFailure::SpaceUnavailable => "SteamVRを起動し直してください",
        CalibrationFailure::SaveFailed => "OpenUTを起動し直してください",
    }
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        let width = width as usize;
        let height = height as usize;
        let [r, g, b] = BACKGROUND;
        Self {
            width,
            height,
            pixels: [r, g, b, 255].repeat(width * height),
        }
    }

    fn fill(&mut self, rect: Rect, color: [u8; 3]) {
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                self.blend(x as usize, y as usize, color, 255);
            }
        }
    }

    fn text(&mut self, font: &Font, text: &str, x: f32, y: f32, size: f32, color: [u8; 3]) {
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x,
            y,
            max_width: Some(self.width as f32 - x - 28.0),
            ..LayoutSettings::default()
        });
        layout.append(&[font], &TextStyle::new(text, size, 0));
        // Layout uses control characters to position lines. They have no raster.
        for glyph in layout
            .glyphs()
            .iter()
            .filter(|glyph| !glyph.parent.is_control())
        {
            let (metrics, coverage) = font.rasterize_config(glyph.key);
            if metrics.width == 0 {
                continue;
            }
            for (index, alpha) in coverage.into_iter().enumerate() {
                let x = glyph.x as i32 + (index % metrics.width) as i32;
                let y = glyph.y as i32 + (index / metrics.width) as i32;
                if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) {
                    self.blend(x, y, color, alpha);
                }
            }
        }
    }

    fn blend(&mut self, x: usize, y: usize, color: [u8; 3], alpha: u8) {
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let index = (y * self.width + x) * 4;
        let alpha = u16::from(alpha);
        for (output, input) in self.pixels[index..index + 3].iter_mut().zip(color) {
            *output = ((u16::from(input) * alpha + u16::from(*output) * (255 - alpha)) / 255) as u8;
        }
    }
}
