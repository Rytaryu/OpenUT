//! Rasterize the SteamVR notice with a caller-provided Japanese font.

use std::collections::BTreeMap;
use std::io;

use fontdue::{Font, Metrics};

pub(super) const REQUIRED: &str = concat!(
    "トラッカー★マークの電池が少なくなっています（…残り%）充電してくださいほか件",
    "プレイエリアが変わったので、キャリブレーションをやり直してください",
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-"
);

const WIDTH: usize = 1120;
const TEXT_X: usize = 136;
const TEXT_WIDTH: usize = 932;
const TOP: usize = 40;
const BOTTOM: usize = 44;
const HEADLINE_SIZE: f32 = 52.0;
const HEADLINE_LINE: usize = 66;
const ACTION_SIZE: f32 = 44.0;
const ACTION_LINE: usize = 60;
const ACTION_GAP: usize = 8;
const BLOCK_GAP: usize = 36;
const PANEL: [u8; 4] = [0x1e, 0x22, 0x28, 240];
const HEADLINE_INK: [u8; 3] = [0xf3, 0xf6, 0xfa];
const ACTION_INK: [u8; 3] = [0xc3, 0xce, 0xdc];
const FAULT: [u8; 3] = [0xff, 0x72, 0x66];
const WAIT: [u8; 3] = [0x4b, 0xa3, 0xff];
const NO_START: &str = "、。，．）」』ー…ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮ";

#[derive(Debug)]
pub(super) struct Image {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgba: Vec<u8>,
}

pub(super) struct NoticeFont {
    full: RasterSize,
    half: RasterSize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NoticeKind {
    Battery { percent: Option<u8> },
    Recalibration,
}

pub(super) struct NoticeBlock<'a> {
    pub(super) kind: NoticeKind,
    pub(super) headline: &'a [&'a str],
    pub(super) action: &'a [&'a str],
}

impl NoticeFont {
    pub(super) fn new(font: Font) -> Self {
        // Retain only the glyphs the notices can display. A parsed
        // Japanese face can otherwise keep tens of thousands of glyphs resident.
        Self {
            full: RasterSize::new(&font, 1.0),
            half: RasterSize::new(&font, 0.5),
        }
    }
}

struct RasterSize {
    headline: RasterFont,
    action: RasterFont,
}

impl RasterSize {
    fn new(font: &Font, scale: f32) -> Self {
        Self {
            headline: RasterFont::new(font, HEADLINE_SIZE * scale),
            action: RasterFont::new(font, ACTION_SIZE * scale),
        }
    }
}

struct RasterFont {
    glyphs: BTreeMap<char, (Metrics, Vec<u8>)>,
    missing: (Metrics, Vec<u8>),
    baseline_offset: f32,
}

impl RasterFont {
    fn new(font: &Font, size: f32) -> Self {
        let mut glyphs = BTreeMap::new();
        for character in REQUIRED.chars() {
            glyphs
                .entry(character)
                .or_insert_with(|| font.rasterize(character, size));
        }
        Self {
            glyphs,
            missing: font.rasterize_indexed(0, size),
            baseline_offset: font
                .horizontal_line_metrics(size)
                .map_or(size, |metrics| metrics.ascent + metrics.descent)
                / 2.0,
        }
    }

    fn glyph(&self, character: char) -> &(Metrics, Vec<u8>) {
        self.glyphs.get(&character).unwrap_or(&self.missing)
    }
}

#[cfg(test)]
pub(super) fn render(
    font: Option<&NoticeFont>,
    headline: &[&str],
    action: &[&str],
    half_size: bool,
) -> io::Result<Image> {
    render_blocks(
        font,
        &[NoticeBlock {
            kind: NoticeKind::Battery { percent: None },
            headline,
            action,
        }],
        half_size,
    )
}

pub(super) fn render_blocks(
    font: Option<&NoticeFont>,
    blocks: &[NoticeBlock<'_>],
    half_size: bool,
) -> io::Result<Image> {
    let font =
        font.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Japanese font missing"))?;
    let divisor = if half_size { 2 } else { 1 };
    let scale = 1.0 / divisor as f32;
    let font = if half_size { &font.half } else { &font.full };
    let text_width = TEXT_WIDTH as f32 * scale;
    if blocks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SteamVR notice is empty",
        ));
    }
    let mut layouts = Vec::with_capacity(blocks.len());
    let mut top = TOP;
    for block in blocks {
        let headlines = wrap(block.headline, text_width, |c| {
            font.headline.glyph(c).0.advance_width
        });
        if headlines.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SteamVR notice headline is empty",
            ));
        }
        let actions = wrap(block.action, text_width, |c| {
            font.action.glyph(c).0.advance_width
        });
        let headline_height = HEADLINE_LINE.checked_mul(headlines.len());
        let action_height = if actions.is_empty() {
            Some(0)
        } else {
            ACTION_LINE
                .checked_mul(actions.len())
                .and_then(|h| h.checked_add(ACTION_GAP))
        };
        let height = headline_height
            .zip(action_height)
            .and_then(|(h, a)| h.checked_add(a))
            .ok_or_else(|| io::Error::other("SteamVR notice image is too tall"))?;
        layouts.push((block.kind, top, headlines, actions));
        top = top
            .checked_add(height)
            .and_then(|v| v.checked_add(BLOCK_GAP))
            .ok_or_else(|| io::Error::other("SteamVR notice image is too tall"))?;
    }
    let height = top
        .checked_sub(BLOCK_GAP)
        .and_then(|v| v.checked_add(BOTTOM))
        .ok_or_else(|| io::Error::other("SteamVR notice image is too tall"))?
        .div_ceil(divisor);
    let mut image = Image::panel(WIDTH / divisor, height, scale)?;
    for (kind, top, headlines, actions) in layouts {
        image.notice_mark(kind, top, scale);
        image.draw_text(
            TextStyle {
                face: &font.headline,
                color: HEADLINE_INK,
                weight_offset: 2 / divisor,
            },
            &headlines,
            top,
            HEADLINE_LINE,
            scale,
        );
        image.draw_text(
            TextStyle {
                face: &font.action,
                color: ACTION_INK,
                weight_offset: 0,
            },
            &actions,
            top + HEADLINE_LINE * headlines.len() + ACTION_GAP,
            ACTION_LINE,
            scale,
        );
    }
    Ok(image)
}

fn wrap(phrases: &[&str], width: f32, advance: impl Fn(char) -> f32) -> Vec<String> {
    let measure = |text: &str| text.chars().map(&advance).sum::<f32>();
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0.0;
    for phrase in phrases {
        let phrase_width = measure(phrase);
        if used + phrase_width <= width {
            line.push_str(phrase);
            used += phrase_width;
        } else if phrase_width <= width {
            lines.push(std::mem::take(&mut line));
            line.push_str(phrase);
            used = phrase_width;
        } else {
            for (index, character) in phrase.char_indices() {
                let advance_width = advance(character);
                if !line.is_empty() && used + advance_width > width {
                    let next = &phrase[index..];
                    let split = carry_start(&line, next, width, &measure);
                    let split = if measure(&line[split..]) + advance_width <= width {
                        split
                    } else {
                        line.len()
                    };
                    let carry = line.split_off(split);
                    lines.push(std::mem::replace(&mut line, carry));
                    used = measure(&line);
                }
                line.push(character);
                used += advance_width;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn serial_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '-'
}

fn carry_start(line: &str, next: &str, width: f32, measure: &impl Fn(&str) -> f32) -> usize {
    let trailing = line.trim_end_matches(serial_character).len();
    let leading = next.len() - next.trim_start_matches(serial_character).len();
    let mut split = line.len();
    if leading > 0 && trailing > 0 && trailing < line.len() {
        let run_width = measure(&line[trailing..]) + measure(&next[..leading]);
        if run_width <= width {
            split = trailing;
        }
    }
    while line[split..]
        .chars()
        .chain(next.chars())
        .next()
        .is_some_and(|character| NO_START.contains(character))
    {
        let Some((index, _)) = line[..split].char_indices().next_back() else {
            break;
        };
        if index == 0 {
            break;
        }
        split = index;
    }
    split
}

struct TextStyle<'a> {
    face: &'a RasterFont,
    color: [u8; 3],
    weight_offset: usize,
}

impl Image {
    fn panel(width: usize, height: usize, scale: f32) -> io::Result<Self> {
        let byte_count = (width * 4)
            .checked_mul(height)
            .ok_or_else(|| io::Error::other("SteamVR notice image is too large"))?;
        let height_u32 = u32::try_from(height)
            .map_err(|_| io::Error::other("SteamVR notice image is too tall"))?;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(byte_count)
            .map_err(io::Error::other)?;
        rgba.resize(byte_count, 0);
        let mut edge = PANEL;
        blend(&mut edge, [255; 3], 36);
        let thickness = 2.0 * scale;
        let radius = 24.0 * scale;
        let width_px = width as f32;
        for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
            let y = y as f32 + 0.5;
            let outer = corner_inset(y, height as f32, radius, 0.0);
            let inner = corner_inset(y, height as f32, radius, thickness);
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = x as f32 + 0.5;
                if x >= outer && x <= width_px - outer {
                    *pixel = if x >= inner && x <= width_px - inner {
                        PANEL
                    } else {
                        edge
                    };
                }
            }
        }
        Ok(Self {
            width: width as u32,
            height: height_u32,
            rgba,
        })
    }

    fn notice_mark(&mut self, kind: NoticeKind, block_top: usize, scale: f32) {
        let size = 64.0 * scale;
        let left = 44.0 * scale;
        let top = (block_top as f32 + 1.0) * scale;
        let curve = (kind == NoticeKind::Recalibration).then(EightCurve::new);
        for y in top.floor() as usize..(top + size).ceil() as usize {
            for x in left.floor() as usize..(left + size).ceil() as usize {
                let p = (
                    (x as f32 + 0.5 - left) / size,
                    (y as f32 + 0.5 - top) / size,
                );
                let mut paint = |distance: f32, color: [u8; 3]| {
                    let alpha = ((0.5 - distance * size).clamp(0.0, 1.0) * 255.0).round() as u8;
                    self.blend_glyph_pixel(x as i32, y as i32, color, alpha);
                };
                match kind {
                    NoticeKind::Battery { percent } => {
                        let body = rounded_box(p, (0.08, 0.29, 0.76, 0.42), 0.10).abs() - 0.04;
                        let terminal = rounded_box(p, (0.89, 0.39, 0.08, 0.22), 0.03);
                        paint(body.min(terminal), HEADLINE_INK);
                        let width =
                            (0.58 * f32::from(percent.unwrap_or(0).min(100)) / 100.0).max(0.12);
                        paint(rounded_box(p, (0.17, 0.38, width, 0.24), 0.03), FAULT);
                    }
                    NoticeKind::Recalibration => {
                        if let Some(curve) = &curve {
                            paint(path_distance(p, &curve.points) - 0.04, HEADLINE_INK);
                            paint(path_distance(p, &curve.trail) - 0.04, WAIT);
                            paint((p.0 - curve.dot.0).hypot(p.1 - curve.dot.1) - 0.12, WAIT);
                        }
                    }
                }
            }
        }
    }

    fn draw_text(
        &mut self,
        style: TextStyle<'_>,
        lines: &[String],
        top: usize,
        line_height: usize,
        scale: f32,
    ) {
        for (row, line) in lines.iter().enumerate() {
            let center_y = (top as f32 + (row as f32 + 0.5) * line_height as f32) * scale;
            let baseline = (center_y + style.face.baseline_offset).round() as i32;
            let mut column = TEXT_X as f32 * scale;
            for character in line.chars() {
                let (glyph, coverage) = style.face.glyph(character);
                let left = column.round() as i32 + glyph.xmin;
                let top = baseline - glyph.ymin - glyph.height as i32;
                for (index, &alpha) in coverage.iter().enumerate() {
                    let x = left + (index % glyph.width) as i32;
                    let y = top + (index / glyph.width) as i32;
                    self.blend_glyph_pixel(x, y, style.color, alpha);
                    if style.weight_offset > 0 {
                        self.blend_glyph_pixel(
                            x + style.weight_offset as i32,
                            y,
                            style.color,
                            alpha,
                        );
                    }
                }
                column += glyph.advance_width;
            }
        }
    }

    fn blend_glyph_pixel(&mut self, x: i32, y: i32, color: [u8; 3], alpha: u8) {
        if alpha == 0 || x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let index = (y as usize * self.width as usize + x as usize) * 4;
        blend(&mut self.rgba[index..index + 4], color, alpha);
    }
}

type Point = (f32, f32);

struct EightCurve {
    points: Vec<Point>,
    trail: Vec<Point>,
    dot: Point,
}

impl EightCurve {
    fn new() -> Self {
        // Arc fractions start at the crossing and advance towards the upper left.
        const SEGMENTS: usize = 240;
        let mut points: Vec<Point> = Vec::with_capacity(SEGMENTS + 1);
        let mut lengths = Vec::with_capacity(SEGMENTS + 1);
        let mut length = 0.0;
        for index in 0..=SEGMENTS {
            let t = std::f32::consts::FRAC_PI_2
                + std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
            let (sin, cos) = t.sin_cos();
            let divisor = 1.0 + sin * sin;
            let point = (0.5 + 0.46 * cos / divisor, 0.5 + 0.46 * sin * cos / divisor);
            if let Some(&(x, y)) = points.last() {
                length += (point.0 - x).hypot(point.1 - y);
            }
            points.push(point);
            lengths.push(length);
        }
        let at = |fraction: f32| {
            let distance = fraction * length;
            let index = lengths
                .partition_point(|&value| value < distance)
                .clamp(1, SEGMENTS);
            let before = points[index - 1];
            let after = points[index];
            let part = (distance - lengths[index - 1]) / (lengths[index] - lengths[index - 1]);
            (
                before.0 + part * (after.0 - before.0),
                before.1 + part * (after.1 - before.1),
            )
        };
        let dot = at(0.16);
        let mut trail = vec![at(0.04)];
        trail.extend(
            points
                .iter()
                .zip(&lengths)
                .filter_map(|(&point, &distance)| {
                    (distance > 0.04 * length && distance < 0.16 * length).then_some(point)
                }),
        );
        trail.push(dot);
        Self { points, trail, dot }
    }
}

fn path_distance(p: Point, points: &[Point]) -> f32 {
    points
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let ab = (b.0 - a.0, b.1 - a.1);
            let squared = ab.0 * ab.0 + ab.1 * ab.1;
            let t = if squared > 0.0 {
                (((p.0 - a.0) * ab.0 + (p.1 - a.1) * ab.1) / squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (p.0 - a.0 - t * ab.0).hypot(p.1 - a.1 - t * ab.1)
        })
        .fold(f32::INFINITY, f32::min)
}

fn rounded_box(p: Point, (x, y, width, height): (f32, f32, f32, f32), radius: f32) -> f32 {
    let qx = (p.0 - x - width / 2.0).abs() - (width / 2.0 - radius);
    let qy = (p.1 - y - height / 2.0).abs() - (height / 2.0 - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

fn corner_inset(y: f32, height: f32, radius: f32, border: f32) -> f32 {
    if y < border || y > height - border {
        return f32::INFINITY;
    }
    let dy = (radius - y).max(y - (height - radius)).max(0.0);
    let inner_radius = radius - border;
    radius - (inner_radius * inner_radius - dy * dy).max(0.0).sqrt()
}

fn blend(pixel: &mut [u8], color: [u8; 3], alpha: u8) {
    let front = u32::from(alpha) * 255;
    let back = u32::from(pixel[3]) * (255 - u32::from(alpha));
    let total = front + back;
    if total == 0 {
        return;
    }
    for (channel, color) in pixel[..3].iter_mut().zip(color) {
        *channel =
            ((u32::from(color) * front + u32::from(*channel) * back + total / 2) / total) as u8;
    }
    pixel[3] = ((total + 127) / 255) as u8;
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::steamvr::font;

    #[test]
    fn missing_or_invalid_font_is_rejected() {
        assert!(font::load_font(b"not a font", "Yu Gothic UI", REQUIRED).is_none());
        let error = render(None, &["電池"], &[], false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn wraps_phrases_serial_runs_and_japanese_punctuation() {
        let advance = |_| 1.0;
        assert_eq!(
            wrap(&["電池が", "少ない"], 4.0, advance),
            ["電池が", "少ない"]
        );
        assert_eq!(
            wrap(&["電池の残り、少ない"], 5.0, advance),
            ["電池の残", "り、少ない"]
        );
        assert_eq!(
            wrap(&["残りはAB-12です"], 5.0, advance),
            ["残りは", "AB-12", "です"]
        );
        assert_eq!(wrap(&["WXYZ-01234"], 4.0, advance), ["WXYZ", "-012", "34"]);
    }

    fn layout_font() -> NoticeFont {
        fn face(advance_width: f32) -> RasterFont {
            RasterFont {
                glyphs: REQUIRED
                    .chars()
                    .map(|c| {
                        (
                            c,
                            (
                                Metrics {
                                    advance_width,
                                    ..Metrics::default()
                                },
                                Vec::new(),
                            ),
                        )
                    })
                    .collect(),
                missing: (
                    Metrics {
                        advance_width,
                        ..Metrics::default()
                    },
                    Vec::new(),
                ),
                baseline_offset: 0.0,
            }
        }
        NoticeFont {
            full: RasterSize {
                headline: face(26.0),
                action: face(22.0),
            },
            half: RasterSize {
                headline: face(13.0),
                action: face(11.0),
            },
        }
    }

    fn pixel(image: &Image, x: usize, y: usize) -> [u8; 4] {
        let index = (y * image.width as usize + x) * 4;
        image.rgba[index..index + 4].try_into().unwrap()
    }

    fn color_count(image: &Image, color: [u8; 3], top: usize, bottom: usize) -> usize {
        let width = image.width as usize;
        image.rgba[top * width * 4..bottom * width * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[..3] == color)
            .count()
    }

    #[test]
    fn recalibration_and_compound_layout_use_the_approved_full_and_half_geometry() {
        let font = layout_font();
        let recalibration = NoticeBlock {
            kind: NoticeKind::Recalibration,
            headline: &["プレイエリアが", "変わったので、"],
            action: &["キャリブレーションを", "やり直してください"],
        };
        let battery = NoticeBlock {
            kind: NoticeKind::Battery { percent: Some(18) },
            headline: &["電池"],
            action: &["充電してください"],
        };
        for (half, width, height, compound_height, first_end, second_top) in [
            (false, 1120, 218, 388, 174, 210),
            (true, 560, 109, 194, 87, 105),
        ] {
            let single =
                render_blocks(Some(&font), &[NoticeBlock { ..recalibration }], half).unwrap();
            assert_eq!((single.width, single.height), (width, height));
            let image = render_blocks(
                Some(&font),
                &[NoticeBlock { ..recalibration }, NoticeBlock { ..battery }],
                half,
            )
            .unwrap();
            assert_eq!((image.width, image.height), (width, compound_height));
            assert_eq!(
                image.rgba.len(),
                width as usize * compound_height as usize * 4
            );
            assert!(color_count(&image, WAIT, 0, first_end) > 0);
            assert_eq!(
                color_count(&image, WAIT, second_top, compound_height as usize),
                0
            );
            assert!(color_count(&image, FAULT, second_top, compound_height as usize) > 0);
            let x = if half { 22 } else { 44 };
            for y in first_end..second_top {
                assert_eq!(pixel(&image, x, y), PANEL, "gap at {x},{y}");
            }
        }
    }

    #[test]
    fn battery_and_eight_icons_have_distinct_shapes_and_state_colors() {
        for (half, divisor) in [(false, 1), (true, 2)] {
            let font = layout_font();
            let battery = render_blocks(
                Some(&font),
                &[NoticeBlock {
                    kind: NoticeKind::Battery { percent: Some(18) },
                    headline: &["電池"],
                    action: &[],
                }],
                half,
            )
            .unwrap();
            let eight = render_blocks(
                Some(&font),
                &[NoticeBlock {
                    kind: NoticeKind::Recalibration,
                    headline: &["プレイエリア"],
                    action: &[],
                }],
                half,
            )
            .unwrap();
            assert!(color_count(&battery, FAULT, 0, battery.height as usize) > 0);
            assert_eq!(color_count(&battery, WAIT, 0, battery.height as usize), 0);
            assert!(color_count(&eight, WAIT, 0, eight.height as usize) > 0);
            assert_eq!(color_count(&eight, FAULT, 0, eight.height as usize), 0);
            // The battery terminal is present; only the eight crosses its centre.
            assert_eq!(
                pixel(&battery, 103 / divisor, 73 / divisor)[..3],
                HEADLINE_INK
            );
            assert_eq!(pixel(&battery, 76 / divisor, 73 / divisor), PANEL);
            assert_eq!(pixel(&eight, 76 / divisor, 73 / divisor)[..3], HEADLINE_INK);
            // Both marks are contained in the approved 64 px icon box.
            for y in 0..battery.height as usize {
                for x in 0..battery.width as usize {
                    if pixel(&battery, x, y)[..3] == FAULT || pixel(&eight, x, y)[..3] == WAIT {
                        assert!(x >= 44 / divisor && x < 108 / divisor);
                        assert!(y >= 40 / divisor && y <= 106 / divisor);
                    }
                }
            }
        }
    }

    #[test]
    fn battery_level_controls_the_fill_but_zero_still_has_a_visible_warning() {
        let font = layout_font();
        let mut counts = Vec::new();
        for percent in [0, 18, 80, 100, 255] {
            let image = render_blocks(
                Some(&font),
                &[NoticeBlock {
                    kind: NoticeKind::Battery {
                        percent: Some(percent),
                    },
                    headline: &["電池"],
                    action: &[],
                }],
                false,
            )
            .unwrap();
            counts.push(color_count(&image, FAULT, 0, image.height as usize));
        }
        assert!(counts[0] > 0);
        assert_eq!(counts[0], counts[1]);
        assert!(counts[2] > 3 * counts[0]);
        assert!(counts[3] > counts[2]);
        assert_eq!(counts[3], counts[4]);
    }

    #[test]
    fn figure_eight_dot_and_trail_follow_arc_length_from_the_upper_left_crossing() {
        let curve = EightCurve::new();
        assert_eq!(curve.points.len(), 241);
        assert!((curve.points[0].0 - 0.5).abs() < 1e-6);
        assert!((curve.points[0].1 - 0.5).abs() < 1e-6);
        assert!(curve.points[1].0 < 0.5 && curve.points[1].1 < 0.5);
        assert!(curve.dot.0 < 0.5 && curve.dot.1 < 0.5);
        assert_eq!(curve.trail.last(), Some(&curve.dot));
        let total: f32 = curve
            .points
            .windows(2)
            .map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1))
            .sum();
        let trail: f32 = curve
            .trail
            .windows(2)
            .map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1))
            .sum();
        assert!((trail / total - 0.12).abs() < 1e-5);
        let left = curve
            .points
            .iter()
            .map(|p| p.0)
            .fold(f32::INFINITY, f32::min);
        let right = curve
            .points
            .iter()
            .map(|p| p.0)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((left - 0.04).abs() < 1e-6 && (right - 0.96).abs() < 1e-6);
    }

    #[test]
    fn panel_border_and_rounding_match_the_new_frame_at_both_sizes() {
        for (scale, width, height, border, radius) in
            [(1.0, 1120, 218, 2, 24), (0.5, 560, 109, 1, 12)]
        {
            let image = Image::panel(width, height, scale).unwrap();
            assert_eq!(pixel(&image, 0, 0), [0; 4]);
            assert_ne!(pixel(&image, width / 2, border - 1), PANEL);
            assert_eq!(pixel(&image, width / 2, border), PANEL);
            assert_ne!(pixel(&image, 0, radius / 2), PANEL);
            assert_eq!(pixel(&image, radius, radius), PANEL);
        }
    }

    #[test]
    fn notice_glyph_cache_covers_the_approved_recalibration_copy() {
        for character in
            "プレイエリアが変わったので、キャリブレーションをやり直してください".chars()
        {
            assert!(REQUIRED.contains(character), "{character}");
        }
        let font = layout_font();
        assert_eq!(
            render_blocks(Some(&font), &[], false).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            render_blocks(
                Some(&font),
                &[NoticeBlock {
                    kind: NoticeKind::Recalibration,
                    headline: &[],
                    action: &["操作"],
                }],
                false
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn renders_full_and_half_size_and_wraps_a_long_headline() {
        let font = font::system_fonts_dir()
            .and_then(|path| font::read_font(&path, REQUIRED))
            .or_else(|| {
                let bytes =
                    fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc").ok()?;
                font::load_font(&bytes, "Noto Sans CJK JP", REQUIRED)
            });
        let Some(font) = font else {
            eprintln!("skipped notice raster test because no local Japanese font is available");
            return;
        };
        let font = NoticeFont::new(font);
        let mut coverage_bytes = 0;
        for face in [
            &font.full.headline,
            &font.full.action,
            &font.half.headline,
            &font.half.action,
        ] {
            assert!(
                face.glyphs
                    .keys()
                    .all(|&character| REQUIRED.contains(character))
            );
            coverage_bytes += face
                .glyphs
                .values()
                .map(|(_, coverage)| coverage.len())
                .sum::<usize>();
        }
        assert!(coverage_bytes > 0 && coverage_bytes < 2 * 1024 * 1024);
        assert_eq!(
            render(Some(&font), &[], &[], false).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        for (half_size, width, height) in [(false, 1120, 218), (true, 560, 109)] {
            let image = render(Some(&font), &["電池"], &["充電してください"], half_size).unwrap();
            assert_eq!((image.width, image.height), (width, height));
            assert_eq!(image.rgba.len(), (width * height * 4) as usize);
            assert_eq!(&image.rgba[..4], &[0; 4]);
            assert!(
                image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[..3] == HEADLINE_INK)
            );
        }

        let message = "電池が少なくなっています".repeat(4);
        let image = render(Some(&font), &[&message], &[], false).unwrap();
        let lines = wrap(&[&message], TEXT_WIDTH as f32, |c| {
            font.full.headline.glyph(c).0.advance_width
        });
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), message);
        assert_eq!(
            image.height as usize,
            TOP + HEADLINE_LINE * lines.len() + BOTTOM
        );
    }
}
