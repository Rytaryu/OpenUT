/// `report.toml`
pub mod report {
    use super::Language;

    #[doc = " ファイルの頭: いつも"]
    pub const fn title(language: Language) -> &'static str {
        match language {
            Language::Ja => "報告",
            Language::En | Language::ZhHans | Language::Ko => "Report",
        }
    }
}
/// `screen.toml`
pub mod screen {
    use super::Language;

    #[doc = " 右のボタン: 押すと、閉じる"]
    pub const fn close(language: Language) -> &'static str {
        match language {
            Language::Ja | Language::Ko => "閉じる",
            Language::En => "Close",
            Language::ZhHans => "关闭",
        }
    }

    #[doc = " 一覧の下: トラッカーが別の棚に移ったとき"]
    pub fn moved(language: Language, tracker: impl ::std::fmt::Display, shelf: impl ::std::fmt::Display) -> String {
        match language {
            Language::Ja | Language::Ko => format!("{tracker}は、|棚{shelf}に\n\"移りました\"\u{2060}"),
            Language::En => format!("Shelf {shelf} now has {tracker}"),
            Language::ZhHans => format!("{tracker}已移到{shelf}"),
        }
    }
}
