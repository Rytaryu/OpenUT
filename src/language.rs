//! The languages of the screens and notices (docs/design/localization.md, chapter 4).

include!(concat!(env!("OUT_DIR"), "/language.rs"));

/// The language that the application shows now. Japanese is the only choice
/// until the settings offer the others.
///
/// Functions that make a text take the language as an argument. Read this only
/// where a frame, an overlay image, a notice or a message box starts, and use
/// `Language::Ja` for the log and the console, which are not translated.
pub const fn current() -> Language {
    Language::Ja
}
