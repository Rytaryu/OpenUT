use std::fs;
use std::io;
use std::path::Path;

use toml::{Table, Value};

use crate::language::Language;

use super::invalid_config;

/// The persisted preference, independent of the language currently displayed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UiLanguage {
    #[default]
    Auto,
    Manual(Language),
}

/// Why the language preference fell back to Auto. Diagnostics never include
/// the config value or the Windows language preferences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiLanguageWarning {
    Missing,
    InvalidType,
    UnknownTag,
    Unreleased,
    Read,
    Syntax,
}

impl UiLanguageWarning {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "ui.language が未設定のため、自動で言語を選びます。",
            Self::InvalidType => "ui.language の型が違うため、自動で言語を選びます。",
            Self::UnknownTag => "ui.language の値を認識できないため、自動で言語を選びます。",
            Self::Unreleased => "ui.language の言語は未公開のため、自動で言語を選びます。",
            Self::Read => "ui.language を読み取れなかったため、自動で言語を選びます。",
            Self::Syntax => "設定の形式が違うため、自動で言語を選びます。",
        }
    }
}

impl UiLanguage {
    /// Reads only the UI language; invalid values do not affect other settings.
    pub fn read(path: Option<&Path>) -> (Self, Option<UiLanguageWarning>) {
        let result = match path.map(fs::read_to_string) {
            Some(Ok(text)) => toml::from_str::<Table>(&text)
                .map_err(|_| UiLanguageWarning::Syntax)
                .and_then(|table| Self::parse(&table, Language::released)),
            Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => {
                Err(UiLanguageWarning::Read)
            }
            _ => Err(UiLanguageWarning::Missing),
        };
        match result {
            Ok(preference) => (preference, None),
            Err(reason) => (Self::Auto, Some(reason)),
        }
    }

    fn parse(
        settings: &Table,
        is_released: impl Fn(Language) -> bool,
    ) -> Result<Self, UiLanguageWarning> {
        let value = settings
            .get("ui")
            .ok_or(UiLanguageWarning::Missing)?
            .as_table()
            .ok_or(UiLanguageWarning::InvalidType)?
            .get("language")
            .ok_or(UiLanguageWarning::Missing)?
            .as_str()
            .ok_or(UiLanguageWarning::InvalidType)?;
        if value == "auto" {
            return Ok(Self::Auto);
        }
        let language = Language::ALL
            .into_iter()
            .find(|language| language.tag() == value)
            .ok_or(UiLanguageWarning::UnknownTag)?;
        if !is_released(language) {
            return Err(UiLanguageWarning::Unreleased);
        }
        Ok(Self::Manual(language))
    }

    /// Updates only `[ui] language`, leaving the other settings intact.
    pub fn save(self, path: &Path) -> io::Result<()> {
        let tag = match self {
            Self::Auto => "auto",
            Self::Manual(language) if language.released() => language.tag(),
            Self::Manual(_) => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let mut table: Table = match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|_| invalid_config())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Table::new(),
            Err(error) => return Err(error),
        };
        let ui = table
            .entry("ui".to_owned())
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(invalid_config)?;
        if ui.get("language").and_then(Value::as_str) == Some(tag) {
            return Ok(());
        }
        ui.insert("language".to_owned(), Value::String(tag.to_owned()));
        let text = toml::to_string_pretty(&table).map_err(|_| invalid_config())?;
        crate::paths::replace_file(path, text.as_bytes())
    }

    /// Resolves a supplied list of display languages, in preference order.
    pub fn resolve(
        self,
        locales: impl IntoIterator<Item = impl AsRef<str>>,
        released: &[Language],
    ) -> Language {
        if let Self::Manual(language) = self
            && released.contains(&language)
        {
            return language;
        }
        resolve_auto(locales, |language| released.contains(&language))
    }

    /// Reads the current Windows UI language list only when resolving Auto.
    pub fn resolve_system(self) -> Language {
        if let Self::Manual(language) = self
            && language.released()
        {
            return language;
        }
        #[cfg(windows)]
        let locales = sys_locale::get_locales();
        #[cfg(not(windows))]
        let locales = std::iter::empty::<&str>();

        resolve_auto(locales, Language::released)
    }
}

fn resolve_auto(
    locales: impl IntoIterator<Item = impl AsRef<str>>,
    is_released: impl Fn(Language) -> bool,
) -> Language {
    locales
        .into_iter()
        .filter_map(|locale| from_locale(locale.as_ref()))
        .find(|&language| is_released(language))
        .unwrap_or_else(|| {
            if is_released(Language::En) {
                Language::En
            } else {
                Language::Ja
            }
        })
}

fn from_locale(locale: &str) -> Option<Language> {
    let (primary, suffix) = locale.split_once('-').unwrap_or((locale, ""));
    for (tag, language) in [
        ("ja", Language::Ja),
        ("en", Language::En),
        ("ko", Language::Ko),
    ] {
        if primary.eq_ignore_ascii_case(tag) {
            return Some(language);
        }
    }
    if !primary.eq_ignore_ascii_case("zh") {
        return None;
    }
    let subtag = suffix.split('-').next().unwrap_or_default();
    if subtag.eq_ignore_ascii_case("Hans")
        || ["zh", "zh-CN", "zh-SG"]
            .iter()
            .any(|tag| locale.eq_ignore_ascii_case(tag))
    {
        Some(Language::ZhHans)
    } else if subtag.eq_ignore_ascii_case("Hant")
        || ["zh-TW", "zh-HK", "zh-MO"]
            .iter()
            .any(|tag| locale.eq_ignore_ascii_case(tag))
    {
        Some(Language::ZhHant)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{RunConfig, WatchConfig};
    use crate::paths::TestDirectory;

    #[test]
    fn maps_display_language_tags_independent_of_case() {
        let cases = [
            ("ja", Language::Ja),
            ("JA-jp", Language::Ja),
            ("EN", Language::En),
            ("eN-GB", Language::En),
            ("ko", Language::Ko),
            ("KO-kr", Language::Ko),
            ("zh", Language::ZhHans),
            ("zh-Hans", Language::ZhHans),
            ("ZH-Hans-cn", Language::ZhHans),
            ("ZH-cn", Language::ZhHans),
            ("zh-SG", Language::ZhHans),
            ("zh-Hant", Language::ZhHant),
            ("zh-hANT-tw", Language::ZhHant),
            ("ZH-tw", Language::ZhHant),
            ("zh-HK", Language::ZhHant),
            ("zh-MO", Language::ZhHant),
        ];
        for (locale, expected) in cases {
            assert_eq!(
                UiLanguage::Auto.resolve([locale, "ja-JP"], &Language::ALL),
                expected,
                "{locale}"
            );
        }
    }

    #[test]
    fn honors_order_then_falls_back_to_english_or_japanese() {
        let english = [Language::Ja, Language::En];
        assert_eq!(
            UiLanguage::Auto.resolve(["ko-KR", "de-DE", "en-GB", "ja-JP"], &english),
            Language::En
        );
        assert_eq!(
            UiLanguage::Auto.resolve(["ja-JP", "en-GB"], &english),
            Language::Ja
        );
        assert_eq!(
            UiLanguage::Auto.resolve(std::iter::empty::<&str>(), &english),
            Language::En
        );
        assert_eq!(
            UiLanguage::Auto.resolve(["de-DE", "zh-XX", "japanese"], &english),
            Language::En
        );
        assert_eq!(
            UiLanguage::Auto.resolve(["fr-FR"], &[Language::Ja]),
            Language::Ja
        );
        assert_eq!(
            UiLanguage::Manual(Language::Ja).resolve(["en-GB"], &english),
            Language::Ja
        );
        assert_eq!(
            UiLanguage::Manual(Language::Ko).resolve(["en-GB"], &english),
            Language::En
        );
    }

    #[test]
    fn startup_language_matches_supported_windows_locales() {
        let released = crate::language::released();
        for (locale, expected) in [
            ("ja-JP", Language::Ja),
            ("en-GB", Language::En),
            ("zh-CN", Language::ZhHans),
            ("zh-TW", Language::ZhHant),
            ("zh-HK", Language::ZhHant),
            ("ko-KR", Language::Ko),
            ("fr-FR", Language::En),
        ] {
            assert_eq!(UiLanguage::Auto.resolve([locale], released), expected);
        }
    }

    #[test]
    fn never_substitutes_the_other_chinese_script() {
        assert_eq!(
            UiLanguage::Auto.resolve(
                ["zh-TW", "zh-HK", "zh-MO", "zh-Hant-HK"],
                &[Language::Ja, Language::ZhHans]
            ),
            Language::Ja
        );
        assert_eq!(
            UiLanguage::Auto.resolve(
                ["zh-CN", "zh-SG", "zh-Hans-CN", "zh"],
                &[Language::Ja, Language::ZhHant]
            ),
            Language::Ja
        );
    }

    #[test]
    fn reads_only_canonical_released_choices() -> Result<(), toml::de::Error> {
        for language in Language::ALL {
            let text = format!("[ui]\nlanguage = '{}'", language.tag());
            let settings = toml::from_str(&text)?;
            assert_eq!(
                UiLanguage::parse(&settings, |candidate| candidate == language),
                Ok(UiLanguage::Manual(language))
            );
            assert_eq!(
                UiLanguage::parse(&settings, |_| false),
                Err(UiLanguageWarning::Unreleased)
            );
        }
        Ok(())
    }

    #[test]
    fn normalizes_missing_or_invalid_values_without_affecting_other_settings() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        assert_eq!(
            UiLanguage::read(Some(&path)),
            (UiLanguage::Auto, Some(UiLanguageWarning::Missing))
        );
        let examples = [
            ("", UiLanguageWarning::Missing),
            ("ui = 17", UiLanguageWarning::InvalidType),
            ("[ui]\ncustom = 1", UiLanguageWarning::Missing),
            ("[ui]\nlanguage = false", UiLanguageWarning::InvalidType),
            (
                "[ui]\nlanguage = 'synthetic-private-value'",
                UiLanguageWarning::UnknownTag,
            ),
        ];
        for (ui, reason) in examples {
            fs::write(
                &path,
                format!("{ui}\n[bridge]\nport = 32167\n[notify]\nsteamvr = false\n"),
            )?;
            assert_eq!(
                UiLanguage::read(Some(&path)),
                (UiLanguage::Auto, Some(reason))
            );
            assert!(!reason.message().contains("synthetic-private-value"));
            let (run, warning) = RunConfig::read(Some(&path));
            assert_eq!(warning, None);
            assert_eq!(run.port, 32_167);
            let (watch, warning) = WatchConfig::read(Some(&path));
            assert_eq!(warning, None);
            assert!(!watch.notify.steamvr);
        }
        Ok(())
    }

    #[test]
    fn saves_only_the_ui_language_setting() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original = "log_dir = 'synthetic logs'\n[bridge]\nport = 32167\n[ui]\nlanguage = 432\ncustom = 'keep'\n[future]\noption = 123\n";
        fs::write(&path, original)?;
        let mut expected: Table = toml::from_str(original)?;
        for (preference, tag) in [
            (UiLanguage::Manual(Language::Ja), "ja"),
            (UiLanguage::Auto, "auto"),
        ] {
            preference.save(&path)?;
            expected["ui"]["language"] = Value::String(tag.to_owned());
            let saved: Table = toml::from_str(&fs::read_to_string(&path)?)?;
            assert_eq!(saved, expected);
            assert_eq!(UiLanguage::read(Some(&path)), (preference, None));
        }
        for malformed in ["[broken", "ui = 'not a table'"] {
            fs::write(&path, malformed)?;
            assert_eq!(
                UiLanguage::Auto.save(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read_to_string(&path)?, malformed);
        }
        Ok(())
    }
}
