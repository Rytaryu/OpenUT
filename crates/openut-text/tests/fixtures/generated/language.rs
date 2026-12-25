/// A language of the screens and notices, from `languages.toml`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    Ja,
    En,
    ZhHans,
    Ko,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Ja, Self::En, Self::ZhHans, Self::Ko];

    /// The BCP 47 name, such as `zh-Hans`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Ja => "ja",
            Self::En => "en",
            Self::ZhHans => "zh-Hans",
            Self::Ko => "ko",
        }
    }

    /// Whether people can choose this language.
    pub const fn released(self) -> bool {
        match self {
            Self::Ja => true,
            Self::En => true,
            Self::ZhHans => true,
            Self::Ko => false,
        }
    }

    /// The name of the language in its own script.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ja => "日本語",
            Self::En => "English",
            Self::ZhHans => "简体中文",
            Self::Ko => "한국어",
        }
    }

    /// The folder of the guide pages for this language.
    pub const fn guide(self) -> &'static str {
        match self {
            Self::Ja => "docs/guide",
            Self::En => "docs/guide/en",
            Self::ZhHans => "docs/guide/en",
            Self::Ko => "docs/guide/en",
        }
    }

    /// The name of this language in the installer.
    pub const fn installer(self) -> &'static str {
        match self {
            Self::Ja => "japanese",
            Self::En => "english",
            Self::ZhHans => "chinesesimplified",
            Self::Ko => "korean",
        }
    }
}
