use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use toml::de::{DeTable, DeValue};

use crate::lock::Lock;
use crate::problem::{Problem, Problems};

pub(crate) const LANGUAGES: &str = "languages.toml";
pub(crate) const LOCK: &str = "lock.toml";
/// The terms are not texts of the screens (docs/design/localization.md 9.2).
const GLOSSARY: &str = "glossary.toml";

/// Every text is written in Japanese first.
pub(crate) const SOURCE: &str = "ja";
/// Shown by the files that leave a language out.
const EXCLUDED_FALLBACK: &str = "en";
const FILE_SETTINGS: &str = "_file";

/// The words that cannot name a function or an argument in Rust.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// A row of `languages.toml`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Language {
    /// The BCP 47 name, such as `zh-Hans`.
    pub tag: String,
    /// Whether people can use OpenUT in this language.
    pub released: bool,
    /// The name of the language in its own script.
    pub name: String,
    /// The folder of the guide pages that the application opens.
    pub guide: String,
    /// The name in the `[Languages]` section of the installer.
    pub installer: String,
}

/// One `.toml` file with the texts of one place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextFile {
    pub name: String,
    /// `None` when the file has the texts of every language.
    pub languages: Option<Vec<String>>,
    pub items: Vec<Item>,
}

/// One sentence or label in every language.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub name: String,
    pub place: String,
    pub when: String,
    pub args: Vec<String>,
    /// By language. Japanese is always here.
    pub texts: BTreeMap<String, String>,
}

impl TextFile {
    pub(crate) fn has(&self, language: &str) -> bool {
        self.languages
            .as_ref()
            .is_none_or(|languages| languages.iter().any(|listed| listed == language))
    }

    /// The text that people see in this language, including the fallbacks.
    pub fn text<'a>(&self, item: &'a Item, language: &str) -> &'a str {
        let language = if self.has(language) {
            language
        } else {
            EXCLUDED_FALLBACK
        };
        item.texts.get(language).unwrap_or(&item.texts[SOURCE])
    }

    /// The translation itself. `None` when there is nothing to review.
    pub(crate) fn translation<'a>(&self, item: &'a Item, language: &str) -> Option<&'a str> {
        self.has(language)
            .then(|| item.texts.get(language))
            .flatten()
            .map(String::as_str)
    }
}

/// The checked contents of the wording files.
#[derive(Clone, Debug)]
pub struct Catalog {
    pub languages: Vec<Language>,
    pub files: Vec<TextFile>,
    pub(crate) lock: Lock,
}

impl Catalog {
    /// Read the files and check everything but the age of the translations.
    pub fn read(dir: &Path) -> Result<Self, Problems> {
        let mut sources = BTreeMap::new();
        let failed = |path: &Path, error: std::io::Error| {
            Problems(vec![Problem::file(
                &path.display().to_string(),
                format!("読めませんでした（{error}）"),
            )])
        };
        for entry in fs::read_dir(dir).map_err(|error| failed(dir, error))? {
            let path = entry.map_err(|error| failed(dir, error))?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.ends_with(".toml") {
                let text = fs::read_to_string(&path).map_err(|error| failed(&path, error))?;
                // A checkout on Windows must give the same texts and hashes.
                sources.insert(name.to_owned(), text.replace("\r\n", "\n"));
            }
        }
        Self::parse(&sources)
    }

    /// Like `read`, but also refuse the released translations of older texts.
    pub fn read_current(dir: &Path) -> Result<Self, Problems> {
        let catalog = Self::read(dir)?;
        let stale = catalog.stale();
        if stale.is_empty() {
            Ok(catalog)
        } else {
            Err(Problems(stale))
        }
    }

    /// The contents by file name, separated from the file system.
    pub(crate) fn parse(sources: &BTreeMap<String, String>) -> Result<Self, Problems> {
        let mut problems = Vec::new();
        let languages = match sources.get(LANGUAGES) {
            Some(text) => parse_languages(text, &mut problems),
            None => {
                problems.push(Problem::file(LANGUAGES, "このファイルがありません"));
                Vec::new()
            }
        };
        if !problems.is_empty() {
            // Without the languages, every text would be reported as unknown.
            return Err(Problems(problems));
        }
        let lock = sources
            .get(LOCK)
            .map(|text| Lock::parse(text, &mut problems))
            .unwrap_or_default();
        let files = sources
            .iter()
            .filter(|(name, _)| ![LANGUAGES, LOCK, GLOSSARY].contains(&name.as_str()))
            .map(|(name, text)| parse_file(name, text, &languages, &mut problems))
            .collect();
        if problems.is_empty() {
            Ok(Self {
                languages,
                files,
                lock,
            })
        } else {
            Err(Problems(problems))
        }
    }

    /// The released translations that are not based on the Japanese text of today.
    pub(crate) fn stale(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for file in &self.files {
            for item in &file.items {
                for language in self.languages.iter().filter(|language| language.released) {
                    let tag = &language.tag;
                    if tag == SOURCE || file.translation(item, tag).is_none() {
                        continue;
                    }
                    let recorded = self.lock.get(tag, &file.name, &item.name);
                    if recorded != Some(crate::lock::hash(&item.texts[SOURCE]).as_str()) {
                        problems.push(Problem::field(
                            &format!("{}.toml", file.name),
                            &item.name,
                            tag,
                            format!(
                                "いまの日本語をもとにした訳だという記録がありません。訳を確認してから \
                                 `cargo run -p openut-text -- accept --language {tag} {}.{}` を実行してください",
                                file.name, item.name
                            ),
                        ));
                    }
                }
            }
        }
        problems
    }

    pub(crate) fn language(&self, tag: &str) -> Option<&Language> {
        self.languages.iter().find(|language| language.tag == tag)
    }

    pub(crate) fn find(&self, file: &str, item: &str) -> Option<(&TextFile, &Item)> {
        let file = self.files.iter().find(|entry| entry.name == file)?;
        let item = file.items.iter().find(|entry| entry.name == item)?;
        Some((file, item))
    }
}

/// Parse one file and return its tables in the order they are written.
fn tables<'a>(
    file: &str,
    text: &'a str,
    problems: &mut Vec<Problem>,
) -> Vec<(String, DeTable<'a>)> {
    let document = match DeTable::parse(text) {
        Ok(document) => document.into_inner(),
        Err(error) => {
            problems.push(Problem::file(
                file,
                format!("TOML として読めません。{}", error.to_string().trim_end()),
            ));
            return Vec::new();
        }
    };
    let mut entries: Vec<_> = document.into_iter().collect();
    entries.sort_by_key(|(name, _)| name.span().start);
    entries
        .into_iter()
        .filter_map(|(name, value)| {
            let name = name.into_inner().into_owned();
            match value.into_inner() {
                DeValue::Table(table) => Some((name, table)),
                _ => {
                    problems.push(Problem::item(
                        file,
                        &name,
                        "`[名前]` の形の表で書いてください",
                    ));
                    None
                }
            }
        })
        .collect()
}

fn parse_languages(text: &str, problems: &mut Vec<Problem>) -> Vec<Language> {
    let found = problems.len();
    let mut languages = Vec::new();
    for (tag, table) in tables(LANGUAGES, text, problems) {
        if !valid_tag(&tag) {
            problems.push(Problem::item(
                LANGUAGES,
                &tag,
                "BCP 47 の名前で書いてください。中国語は `zh-Hans` のように文字の種類まで書きます",
            ));
        }
        let mut released = None;
        let mut values = BTreeMap::new();
        for (field, value) in table {
            let field = field.into_inner();
            match (&*field, value.into_inner()) {
                ("released", DeValue::Boolean(value)) => released = Some(value),
                ("name" | "guide" | "installer", DeValue::String(value))
                    if !value.trim().is_empty() =>
                {
                    values.insert(field.into_owned(), value.into_owned());
                }
                // A value of another kind is reported below, as a missing one.
                ("released" | "name" | "guide" | "installer", _) => {}
                _ => problems.push(Problem::field(LANGUAGES, &tag, &field, "知らない欄です")),
            }
        }
        if released.is_none() {
            problems.push(Problem::field(
                LANGUAGES,
                &tag,
                "released",
                "`true` か `false` を書いてください",
            ));
        }
        let mut value = |field| {
            values.remove(field).unwrap_or_else(|| {
                problems.push(Problem::field(
                    LANGUAGES,
                    &tag,
                    field,
                    "文字列で書いてください",
                ));
                String::new()
            })
        };
        languages.push(Language {
            released: released.unwrap_or_default(),
            name: value("name"),
            guide: value("guide"),
            installer: value("installer"),
            tag,
        });
    }
    if problems.len() == found
        && !languages
            .iter()
            .any(|language| language.tag == SOURCE && language.released)
    {
        problems.push(Problem::item(
            LANGUAGES,
            SOURCE,
            "日本語は、いつも `released = true` で書いてください",
        ));
    }
    languages
}

fn parse_file(
    file: &str,
    text: &str,
    languages: &[Language],
    problems: &mut Vec<Problem>,
) -> TextFile {
    let module = file.trim_end_matches(".toml");
    if !valid_identifier(module) {
        problems.push(Problem::file(
            file,
            "ファイルの名前は、英小文字、数字、`_` で書いてください（Rust のモジュールの名前になります）",
        ));
    }
    let mut parsed = TextFile {
        name: module.to_owned(),
        languages: None,
        items: Vec::new(),
    };
    let mut entries = tables(file, text, problems);
    if let Some(index) = entries.iter().position(|(name, _)| name == FILE_SETTINGS) {
        let (_, settings) = entries.remove(index);
        parsed.languages = parse_file_settings(file, settings, languages, problems);
    }
    for (name, table) in entries {
        let item = parse_item(file, &name, table, languages, problems);
        check_item(file, &parsed, &item, languages, problems);
        parsed.items.push(item);
    }
    parsed
}

fn parse_file_settings(
    file: &str,
    settings: DeTable<'_>,
    languages: &[Language],
    problems: &mut Vec<Problem>,
) -> Option<Vec<String>> {
    let mut listed = None;
    for (field, value) in settings {
        let field = field.into_inner();
        if field != "languages" {
            problems.push(Problem::field(
                file,
                FILE_SETTINGS,
                &field,
                "知らない欄です",
            ));
            continue;
        }
        listed = strings(value.into_inner());
        let message = match &listed {
            None => Some("言語の名前を並べて書いてください".to_owned()),
            Some(tags) => tags
                .iter()
                .find(|tag| !languages.iter().any(|language| language.tag == **tag))
                .map(|tag| format!("`{tag}` は languages.toml にない言語です"))
                .or_else(|| {
                    // The languages left out of the file show the English text.
                    [SOURCE, EXCLUDED_FALLBACK]
                        .iter()
                        .find(|tag| !tags.iter().any(|listed| listed == *tag))
                        .map(|tag| format!("`{tag}` を必ず入れてください"))
                }),
        };
        if let Some(message) = message {
            problems.push(Problem::field(file, FILE_SETTINGS, &field, message));
        }
    }
    listed
}

fn parse_item(
    file: &str,
    name: &str,
    table: DeTable<'_>,
    languages: &[Language],
    problems: &mut Vec<Problem>,
) -> Item {
    if !valid_identifier(name) {
        problems.push(Problem::item(
            file,
            name,
            "項目の名前は、英小文字、数字、`_` で書いてください（Rust の関数の名前になります）",
        ));
    }
    let mut item = Item {
        name: name.to_owned(),
        place: String::new(),
        when: String::new(),
        args: Vec::new(),
        texts: BTreeMap::new(),
    };
    for (field, value) in table {
        let field = field.into_inner().into_owned();
        let value = value.into_inner();
        if field == "args" {
            match strings(value) {
                Some(args) => item.args = args,
                None => problems.push(Problem::field(
                    file,
                    name,
                    &field,
                    "差し込む値の名前を並べて書いてください",
                )),
            }
            continue;
        }
        // The reason why a translation goes without a term of glossary.toml.
        let known = ["place", "when", "glossary_skip"].contains(&field.as_str());
        if !known && !languages.iter().any(|language| language.tag == field) {
            problems.push(Problem::field(
                file,
                name,
                &field,
                "知らない欄か、languages.toml にない言語です",
            ));
            continue;
        }
        let DeValue::String(value) = value else {
            problems.push(Problem::field(file, name, &field, "文字列で書いてください"));
            continue;
        };
        if value.trim().is_empty() {
            problems.push(Problem::field(file, name, &field, "空です"));
            continue;
        }
        match field.as_str() {
            "place" => item.place = value.into_owned(),
            "when" => item.when = value.into_owned(),
            "glossary_skip" => {}
            _ => {
                item.texts.insert(field, value.into_owned());
            }
        }
    }
    item
}

/// Check what needs the whole item or the settings of the file.
fn check_item(
    file: &str,
    settings: &TextFile,
    item: &Item,
    languages: &[Language],
    problems: &mut Vec<Problem>,
) {
    let mut report = |field: &str, message: String| {
        // The same field may already have a more exact message.
        if !problems.iter().any(|problem| {
            problem.file == file
                && problem.item.as_deref() == Some(&item.name)
                && problem.field.as_deref() == Some(field)
        }) {
            problems.push(Problem::field(file, &item.name, field, message));
        }
    };
    for (field, value) in [("place", &item.place), ("when", &item.when)] {
        if value.is_empty() {
            report(field, "書いてありません".to_owned());
        }
    }
    let args: BTreeSet<&str> = item.args.iter().map(String::as_str).collect();
    if args.len() != item.args.len() {
        report("args", "同じ名前が 2 つあります".to_owned());
    }
    // `language` is the first argument of every generated function.
    if let Some(name) = args
        .iter()
        .find(|name| !valid_identifier(name) || **name == "language")
    {
        report("args", format!("`{name}` は差し込む値の名前に使えません"));
    }
    for language in languages {
        let tag = language.tag.as_str();
        let Some(text) = item.texts.get(tag) else {
            if tag == SOURCE {
                report(tag, "日本語の文がありません".to_owned());
            } else if language.released && settings.has(tag) {
                report(tag, "公開している言語の文がありません".to_owned());
            }
            continue;
        };
        if !settings.has(tag) {
            report(
                tag,
                "このファイルの `_file` の languages にない言語です".to_owned(),
            );
        } else if text.trim() != text {
            report(tag, "文の頭か終わりに空白があります".to_owned());
        } else if tag != SOURCE && text.contains('|') {
            report(
                tag,
                "`|`（切れ目の候補）は日本語だけに書いてください".to_owned(),
            );
        } else if let Err(message) = check_placeholders(text, &args) {
            report(tag, message);
        }
    }
}

fn check_placeholders(text: &str, args: &BTreeSet<&str>) -> Result<(), String> {
    let used: BTreeSet<&str> = placeholders(text)?.into_iter().collect();
    if let Some(name) = used.difference(args).next() {
        return Err(format!("`{{{name}}}` は args にない名前です"));
    }
    if let Some(name) = args.difference(&used).next() {
        return Err(format!("args の `{name}` を差し込んでいません"));
    }
    Ok(())
}

fn placeholders(text: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once(['{', '}']) {
        let opened = rest.as_bytes()[rest.len() - after.len() - 1] == b'{';
        let Some((name, following)) = after
            .split_once('}')
            .filter(|(name, _)| opened && !name.contains('{'))
        else {
            return Err("対になっていない `{` か `}` があります".to_owned());
        };
        names.push(name);
        rest = following;
    }
    Ok(names)
}

fn strings(value: DeValue<'_>) -> Option<Vec<String>> {
    let DeValue::Array(values) = value else {
        return None;
    };
    values
        .into_iter()
        .map(|value| match value.into_inner() {
            DeValue::String(value) => Some(value.into_owned()),
            _ => None,
        })
        .collect()
}

fn valid_identifier(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !KEYWORDS.contains(&name)
}

fn valid_tag(tag: &str) -> bool {
    tag != "zh"
        && tag.starts_with(|first: char| first.is_ascii_lowercase())
        && tag
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests;
