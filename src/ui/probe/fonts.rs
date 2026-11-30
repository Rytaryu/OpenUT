use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use ttf_parser::{Face, fonts_in_collection, name_id};

use super::SAMPLE;

const REGULAR: &str = "Yu Gothic UI Regular";
const BOLD: &str = "Yu Gothic UI Bold";

pub(super) fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD.into())
}

pub(super) fn load() -> Result<FontDefinitions, String> {
    let windows = env::var_os("WINDIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "Windows の書体のフォルダーが見つかりません。".to_owned())?;
    let folder = windows.join("Fonts");
    let regular = load_face(&folder, "yugothm.ttc", REGULAR, 400)?;
    let bold = load_face(&folder, "yugothb.ttc", BOLD, 700)?;

    let mut fonts = FontDefinitions::empty();
    fonts.font_data.insert(REGULAR.into(), Arc::new(regular));
    fonts.font_data.insert(BOLD.into(), Arc::new(bold));
    fonts
        .families
        .insert(FontFamily::Proportional, vec![REGULAR.into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec![REGULAR.into()]);
    fonts.families.insert(bold_family(), vec![BOLD.into()]);
    Ok(fonts)
}

fn load_face(folder: &Path, file: &str, name: &str, weight: u16) -> Result<FontData, String> {
    let bytes = fs::read(folder.join(file))
        .map_err(|_| format!("Windows の書体「{name}」を読み込めませんでした。"))?;
    let index = find_face(&bytes, name, weight)
        .ok_or_else(|| format!("書体「{name}」の日本語を表示できませんでした。"))?;
    let mut font = FontData::from_owned(bytes);
    font.index = index;
    Ok(font)
}

fn find_face(bytes: &[u8], full_name: &str, weight: u16) -> Option<u32> {
    (0..fonts_in_collection(bytes).unwrap_or(1)).find(|&index| {
        let Ok(face) = Face::parse(bytes, index) else {
            return false;
        };
        face.weight().to_number() == weight
            && face.names().into_iter().any(|name| {
                let Some(expected) = (match name.name_id {
                    name_id::FULL_NAME => Some(full_name),
                    name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY => Some("Yu Gothic UI"),
                    _ => None,
                }) else {
                    return false;
                };
                name.to_string()
                    .is_some_and(|name| name.eq_ignore_ascii_case(expected))
            })
            && SAMPLE.chars().all(|c| face.glyph_index(c).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::{BOLD, REGULAR, find_face, load};

    #[test]
    fn malformed_font_data_is_rejected() {
        assert_eq!(find_face(b"not a font", REGULAR, 400), None);
    }

    #[test]
    #[ignore = "requires the local Windows Yu Gothic UI font collections"]
    fn system_font_collections_include_regular_and_bold_japanese_faces() {
        let fonts = load().expect("Windows Yu Gothic UI Regular and Bold");
        assert!(fonts.font_data.contains_key(REGULAR));
        assert!(fonts.font_data.contains_key(BOLD));
    }
}
