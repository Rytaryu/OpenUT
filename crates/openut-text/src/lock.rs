use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::catalog::{Catalog, LOCK};
use crate::problem::Problem;

const HEADER: &str = "\
# 訳ごとに、もとにした日本語の SHA-256 の先頭 12 桁を書く（docs/design/localization.md の 3.6）。
# 手で直さず、訳を確認してから次のコマンドで書き直す。
# cargo run -p openut-text -- accept --language <言語> <ファイル>.<項目>
";

/// Which Japanese text each translation is based on: language, file and item.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Lock(BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>);

impl Lock {
    pub(crate) fn parse(text: &str, problems: &mut Vec<Problem>) -> Self {
        toml::from_str(text).map_or_else(
            |error| {
                problems.push(Problem::file(
                    LOCK,
                    format!("記録として読めません。{}", error.to_string().trim_end()),
                ));
                Self::default()
            },
            Self,
        )
    }

    pub(crate) fn get(&self, language: &str, file: &str, item: &str) -> Option<&str> {
        self.0
            .get(language)?
            .get(file)?
            .get(item)
            .map(String::as_str)
    }

    pub(crate) fn set(&mut self, language: &str, file: &str, item: &str, source: &str) {
        self.0
            .entry(language.to_owned())
            .or_default()
            .entry(file.to_owned())
            .or_default()
            .insert(item.to_owned(), hash(source));
    }

    /// Forget the translations that were removed or renamed.
    pub(crate) fn prune(&mut self, catalog: &Catalog) {
        for (language, files) in &mut self.0 {
            for (file, items) in files.iter_mut() {
                items.retain(|item, _| {
                    catalog
                        .find(file, item)
                        .is_some_and(|(file, item)| file.translation(item, language).is_some())
                });
            }
        }
    }

    /// The contents of `lock.toml`, in the same order on every PC.
    pub(crate) fn render(&self) -> String {
        let mut text = HEADER.to_owned();
        for (language, files) in &self.0 {
            for (file, items) in files.iter().filter(|(_, items)| !items.is_empty()) {
                text.push_str(&format!("\n[{language}.{file}]\n"));
                for (item, hash) in items {
                    text.push_str(&format!("{item} = \"{hash}\"\n"));
                }
            }
        }
        text
    }
}

/// The first 12 digits of the SHA-256 of a Japanese text.
pub(crate) fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
