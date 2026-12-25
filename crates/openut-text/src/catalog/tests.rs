use super::*;

const LANGUAGE_LIST: &str = r#"
[ja]
released = true
name = "日本語"
guide = "docs/guide"
installer = "japanese"

[en]
released = true
name = "English"
guide = "docs/guide/en"
installer = "english"

[ko]
released = false
name = "한국어"
guide = "docs/guide/en"
installer = "korean"
"#;

const GOOD: &str = r#"
[power_off_failed]
place = "行の下"
when = "電源を切れなかったとき"
args = ["tracker"]
ja = "{tracker}の|電源を切れませんでした"
en = "Couldn't turn off {tracker}"
"#;

fn parse(screen: &str) -> Result<Catalog, Problems> {
    parse_files(&[(LANGUAGES, LANGUAGE_LIST), ("screen.toml", screen)])
}

fn parse_files(files: &[(&str, &str)]) -> Result<Catalog, Problems> {
    Catalog::parse(
        &files
            .iter()
            .map(|&(name, text)| (name.to_owned(), text.to_owned()))
            .collect(),
    )
}

/// The one mistake of an input, as people read it.
fn problem(result: Result<Catalog, Problems>) -> String {
    let Problems(problems) = result.unwrap_err();
    assert_eq!(problems.len(), 1, "{problems:?}");
    problems[0].to_string()
}

#[test]
fn every_mistake_names_the_file_the_item_and_the_language_or_field() {
    assert!(parse(GOOD).is_ok());
    for (from, to, expected) in [
        (
            "place = \"行の下\"\n",
            "",
            "screen.toml [power_off_failed] place: 書いてありません",
        ),
        (
            "when = \"電源を切れなかったとき\"\n",
            "",
            "screen.toml [power_off_failed] when: 書いてありません",
        ),
        (
            "ja = \"{tracker}の|電源を切れませんでした\"\n",
            "",
            "screen.toml [power_off_failed] ja: 日本語の文がありません",
        ),
        (
            "en = \"Couldn't turn off {tracker}\"\n",
            "",
            "screen.toml [power_off_failed] en: 公開している言語の文がありません",
        ),
        (
            "\nen = ",
            "\nfr = \"Impossible\"\nen = ",
            "screen.toml [power_off_failed] fr: 知らない欄か、languages.toml にない言語です",
        ),
        (
            "when = ",
            "note = \"メモ\"\nwhen = ",
            "screen.toml [power_off_failed] note: 知らない欄か、languages.toml にない言語です",
        ),
        // A translation that drops the value, spells it wrongly or adds one.
        (
            "turn off {tracker}",
            "turn it off",
            "screen.toml [power_off_failed] en: args の `tracker` を差し込んでいません",
        ),
        (
            "turn off {tracker}",
            "turn off {traker}",
            "screen.toml [power_off_failed] en: `{traker}` は args にない名前です",
        ),
        (
            "turn off {tracker}",
            "turn off {tracker} ({count})",
            "screen.toml [power_off_failed] en: `{count}` は args にない名前です",
        ),
        (
            "turn off {tracker}",
            "turn off {tracker",
            "screen.toml [power_off_failed] en: 対になっていない `{` か `}` があります",
        ),
        (
            "turn off {tracker}",
            "turn off {tracker}}",
            "screen.toml [power_off_failed] en: 対になっていない `{` か `}` があります",
        ),
        (
            "turn off {tracker}",
            "turn off {{tracker}",
            "screen.toml [power_off_failed] en: 対になっていない `{` か `}` があります",
        ),
        (
            "turn off {tracker}",
            "turn off |{tracker}",
            "screen.toml [power_off_failed] en: `|`（切れ目の候補）は日本語だけに書いてください",
        ),
        (
            "turn off {tracker}\"",
            "turn off {tracker} \"",
            "screen.toml [power_off_failed] en: 文の頭か終わりに空白があります",
        ),
        (
            "ja = \"{tracker}",
            "ja = \"　{tracker}",
            "screen.toml [power_off_failed] ja: 文の頭か終わりに空白があります",
        ),
        (
            "ja = \"{tracker}の|電源を切れませんでした\"",
            "ja = \"\"",
            "screen.toml [power_off_failed] ja: 空です",
        ),
        (
            "place = \"行の下\"",
            "place = 1",
            "screen.toml [power_off_failed] place: 文字列で書いてください",
        ),
        (
            "args = [\"tracker\"]",
            "args = [\"tracker\", \"tracker\"]",
            "screen.toml [power_off_failed] args: 同じ名前が 2 つあります",
        ),
        (
            "[power_off_failed]",
            "[type]",
            "screen.toml [type]: 項目の名前は、英小文字、数字、`_` で書いてください（Rust の関数の名前になります）",
        ),
    ] {
        assert!(GOOD.contains(from), "{from}");
        assert_eq!(problem(parse(&GOOD.replacen(from, to, 1))), expected);
    }
}

#[test]
fn all_mistakes_are_reported_in_one_reading() {
    let text = "\
[first]
ja = \"文\"
en = \"Text \"
[second]
place = \"場所\"
when = \"とき\"
ja = \"{\"
en = \"Text\"
";
    let problems = parse(text).unwrap_err();
    assert_eq!(
        problems.to_string(),
        "screen.toml [first] place: 書いてありません\n\
         screen.toml [first] when: 書いてありません\n\
         screen.toml [first] en: 文の頭か終わりに空白があります\n\
         screen.toml [second] ja: 対になっていない `{` か `}` があります"
    );
}

#[test]
fn mistakes_outside_an_item_are_reported_without_a_panic() {
    for (screen, expected) in [
        (
            "[_file]\nlanguages = [\"ja\"]\n",
            "screen.toml [_file] languages: `en` を必ず入れてください",
        ),
        (
            "[_file]\nlanguages = [\"ja\", \"en\", \"fr\"]\n",
            "screen.toml [_file] languages: `fr` は languages.toml にない言語です",
        ),
        (
            "[_file]\nlanguages = \"ja\"\n",
            "screen.toml [_file] languages: 言語の名前を並べて書いてください",
        ),
        (
            "[_file]\nowner = \"UI\"\n",
            "screen.toml [_file] owner: 知らない欄です",
        ),
        (
            "[_file]\nlanguages = [\"ja\", \"en\"]\n[a]\nplace = \"場所\"\nwhen = \"とき\"\nja = \"文\"\nen = \"Text\"\nko = \"글\"\n",
            "screen.toml [a] ko: このファイルの `_file` の languages にない言語です",
        ),
        (
            "title = \"文\"\n",
            "screen.toml [title]: `[名前]` の形の表で書いてください",
        ),
    ] {
        assert_eq!(problem(parse(screen)), expected);
    }
    assert!(problem(parse("[a\n")).starts_with("screen.toml: TOML として読めません。"));
    assert_eq!(
        problem(parse_files(&[
            (LANGUAGES, LANGUAGE_LIST),
            ("Screen.toml", "")
        ])),
        "Screen.toml: ファイルの名前は、英小文字、数字、`_` で書いてください（Rust のモジュールの名前になります）"
    );
    assert_eq!(
        problem(parse_files(&[("screen.toml", GOOD)])),
        "languages.toml: このファイルがありません"
    );
}

#[test]
fn the_language_list_needs_every_field_and_released_japanese() {
    for (from, to, expected) in [
        (
            "released = false",
            "released = \"no\"",
            "languages.toml [ko] released: `true` か `false` を書いてください",
        ),
        (
            "guide = \"docs/guide/en\"\ninstaller = \"korean\"",
            "installer = \"korean\"",
            "languages.toml [ko] guide: 文字列で書いてください",
        ),
        (
            "installer = \"korean\"",
            "installer = \"korean\"\nfont = \"Malgun\"",
            "languages.toml [ko] font: 知らない欄です",
        ),
        (
            "[ko]",
            "[zh]",
            "languages.toml [zh]: BCP 47 の名前で書いてください。中国語は `zh-Hans` のように文字の種類まで書きます",
        ),
        (
            "[ja]\nreleased = true",
            "[ja]\nreleased = false",
            "languages.toml [ja]: 日本語は、いつも `released = true` で書いてください",
        ),
    ] {
        assert!(LANGUAGE_LIST.contains(from), "{from}");
        let languages = LANGUAGE_LIST.replacen(from, to, 1);
        assert_eq!(problem(parse_files(&[(LANGUAGES, &languages)])), expected);
    }
}

#[test]
fn files_that_are_not_texts_and_the_glossary_reason_are_accepted() {
    let text = format!("{GOOD}glossary_skip = \"文の都合\"\n");
    let catalog = parse_files(&[
        (LANGUAGES, LANGUAGE_LIST),
        (GLOSSARY, "[[term]]\nja = \"ドングル\"\n"),
        ("screen.toml", &text),
    ])
    .unwrap();
    assert_eq!(catalog.files.len(), 1);
}

#[test]
fn texts_fall_back_to_japanese_and_excluded_languages_to_english() {
    let catalog = parse_files(&[
        (LANGUAGES, LANGUAGE_LIST),
        ("screen.toml", GOOD),
        (
            "report.toml",
            "[_file]\nlanguages = [\"ja\", \"en\"]\n[title]\nplace = \"場所\"\nwhen = \"とき\"\nja = \"報告\"\nen = \"Report\"\n",
        ),
    ])
    .unwrap();
    let (file, item) = catalog.find("screen", "power_off_failed").unwrap();
    assert_eq!(file.text(item, "en"), "Couldn't turn off {tracker}");
    assert_eq!(file.text(item, "ko"), "{tracker}の|電源を切れませんでした");
    let (file, item) = catalog.find("report", "title").unwrap();
    assert_eq!(file.text(item, "ja"), "報告");
    assert_eq!(file.text(item, "ko"), "Report");
    assert_eq!(file.translation(item, "ko"), None);
}

#[test]
fn released_translations_must_be_based_on_the_japanese_text_of_today() {
    let lock = |hash: &str| format!("[en.screen]\npower_off_failed = \"{hash}\"\n");
    let read = |screen: &str, lock: &str, languages: &str| {
        parse_files(&[
            (LANGUAGES, languages),
            (LOCK, lock),
            ("screen.toml", screen),
        ])
        .unwrap()
        .stale()
    };
    let recorded = lock(&crate::lock::hash("{tracker}の|電源を切れませんでした"));
    assert!(read(GOOD, &recorded, LANGUAGE_LIST).is_empty());

    // The Japanese text changes, there is no record, or the record is another one.
    let changed = GOOD.replace("切れませんでした", "切れません");
    for (screen, lock) in [
        (changed.as_str(), recorded.as_str()),
        (GOOD, ""),
        (GOOD, &lock("000000000000")),
    ] {
        let problems = read(screen, lock, LANGUAGE_LIST);
        assert_eq!(problems.len(), 1);
        let text = problems[0].to_string();
        assert!(
            text.starts_with("screen.toml [power_off_failed] en: "),
            "{text}"
        );
        assert!(text.contains("accept --language en screen.power_off_failed"));
    }
    // A language that nobody can choose yet may wait.
    let unreleased = LANGUAGE_LIST.replacen("[en]\nreleased = true", "[en]\nreleased = false", 1);
    assert!(read(&changed, &recorded, &unreleased).is_empty());

    assert!(
        problem(parse_files(&[
            (LANGUAGES, LANGUAGE_LIST),
            (LOCK, "[en]\nscreen = 1\n")
        ]))
        .starts_with("lock.toml: 記録として読めません。")
    );
}
