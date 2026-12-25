use crate::catalog::{Catalog, SOURCE};

/// List the translations of one language as a Markdown table.
///
/// The blind table is for writing the meaning back in Japanese without having
/// seen the original, so it has neither the name of an item nor its `when`
/// (docs/design/localization.md 9.4). Both tables use the same numbers.
pub(crate) fn table(catalog: &Catalog, language: &str, blind: bool) -> Result<String, String> {
    if language == SOURCE || catalog.language(language).is_none() {
        return Err(format!("`{language}` の訳はありません"));
    }
    let mut table = if blind {
        "| 番号 | 場所 | 訳文 |\n|---|---|---|\n".to_owned()
    } else {
        "| 番号 | 項目 | 出るとき | 日本語 | 訳文 |\n|---|---|---|---|---|\n".to_owned()
    };
    let items = catalog
        .files
        .iter()
        .flat_map(|file| file.items.iter().map(move |item| (file, item)));
    for (number, (file, item)) in (1..).zip(items) {
        if !file.has(language) {
            continue;
        }
        let translation = file.translation(item, language);
        let row = match (blind, translation) {
            (true, None) => continue,
            (true, Some(text)) => {
                format!("| {number} | {} | {} |\n", cell(&item.place), cell(text))
            }
            (false, text) => format!(
                "| {number} | {}.{} | {} | {} | {} |\n",
                file.name,
                item.name,
                cell(&item.when),
                cell(&item.texts[SOURCE]),
                text.map_or_else(|| "（訳なし）".to_owned(), cell),
            ),
        };
        table.push_str(&row);
    }
    Ok(table)
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', "<br>")
}
