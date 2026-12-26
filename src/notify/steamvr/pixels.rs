//! Rasterize the SteamVR notice with a caller-provided Japanese font.

use std::collections::BTreeMap;
use std::io;

use fontdue::{Font, Metrics};

pub(super) const REQUIRED: &str = concat!(
    "トラッカー★マークの電池が少なくなっています（…残り%）充電してくださいほか件",
    "の接続が切れました電源ボタンを押して、電源を入れてください",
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
const PANEL: [u8; 4] = [0x1e, 0x22, 0x28, 240];
const HEADLINE_INK: [u8; 3] = [0xf3, 0xf6, 0xfa];
const ACTION_INK: [u8; 3] = [0xc3, 0xce, 0xdc];
const FAULT: [u8; 3] = [0xff, 0x72, 0x66];
const NO_START: &str = "、。，．）」』ー…ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮ";

/// The sign beside the headline. Each notice has its own shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mark {
    Battery(Option<u8>),
    Power,
}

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
    render_notice(font, headline, action, Mark::Battery(None), half_size)
}

pub(super) fn render_notice(
    font: Option<&NoticeFont>,
    headline: &[&str],
    action: &[&str],
    mark: Mark,
    half_size: bool,
) -> io::Result<Image> {
    let font =
        font.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Japanese font missing"))?;
    let divisor = if half_size { 2 } else { 1 };
    let scale = 1.0 / divisor as f32;
    let font = if half_size { &font.half } else { &font.full };
    let text_width = TEXT_WIDTH as f32 * scale;
    let headlines = wrap(headline, text_width, |c| {
        font.headline.glyph(c).0.advance_width
    });
    if headlines.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SteamVR notice headline is empty",
        ));
    }
    let actions = wrap(action, text_width, |c| font.action.glyph(c).0.advance_width);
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
        .and_then(|h| h.checked_add(TOP + BOTTOM))
        .ok_or_else(|| io::Error::other("SteamVR notice image is too tall"))?
        .div_ceil(divisor);
    let mut image = Image::panel(WIDTH / divisor, height, scale)?;
    image.draw_mark(mark, scale);
    image.draw_text(
        TextStyle {
            face: &font.headline,
            color: HEADLINE_INK,
            weight_offset: 2 / divisor,
        },
        &headlines,
        TOP,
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
        TOP + HEADLINE_LINE * headlines.len() + ACTION_GAP,
        ACTION_LINE,
        scale,
    );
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

    fn draw_mark(&mut self, mark: Mark, scale: f32) {
        let size = 64.0 * scale;
        let left = 44.0 * scale;
        let top = (TOP as f32 + 1.0) * scale;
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
                match mark {
                    Mark::Battery(percent) => {
                        let body = rounded_box(p, (0.08, 0.29, 0.76, 0.42), 0.10).abs() - 0.04;
                        let terminal = rounded_box(p, (0.89, 0.39, 0.08, 0.22), 0.03);
                        paint(body.min(terminal), HEADLINE_INK);
                        let percent = f32::from(percent.unwrap_or(0).min(100));
                        let width = (0.58 * percent / 100.0).max(0.12);
                        paint(rounded_box(p, (0.17, 0.38, width, 0.24), 0.03), FAULT);
                    }
                    Mark::Power => {
                        paint(power_ring(p), HEADLINE_INK);
                        paint(power_bar(p), FAULT);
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

fn rounded_box(p: Point, (x, y, width, height): (f32, f32, f32, f32), radius: f32) -> f32 {
    let qx = (p.0 - x - width / 2.0).abs() - (width / 2.0 - radius);
    let qy = (p.1 - y - height / 2.0).abs() - (height / 2.0 - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// The ring of the power sign, open for 35 degrees to either side of its top.
fn power_ring(p: Point) -> f32 {
    const RADIUS: f32 = 0.36;
    let (sin, cos) = 35_f32.to_radians().sin_cos();
    // Both halves are mirror images, so one end of the opening is enough.
    let (x, y) = ((p.0 - 0.50).abs(), p.1 - 0.55);
    let line = if x * cos < -y * sin {
        (x - RADIUS * sin).hypot(y + RADIUS * cos)
    } else {
        (x.hypot(y) - RADIUS).abs()
    };
    line - 0.04
}

fn power_bar(p: Point) -> f32 {
    (p.0 - 0.50).hypot(p.1 - p.1.clamp(0.11, 0.49)) - 0.06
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
pub(super) fn test_font() -> NoticeFont {
    fn face(advance_width: f32) -> RasterFont {
        RasterFont {
            glyphs: REQUIRED
                .chars()
                .map(|c| {
                    (
                        c,
                        (
                            Metrics {
                                width: 2,
                                height: 2,
                                advance_width,
                                ..Metrics::default()
                            },
                            vec![255, 120, 80, 200],
                        ),
                    )
                })
                .collect(),
            missing: (
                Metrics {
                    width: 2,
                    height: 2,
                    advance_width,
                    ..Metrics::default()
                },
                vec![255, 120, 80, 200],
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

    fn render_battery(
        headline: &[&str],
        action: &[&str],
        percent: Option<u8>,
        half_size: bool,
    ) -> io::Result<Image> {
        render_notice(
            Some(&test_font()),
            headline,
            action,
            Mark::Battery(percent),
            half_size,
        )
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
    fn battery_rgba_matches_the_pre_removal_raster_at_both_sizes() {
        // FNV-1a over every RGBA byte, captured by executing the renderer from
        // main 4f9ce53 before removing CS-2. Glyphs have deterministic coverage
        // so this comparison does not depend on an installed system font.
        let expected = [
            [
                0x969ca59b521f7ddd,
                0x969ca59b521f7ddd,
                0x969ca59b521f7ddd,
                0x752bcb8e203864b9,
                0x9226e3eaedf2360d,
                0x9226e3eaedf2360d,
            ],
            [
                0x2ad41a376da442d1,
                0x2ad41a376da442d1,
                0x2ad41a376da442d1,
                0x677860a1babcadcd,
                0xa2555eecb7b5ffe1,
                0xa2555eecb7b5ffe1,
            ],
            [
                0xeb6e3f1a844a5049,
                0xeb6e3f1a844a5049,
                0xeb6e3f1a844a5049,
                0x7332e61d16612fdd,
                0x1e78c1595f638459,
                0x1e78c1595f638459,
            ],
            [
                0x9cb4b4ebe6fb9eee,
                0x9cb4b4ebe6fb9eee,
                0x9cb4b4ebe6fb9eee,
                0x763f2dd4ff3d89da,
                0xdf95ae64127bb39e,
                0xdf95ae64127bb39e,
            ],
        ];
        for (case, (half, grouped, width, height)) in [
            (false, false, 1120, 218),
            (false, true, 1120, 284),
            (true, false, 560, 109),
            (true, true, 560, 142),
        ]
        .into_iter()
        .enumerate()
        {
            let headline: &[&str] = if grouped {
                &[
                    "トラッカー12",
                    "（…AB-1234）",
                    "の電池が",
                    "少なくなっています",
                    "（残り18%）",
                    "（ほか4件）",
                ]
            } else {
                &["電池"]
            };
            for (index, percent) in [None, Some(0), Some(18), Some(80), Some(100), Some(255)]
                .into_iter()
                .enumerate()
            {
                let image = render_battery(headline, &["充電してください"], percent, half).unwrap();
                assert_eq!((image.width, image.height), (width, height));
                let hash = image.rgba.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
                    (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
                });
                assert_eq!(
                    hash, expected[case][index],
                    "half={half}, grouped={grouped}, percent={percent:?}"
                );
            }
        }
    }

    #[test]
    fn battery_icon_keeps_its_approved_shape_and_state_color() {
        for (half, divisor) in [(false, 1), (true, 2)] {
            let battery = render_battery(&["電池"], &[], Some(18), half).unwrap();
            assert!(color_count(&battery, FAULT, 0, battery.height as usize) > 0);
            assert_eq!(
                pixel(&battery, 103 / divisor, 73 / divisor)[..3],
                HEADLINE_INK
            );
            assert_eq!(pixel(&battery, 76 / divisor, 73 / divisor), PANEL);
            for y in 0..battery.height as usize {
                for x in 0..battery.width as usize {
                    if pixel(&battery, x, y)[..3] == FAULT {
                        assert!(x >= 44 / divisor && x < 108 / divisor);
                        assert!(y >= 40 / divisor && y <= 106 / divisor);
                    }
                }
            }
        }
    }

    #[test]
    fn power_sign_is_an_open_ring_with_a_bar_and_leaves_the_rest_of_the_notice_alone() {
        for (half, divisor) in [(false, 1), (true, 2)] {
            let render = |mark| {
                render_notice(
                    Some(&test_font()),
                    &["電源"],
                    &["電源を入れてください"],
                    mark,
                    half,
                )
                .unwrap()
            };
            let power = render(Mark::Power);
            // In 64ths of the sign's box, whose corner is at (44, 41).
            let at = |x: usize, y: usize| pixel(&power, (44 + x) / divisor, (41 + y) / divisor);
            for (x, y) in [(9, 35), (55, 35), (32, 58), (18, 17), (46, 17)] {
                assert_eq!(at(x, y)[..3], HEADLINE_INK, "ring at {x}, {y}");
            }
            for y in [8, 20, 31] {
                assert_eq!(at(32, y)[..3], FAULT, "bar at {y}");
            }
            // The opening to both sides of the bar, the middle and the corners.
            for (x, y) in [(24, 12), (40, 12), (32, 42), (20, 35), (2, 2), (62, 62)] {
                assert_eq!(at(x, y), PANEL, "clear at {x}, {y}");
            }
            let battery = render(Mark::Battery(Some(18)));
            assert_eq!((power.width, power.height), (battery.width, battery.height));
            for y in 0..power.height as usize {
                for x in 0..power.width as usize {
                    let sign = (44 / divisor..108 / divisor).contains(&x)
                        && (40 / divisor..=106 / divisor).contains(&y);
                    if !sign {
                        assert_eq!(pixel(&power, x, y), pixel(&battery, x, y));
                    }
                }
            }
        }
    }

    #[test]
    fn battery_level_controls_the_fill_but_zero_still_has_a_visible_warning() {
        let mut counts = Vec::new();
        for percent in [0, 18, 80, 100, 255] {
            let image = render_battery(&["電池"], &[], Some(percent), false).unwrap();
            counts.push(color_count(&image, FAULT, 0, image.height as usize));
        }
        assert!(counts[0] > 0);
        assert_eq!(counts[0], counts[1]);
        assert!(counts[2] > 3 * counts[0]);
        assert!(counts[3] > counts[2]);
        assert_eq!(counts[3], counts[4]);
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
