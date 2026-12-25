use std::fmt::Write;

use crate::catalog::{Catalog, Item, Language, TextFile};

/// The Rust source that `build.rs` writes and the application includes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Generated {
    /// The `Language` type, from `languages.toml`.
    pub language: String,
    /// One module per file and one function per item.
    pub text: String,
}

pub fn generate(catalog: &Catalog) -> Generated {
    Generated {
        language: language(&catalog.languages),
        text: text(catalog),
    }
}

/// `zh-Hans` becomes `ZhHans`.
fn variant(tag: &str) -> String {
    tag.split('-')
        .map(|part| {
            let (first, rest) = part.split_at(1);
            first.to_ascii_uppercase() + rest
        })
        .collect()
}

fn language(languages: &[Language]) -> String {
    let variants: Vec<_> = languages
        .iter()
        .map(|language| variant(&language.tag))
        .collect();
    let mut source = format!(
        "/// A language of the screens and notices, from `languages.toml`.\n\
         #[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
         pub enum Language {{\n    {},\n}}\n\n\
         impl Language {{\n    \
         pub const ALL: [Self; {}] = [{}];\n",
        variants.join(",\n    "),
        variants.len(),
        variants
            .iter()
            .map(|variant| format!("Self::{variant}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    type Value = fn(&Language) -> String;
    let methods: [(&str, &str, &str, Value); 5] = [
        (
            "tag",
            "&'static str",
            "The BCP 47 name, such as `zh-Hans`.",
            |language| format!("{:?}", language.tag),
        ),
        (
            "released",
            "bool",
            "Whether people can choose this language.",
            |language| language.released.to_string(),
        ),
        (
            "name",
            "&'static str",
            "The name of the language in its own script.",
            |language| format!("{:?}", language.name),
        ),
        (
            "guide",
            "&'static str",
            "The folder of the guide pages for this language.",
            |language| format!("{:?}", language.guide),
        ),
        (
            "installer",
            "&'static str",
            "The name of this language in the installer.",
            |language| format!("{:?}", language.installer),
        ),
    ];
    for (name, kind, comment, value) in methods {
        let arms: String = languages
            .iter()
            .zip(&variants)
            .map(|(language, variant)| {
                format!("            Self::{variant} => {},\n", value(language))
            })
            .collect();
        source.push_str(&format!(
            "\n    /// {comment}\n    \
             pub const fn {name}(self) -> {kind} {{\n        \
             match self {{\n{arms}        }}\n    }}\n"
        ));
    }
    source.push_str("}\n");
    source
}

fn text(catalog: &Catalog) -> String {
    let mut source = String::new();
    for file in &catalog.files {
        writeln!(
            source,
            "/// `{}.toml`\npub mod {} {{\n    use super::Language;",
            file.name, file.name
        )
        .expect("writing to a string never fails");
        for item in &file.items {
            source.push_str(&function(catalog, file, item));
        }
        source.push_str("}\n");
    }
    source
}

fn function(catalog: &Catalog, file: &TextFile, item: &Item) -> String {
    // Languages without a text of their own share the arm of the fallback.
    let mut arms: Vec<(&str, Vec<String>)> = Vec::new();
    for language in &catalog.languages {
        let text = file.text(item, &language.tag);
        let pattern = format!("Language::{}", variant(&language.tag));
        match arms.iter_mut().find(|(shared, _)| *shared == text) {
            Some((_, patterns)) => patterns.push(pattern),
            None => arms.push((text, vec![pattern])),
        }
    }
    let arms: String = arms
        .into_iter()
        .map(|(text, patterns)| {
            let patterns = patterns.join(" | ");
            if item.args.is_empty() {
                format!("            {patterns} => {text:?},\n")
            } else {
                // The placeholders of the files are already those of `format!`.
                format!("            {patterns} => format!({text:?}),\n")
            }
        })
        .collect();
    let (constant, result) = if item.args.is_empty() {
        ("const ", "&'static str")
    } else {
        ("", "String")
    };
    let args: String = item
        .args
        .iter()
        .map(|name| format!(", {name}: impl ::std::fmt::Display"))
        .collect();
    format!(
        "\n    #[doc = {:?}]\n    \
         pub {constant}fn {}(language: Language{args}) -> {result} {{\n        \
         match language {{\n{arms}        }}\n    }}\n",
        format!(" {}: {}", item.place, item.when),
        item.name,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    /// `tests/generated.rs` compiles and calls these files. After an intended
    /// change of the generator, write them again with
    /// `OPENUT_TEXT_WRITE_FIXTURES=1 cargo test -p openut-text --lib`.
    #[test]
    fn the_compiled_fixtures_are_what_the_generator_writes() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let generated = generate(&Catalog::read(&fixtures.join("text")).unwrap());
        for (name, source) in [
            ("language.rs", generated.language),
            ("text.rs", generated.text),
        ] {
            let path = fixtures.join("generated").join(name);
            if std::env::var_os("OPENUT_TEXT_WRITE_FIXTURES").is_some() {
                fs::write(&path, &source).unwrap();
            }
            let compiled = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            assert_eq!(compiled, source, "{name}");
        }
    }
}
