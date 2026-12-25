//! Checks the wording files of this repository.

use std::path::Path;

use openut_text::{Catalog, TEXT_DIR, cli};

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

#[test]
fn the_check_command_passes() {
    cli::run(&["check".to_owned()], root()).unwrap();
}

#[test]
fn tracker_names_and_durations_are_written_once_in_the_common_file() {
    let catalog = Catalog::read(&root().join(TEXT_DIR)).unwrap();
    for (name, text) in [
        ("tracker_number_tail", "トラッカー{number}（…{tail}）"),
        ("tracker_number", "トラッカー{number}"),
        ("tracker_tail", "トラッカー（…{tail}）"),
        ("tracker_host", "★マークのトラッカー"),
        ("tracker", "トラッカー"),
        (
            "duration_hours_minutes_seconds",
            "{hours}時間{minutes}分{seconds}秒",
        ),
        ("duration_hours_minutes", "{hours}時間{minutes}分"),
        ("duration_hours_seconds", "{hours}時間{seconds}秒"),
        ("duration_hours", "{hours}時間"),
        ("duration_minutes_seconds", "{minutes}分{seconds}秒"),
        ("duration_minutes", "{minutes}分"),
        ("duration_seconds", "{seconds}秒"),
    ] {
        let found: Vec<_> = catalog
            .files
            .iter()
            .flat_map(|file| file.items.iter().map(move |item| (file, item)))
            .filter(|(_, item)| item.texts["ja"] == text)
            .map(|(file, item)| (file.name.as_str(), item.name.as_str()))
            .collect();
        assert_eq!(found, [("common", name)], "{text}");
    }
}
