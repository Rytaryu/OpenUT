use std::collections::BTreeSet;
use std::path::Path;
use std::{fs, io};

use crate::catalog::Catalog;

/// The items that no Rust source calls as `<file>::<item>`.
///
/// A tidy-up list: a text may be added before the code that shows it.
pub(crate) fn unused(catalog: &Catalog, root: &Path) -> io::Result<Vec<String>> {
    let modules: BTreeSet<&str> = catalog
        .files
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    let mut used = BTreeSet::new();
    for folder in ["src", "crates"] {
        visit(&root.join(folder), &mut |source| {
            collect(source, &modules, &mut used);
        })?;
    }
    Ok(catalog
        .files
        .iter()
        .flat_map(|file| {
            file.items
                .iter()
                .map(move |item| format!("{}::{}", file.name, item.name))
        })
        .filter(|path| !used.contains(path))
        .map(|path| path.replace("::", "."))
        .collect())
}

fn visit(folder: &Path, read: &mut impl FnMut(&str)) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            // This crate only has example names in its tests.
            if !path.ends_with("openut-text") {
                visit(&path, read)?;
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            read(&fs::read_to_string(&path)?);
        }
    }
    Ok(())
}

fn collect(source: &str, modules: &BTreeSet<&str>, used: &mut BTreeSet<String>) {
    let word = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
    for (index, _) in source.match_indices("::") {
        let before = &source[..index];
        let module = &before[before.trim_end_matches(word).len()..];
        if modules.contains(module) {
            let after = &source[index + 2..];
            let name = &after[..after.len() - after.trim_start_matches(word).len()];
            used.insert(format!("{module}::{name}"));
        }
    }
}
