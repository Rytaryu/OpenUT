use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const DESIGN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/design/setup-voice.md"
));
const SCRIPT_TOML: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/design/ui/voice/script.toml"
));
const REFERENCE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fixture(PathBuf);

impl Fixture {
    fn new(ready: &[&str]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "openut-voice-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let fixture = Self(dir);
        let mut document = parse_table(SCRIPT, SCRIPT_TOML).unwrap();
        document
            .get_mut("_voice")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .insert(
                "ready".to_owned(),
                toml::Value::Array(
                    ready
                        .iter()
                        .map(|tag| toml::Value::String((*tag).to_owned()))
                        .collect(),
                ),
            );
        for (name, line) in document
            .iter_mut()
            .filter(|(name, _)| name.as_str() != "_voice")
        {
            for tag in ready {
                line.as_table_mut()
                    .unwrap()
                    .insert((*tag).to_owned(), toml::Value::String("確認用".to_owned()));
                fixture.wav(tag, name, &[1200; 241]);
            }
        }
        fs::write(fixture.0.join(SCRIPT), toml::to_string(&document).unwrap()).unwrap();
        fs::write(fixture.0.join(LOCK), "").unwrap();
        fixture
    }

    fn wav(&self, tag: &str, line: &str, samples: &[i16]) {
        fs::create_dir_all(self.0.join(tag)).unwrap();
        fs::write(path(&self.0, tag, line), wav_bytes(samples)).unwrap();
    }

    fn update_script(&self, update: impl FnOnce(&mut Table)) {
        let mut script = parse_table(SCRIPT, &read_file(&self.0, SCRIPT).unwrap()).unwrap();
        update(&mut script);
        fs::write(self.0.join(SCRIPT), toml::to_string(&script).unwrap()).unwrap();
    }

    fn record(&self, catalog: &Catalog, tag: &str, lines: &[&str]) -> Result<(), Problems> {
        record(
            &self.0,
            catalog,
            tag,
            "Model",
            "version 1",
            REFERENCE,
            lines,
        )
    }

    fn check(&self, catalog: &Catalog) -> Result<Vec<Asset>, Problems> {
        check(&self.0, catalog)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let byte_count = u32::try_from(samples.len() * 2).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + byte_count).to_le_bytes());
    wav.extend_from_slice(
        b"WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data",
    );
    wav.extend_from_slice(&byte_count.to_le_bytes());
    wav.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    wav
}

fn catalog() -> Catalog {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Catalog::read(&root.join(crate::TEXT_DIR)).expect("the real screen references resolve")
}

fn problem(result: Result<Vec<Asset>, Problems>, name: &str, field: Option<&str>, hint: &str) {
    assert!(
        result.expect_err(hint).0.iter().any(|problem| {
            problem.item.as_deref() == Some(name)
                && problem.field.as_deref() == field
                && problem.message.contains(hint)
        }),
        "expected error for {name}/{field:?}: {hint}"
    );
}

#[test]
fn shipped_manifest_matches_the_design_and_enables_no_audio() {
    let catalog = catalog();
    let manifest = Manifest::parse(SCRIPT_TOML, &catalog).unwrap();
    let mut design_lines = Vec::new();
    for row in DESIGN
        .split("## 4.")
        .nth(1)
        .unwrap()
        .split("## 5.")
        .next()
        .unwrap()
        .lines()
    {
        let columns: Vec<_> = row.split('|').collect();
        if columns.len() != 6 || !columns[1].trim().starts_with('`') {
            continue;
        }
        let max_s = columns[4].trim().parse::<f64>().unwrap();
        for name in columns[1].split('`').skip(1).step_by(2) {
            design_lines.push(name);
            assert_eq!(manifest.lines.get(name).unwrap().max_s, max_s, "{name}");
        }
    }
    assert_eq!(design_lines, LINE_IDS);
    assert_eq!(manifest.lines.len(), 23);
    assert!(manifest.ready.is_empty());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(check(&root.join(VOICE_DIR), &catalog).unwrap().is_empty());
}

#[test]
fn invalid_manifest_names_fields_and_references_are_rejected() {
    let catalog = catalog();
    let fixture = Fixture::new(&[]);
    fixture.update_script(|script| {
        script.remove("stopped");
        script.insert("unlisted".to_owned(), toml::Value::Table(Table::new()));
        let line = script.get_mut("identify").unwrap().as_table_mut().unwrap();
        line.insert("typo".to_owned(), toml::Value::String("unused".to_owned()));
        line.insert(
            "screen".to_owned(),
            toml::Value::Array(vec![toml::Value::String("setup.absent".to_owned())]),
        );
    });
    problem(fixture.check(&catalog), "stopped", None, "項目がありません");
    problem(
        fixture.check(&catalog),
        "unlisted",
        None,
        "知らない音声の項目",
    );
    problem(
        fixture.check(&catalog),
        "identify",
        Some("typo"),
        "知らない欄",
    );
    problem(
        fixture.check(&catalog),
        "identify",
        Some("screen"),
        "setup.absent",
    );
}

#[test]
fn only_ready_languages_require_complete_text_wave_and_lock() {
    let catalog = catalog();
    let incomplete = Fixture::new(&[]);
    incomplete.wav("ja", "identify", &[500; 72]);
    assert!(incomplete.check(&catalog).unwrap().is_empty());

    let ready = Fixture::new(&["ja"]);
    ready.update_script(|script| {
        script
            .get_mut("identify")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .remove("ja");
    });
    fs::remove_file(path(&ready.0, "ja", "hold_still")).unwrap();
    problem(
        ready.check(&catalog),
        "identify",
        Some("ja"),
        "読み上げる文がありません",
    );
    problem(
        ready.check(&catalog),
        "hold_still",
        Some("ja"),
        "WAV を読めません",
    );
    problem(
        ready.check(&catalog),
        "center",
        Some("ja"),
        "音声の記録がありません",
    );
}

#[test]
fn wav_errors_identify_the_language_and_line() {
    let catalog = catalog();
    let fixture = Fixture::new(&["ja"]);
    fixture.record(&catalog, "ja", &[]).unwrap();
    let mut invalid_format = wav_bytes(&[1200; 20]);
    invalid_format[22] = 2; // Stereo.
    fs::write(path(&fixture.0, "ja", "identify"), invalid_format).unwrap();
    fixture.wav("ja", "scan_next", &vec![1200; 60_001]);
    let mut start = vec![103; 2401];
    start.push(104);
    fixture.wav("ja", "hold_still", &start);
    start.reverse();
    fixture.wav("ja", "center", &start);
    fixture.wav("ja", "center_level", &[-18_427; 24]);
    fixture.wav("ja", "crouch", &[1000; 48]);

    problem(fixture.check(&catalog), "identify", Some("ja"), "モノラル");
    problem(
        fixture.check(&catalog),
        "scan_next",
        Some("ja"),
        "長さの上限",
    );
    problem(
        fixture.check(&catalog),
        "hold_still",
        Some("ja"),
        "先頭の無音",
    );
    problem(fixture.check(&catalog), "center", Some("ja"), "末尾の無音");
    problem(
        fixture.check(&catalog),
        "center_level",
        Some("ja"),
        "ピーク",
    );
    problem(
        fixture.check(&catalog),
        "crouch",
        Some("ja"),
        "WAV の記録と一致しません",
    );
}

#[test]
fn wav_accepts_exact_boundaries_and_reports_whole_milliseconds() {
    let mut samples = vec![103; 2400];
    samples.extend([104, -18_426, 18_426]);
    samples.extend([0; 2400]);
    let bytes = wav_bytes(&samples);
    assert_eq!(
        wav::duration_ms(&bytes, samples.len() as f64 / 24_000.0),
        Ok(201)
    );
    assert!(wav::duration_ms(&bytes, (samples.len() - 1) as f64 / 24_000.0).is_err());
    assert_eq!(wav::duration_ms(&wav_bytes(&[1500; 240]), 1.0), Ok(10));
    assert_eq!(wav::duration_ms(&wav_bytes(&[1500; 241]), 1.0), Ok(11));
    assert!(wav::duration_ms(&bytes[..bytes.len() - 1], 1.0).is_err());
}

#[test]
fn accept_updates_only_the_screen_digest_and_cannot_hide_changed_text() {
    let mut catalog = catalog();
    let fixture = Fixture::new(&["ja"]);
    fixture.record(&catalog, "ja", &[]).unwrap();
    let before = read(&fixture.0, &catalog).unwrap().1;
    let (_, item) = catalog.find("setup", "replace_existing_map").unwrap();
    let item_name = item.name.clone();
    catalog
        .files
        .iter_mut()
        .find(|file| file.name == "setup")
        .unwrap()
        .items
        .iter_mut()
        .find(|item| item.name == item_name)
        .unwrap()
        .texts
        .insert("ja".to_owned(), "画面の変更".to_owned());

    problem(
        fixture.check(&catalog),
        "identify",
        Some("ja"),
        "画面の日本語の記録",
    );
    let old_bytes = fs::read(fixture.0.join(LOCK)).unwrap();
    assert!(accept(&fixture.0, &catalog, "ja", &[]).is_err());
    assert_eq!(fs::read(fixture.0.join(LOCK)).unwrap(), old_bytes);
    accept(&fixture.0, &catalog, "ja", &["identify"]).unwrap();
    let after = read(&fixture.0, &catalog).unwrap().1;
    let old = &before.0["ja"].lines["identify"];
    let new = &after.0["ja"].lines["identify"];
    assert_ne!(old.screen, new.screen);
    assert_eq!((&old.text, &old.wav), (&new.text, &new.wav));
    fixture.check(&catalog).unwrap();

    fixture.update_script(|script| {
        script
            .get_mut("identify")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .insert(
                "ja".to_owned(),
                toml::Value::String("音声の変更".to_owned()),
            );
    });
    let old_bytes = fs::read(fixture.0.join(LOCK)).unwrap();
    assert!(accept(&fixture.0, &catalog, "ja", &["identify"]).is_err());
    assert!(fixture.record(&catalog, "ja", &["identify"]).is_err());
    assert_eq!(fs::read(fixture.0.join(LOCK)).unwrap(), old_bytes);
    problem(
        fixture.check(&catalog),
        "identify",
        Some("ja"),
        "読み上げる文の記録",
    );
    fixture.wav("ja", "identify", &[2000; 24]);
    fixture.record(&catalog, "ja", &["identify"]).unwrap();
    fixture.check(&catalog).unwrap();
}

#[test]
fn only_ready_and_released_languages_are_returned_and_unreleased_ready_is_checked() {
    let mut catalog = catalog();
    for language in &mut catalog.languages {
        language.released = language.tag == "ja" || language.tag == "ko";
    }
    let fixture = Fixture::new(&["ja", "en"]);
    fixture.record(&catalog, "ja", &[]).unwrap();
    fixture.record(&catalog, "en", &[]).unwrap();
    fixture.wav("ko", "identify", &[1200; 48]);
    let included = fixture.check(&catalog).unwrap();
    assert_eq!(included.len(), 23);
    assert!(
        included
            .iter()
            .all(|asset| asset.language == "ja" && asset.duration_ms == 11)
    );
    fixture.wav("en", "identify", &[-18_427; 24]);
    problem(fixture.check(&catalog), "identify", Some("en"), "ピーク");
}
