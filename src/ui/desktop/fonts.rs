use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use ttf_parser::{Face, fonts_in_collection, name_id};

pub(in crate::ui) const SAMPLE: &str = "待機中：トラッカーの接続を確認しています";

const REGULAR: &str = "OpenUT Regular";
const BOLD: &str = "OpenUT Bold";

pub(in crate::ui) fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD.into())
}

pub(super) fn load() -> Result<FontDefinitions, String> {
    let windows = env::var_os("WINDIR")
        .filter(|path| !path.is_empty())
        .or_else(|| env::var_os("SystemRoot").filter(|path| !path.is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| "Windowsのフォントのフォルダーが見つかりません。".to_owned())?;
    let folder = windows.join("Fonts");
    let (regular, bold) = [
        ("yugothm.ttc", Some("yugothb.ttc"), "Yu Gothic UI"),
        ("meiryo.ttc", Some("meiryob.ttc"), "Meiryo UI"),
        ("msgothic.ttc", None, "MS Gothic"),
    ]
    .into_iter()
    .find_map(|(regular, bold, family)| {
        let regular = load_face(&folder, regular, family, 400)?;
        let bold = match bold {
            Some(file) => load_face(&folder, file, family, 700)?,
            None => regular.clone(),
        };
        Some((regular, bold))
    })
    .ok_or_else(|| {
        "表示に使うフォント（Yu Gothic UI、Meiryo UI、MS Gothic）がどれも見つかりません。"
            .to_owned()
    })?;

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

fn load_face(folder: &Path, file: &str, family: &str, weight: u16) -> Option<FontData> {
    let bytes = fs::read(folder.join(file)).ok()?;
    let index = find_face(&bytes, family, weight)?;
    let mut font = FontData::from_owned(bytes);
    font.index = index;
    Some(font)
}

fn find_face(bytes: &[u8], family: &str, weight: u16) -> Option<u32> {
    (0..fonts_in_collection(bytes).unwrap_or(1)).find(|&index| {
        let Ok(face) = Face::parse(bytes, index) else {
            return false;
        };
        face.weight().to_number() == weight
            && face.names().into_iter().any(|name| {
                matches!(
                    name.name_id,
                    name_id::FULL_NAME | name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY
                ) && name.to_string().is_some_and(|name| {
                    let base = name
                        .strip_suffix(" Regular")
                        .or_else(|| name.strip_suffix(" Bold"))
                        .unwrap_or(&name);
                    base.eq_ignore_ascii_case(family)
                })
            })
            && SAMPLE.chars().all(|c| face.glyph_index(c).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::{BOLD, REGULAR, find_face, load};

    #[test]
    fn malformed_font_data_is_rejected() {
        assert_eq!(find_face(b"not a font", "Yu Gothic UI", 400), None);
    }

    #[test]
    #[ignore = "requires local Windows Japanese font collections"]
    fn system_font_collections_include_japanese_faces() {
        let fonts = load().expect("Windows Japanese UI fonts");
        assert!(fonts.font_data.contains_key(REGULAR));
        assert!(fonts.font_data.contains_key(BOLD));
    }
}
