//! Compiles and calls the functions generated from `fixtures/text`. A test in
//! `src/generate.rs` keeps them the same as what the generator writes today.

mod language {
    include!("fixtures/generated/language.rs");
}
mod text {
    use super::language::Language;
    include!("fixtures/generated/text.rs");
}

use language::Language;

#[test]
fn values_go_where_each_language_puts_them() {
    let moved = |language| text::screen::moved(language, "T1", 2);
    assert_eq!(moved(Language::Ja), "T1は、|棚2に\n\"移りました\"\u{2060}");
    assert_eq!(moved(Language::En), "Shelf 2 now has T1");
    assert_eq!(moved(Language::ZhHans), "T1已移到2");
}

#[test]
fn a_missing_translation_shows_japanese_and_an_excluded_language_shows_english() {
    const CLOSE: &str = text::screen::close(Language::En);
    assert_eq!(CLOSE, "Close");
    assert_eq!(text::screen::close(Language::Ko), "閉じる");
    assert_eq!(text::report::title(Language::Ja), "報告");
    assert_eq!(text::report::title(Language::ZhHans), "Report");
    assert_eq!(text::report::title(Language::Ko), "Report");
}

#[test]
fn the_language_type_carries_the_list() {
    assert_eq!(
        Language::ALL.map(Language::tag),
        ["ja", "en", "zh-Hans", "ko"]
    );
    assert_eq!(
        Language::ALL.map(Language::released),
        [true, true, true, false]
    );
    assert_eq!(Language::Ko.name(), "한국어");
    assert_eq!(Language::ZhHans.guide(), "docs/guide/en");
    assert_eq!(Language::ZhHans.installer(), "chinesesimplified");
}
