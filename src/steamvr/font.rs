//! Font selection shared by SteamVR overlays.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use fontdue::{Font, FontSettings};

pub(crate) fn system_fonts_dir() -> Option<PathBuf> {
    let windows = env::var_os("WINDIR")
        .filter(|path| !path.is_empty())
        .or_else(|| env::var_os("SystemRoot").filter(|path| !path.is_empty()))?;
    Some(PathBuf::from(windows).join("Fonts"))
}

pub(crate) fn read_font(path: &Path, required: &str) -> Option<Font> {
    // Prefer the named UI face in its collection regardless of face order.
    [
        ("yugothm.ttc", "Yu Gothic UI"),
        ("meiryo.ttc", "Meiryo"),
        ("msgothic.ttc", "MS Gothic"),
    ]
    .into_iter()
    .find_map(|(file, family)| {
        let bytes = fs::read(path.join(file)).ok()?;
        load_font(&bytes, family, required)
    })
}

pub(crate) fn load_font(bytes: &[u8], family: &str, required: &str) -> Option<Font> {
    let count = if let [b't', b't', b'c', b'f', _, _, _, _, a, b, c, d, ..] = bytes {
        u32::from_be_bytes([*a, *b, *c, *d]).min(32)
    } else {
        1
    };
    let mut fallback = None;
    for collection_index in 0..count {
        let settings = FontSettings {
            collection_index,
            load_substitutions: false,
            ..FontSettings::default()
        };
        let Ok(font) = Font::from_bytes(bytes, settings) else {
            continue;
        };
        if !required.chars().all(|character| font.has_glyph(character)) {
            continue;
        }
        if font.name().is_some_and(|name| {
            name.strip_suffix(" Regular")
                .unwrap_or(name)
                .eq_ignore_ascii_case(family)
        }) {
            return Some(font);
        }
        fallback.get_or_insert(font);
    }
    fallback
}
