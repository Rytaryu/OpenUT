//! Rasterize the SteamVR notice with a caller-provided Japanese font.

use std::collections::BTreeMap;
use std::io;

use fontdue::{Font, Metrics};

pub(super) const REQUIRED: &str = concat!(
    "トラッカー★マークの電池が少なくなっています（…残り%）充電してくださいほか件",
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-"
);

const WIDTH: usize = 1280;
const TEXT_X: usize = 172;
const TEXT_WIDTH: usize = 1044;
const TOP: usize = 52;
const BOTTOM: usize = 56;
const HEADLINE_SIZE: f32 = 64.0;
const HEADLINE_LINE: usize = 80;
const ACTION_SIZE: f32 = 54.0;
const ACTION_LINE: usize = 73;
const ACTION_GAP: usize = 12;
const PANEL: [u8; 4] = [0x1e, 0x22, 0x28, 240];
const HEADLINE_INK: [u8; 3] = [0xf3, 0xf6, 0xfa];
const ACTION_INK: [u8; 3] = [0xc3, 0xce, 0xdc];
const FAULT: [u8; 4] = [0xff, 0x72, 0x66, 255];
const ON_FAULT: [u8; 4] = [0x10, 0x13, 0x1a, 255];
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

impl NoticeFont {
    pub(super) fn new(font: Font) -> Self {
        // Retain only the glyphs the battery notice can display. A parsed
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

pub(super) fn render(
    font: Option<&NoticeFont>,
    headline: &[&str],
    action: &[&str],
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
    let action_top = TOP + HEADLINE_LINE * headlines.len() + ACTION_GAP;
    let action_height = if actions.is_empty() {
        0
    } else {
        ACTION_GAP + ACTION_LINE * actions.len()
    };
    let height = (TOP + HEADLINE_LINE * headlines.len() + action_height + BOTTOM).div_ceil(divisor);
    let mut image = Image::panel(WIDTH / divisor, height, scale)?;
    image.warning_mark(scale);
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
        action_top,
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
        let thickness = 3.0 * scale;
        let radius = 28.0 * scale;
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

    fn warning_mark(&mut self, scale: f32) {
        let size = (80.0 * scale) as usize;
        let left = (56.0 * scale) as usize;
        let top = (TOP as f32 * scale) as usize;
        for row in 0..size {
            let y = (row as f32 + 0.5) / size as f32;
            let half_width = (y - 0.06) * 0.55;
            for col in 0..size {
                let x = (col as f32 + 0.5) / size as f32 - 0.5;
                if y <= 0.94 && x.abs() <= half_width {
                    let bar = x.abs() < 0.055 && (0.36..=0.64).contains(&y);
                    let dot = x * x + (y - 0.75).powi(2) <= 0.065_f32.powi(2);
                    let index = ((top + row) * self.width as usize + left + col) * 4;
                    self.rgba[index..index + 4].copy_from_slice(if bar || dot {
                        &ON_FAULT
                    } else {
                        &FAULT
                    });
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
        for (half_size, width, height) in [(false, 1280, 273), (true, 640, 137)] {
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
