use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use openut::steamvr_settings::{HubDriver, HubDriverError, HubToggle};
use serde_json::{Value, json};

const SECTION: &str = "driver_vive_ultimate_tracker";
const BACKUP_DIRECTORY: &str = "steamvr-settings-backup";

struct Fixture {
    root: PathBuf,
    settings: PathBuf,
    other_settings: PathBuf,
    registry: PathBuf,
    executable: PathBuf,
}

impl Fixture {
    fn new(settings: &Value) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = loop {
            let dir = std::env::temp_dir().join(format!(
                "openut-test-driver-hub-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create fixture: {error}"),
            }
        };
        let first = root.join("first config");
        let second = root.join("second config");
        let executable = root.join("openut.exe");
        for dir in [&first, &second, &root.join("openvr"), &root.join("OpenUT")] {
            fs::create_dir(dir).unwrap();
        }
        let fixture = Self {
            settings: first.join("steamvr.vrsettings"),
            other_settings: second.join("steamvr.vrsettings"),
            registry: root.join("openvr/openvrpaths.vrpath"),
            executable,
            root,
        };
        fixture.registrations(json!([
            fixture.executable.with_file_name("openut"),
            fixture.root.join("synthetic/vive_ultimate_tracker"),
        ]));
        fixture.write_settings(settings);
        fs::write(&fixture.other_settings, b"{}\n").unwrap();
        fixture
    }

    fn driver(&self) -> HubDriver {
        HubDriver::new(&self.root, &self.executable)
    }

    fn registrations(&self, external: Value) {
        let registry = json!({
            "config": [self.settings.parent().unwrap(), self.other_settings.parent().unwrap()],
            "external_drivers": external,
        });
        fs::write(&self.registry, registry.to_string()).unwrap();
    }

    fn toggle(&self, action: HubToggle) -> (Result<&'static str, HubDriverError>, String) {
        let mut logged = String::new();
        let result = self
            .driver()
            .toggle(action, || Ok(false), |line| logged = line.to_owned());
        assert_eq!(logged.lines().count(), 1, "command logs one line");
        assert!(!logged.contains(self.root.to_str().unwrap()));
        (result, logged)
    }

    fn settings(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.settings).unwrap()).unwrap()
    }

    fn write_settings(&self, settings: &Value) {
        fs::write(&self.settings, settings.to_string()).unwrap();
    }

    fn data(&self, name: &str) -> PathBuf {
        self.root.join("OpenUT").join(name)
    }

    fn backups(&self) -> Vec<PathBuf> {
        let mut entries: Vec<_> = fs::read_dir(self.data(BACKUP_DIRECTORY))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort_unstable();
        entries
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn only_the_first_registry_config_is_used() {
    let fixture = Fixture::new(&json!({"steamvr": {"unrelated": [1, 2]}}));
    let original = fs::read(&fixture.settings).unwrap();
    let registry = fs::read(&fixture.registry).unwrap();
    let second = fs::read(&fixture.other_settings).unwrap();
    let (off, _) = fixture.toggle(HubToggle::Off);
    assert!(off.is_ok());
    assert_eq!(
        fixture.settings(),
        json!({"steamvr": {"unrelated": [1, 2]}, (SECTION): {"enable": false}})
    );
    assert_eq!(fs::read(&fixture.registry).unwrap(), registry);
    assert_eq!(fs::read(&fixture.other_settings).unwrap(), second);
    assert_eq!(fs::read(&fixture.backups()[0]).unwrap(), original);
    let record = fs::read_to_string(fixture.data("hub-driver.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&record).unwrap(),
        json!({"schema": 1, "before": "no_section"})
    );
    assert!(
        fs::read_to_string(&fixture.settings)
            .unwrap()
            .contains("\n   \"driver_vive_ultimate_tracker\"")
    );

    let (on, _) = fixture.toggle(HubToggle::On);
    assert!(on.is_ok());
    assert_eq!(
        fixture.settings(),
        serde_json::from_slice::<Value>(&original).unwrap()
    );
    fs::remove_file(&fixture.settings).unwrap();
    assert_eq!(
        fixture.toggle(HubToggle::Off).0,
        Err(HubDriverError::MissingSettings)
    );
    assert_eq!(fs::read(&fixture.other_settings).unwrap(), second);
}

#[test]
fn malformed_registry_and_unsupported_settings_are_not_edited() {
    let fixture = Fixture::new(&json!({}));
    let before = fs::read(&fixture.settings).unwrap();
    for registry in [
        "{",
        "{}",
        r#"{"config":[]}"#,
        r#"{"config":"wrong shape"}"#,
        r#"{"config":["relative"]}"#,
        r#"{"config":[""]}"#,
    ] {
        fs::write(&fixture.registry, registry).unwrap();
        for action in [HubToggle::Off, HubToggle::On] {
            let error = fixture.toggle(action).0.unwrap_err();
            assert!(error.to_string().contains("steamvr.vrsettings の写し"));
            assert_eq!(fs::read(&fixture.settings).unwrap(), before);
        }
    }
    fixture.registrations(json!([]));
    for settings in [
        "{",
        "[]",
        r#"{"driver_vive_ultimate_tracker":false}"#,
        r#"{"driver_vive_ultimate_tracker":{"enable":"false"}}"#,
    ] {
        fs::write(&fixture.settings, settings).unwrap();
        assert_eq!(
            fixture.toggle(HubToggle::Off).0,
            Err(HubDriverError::InvalidSettings)
        );
        assert_eq!(fs::read_to_string(&fixture.settings).unwrap(), settings);
    }
    assert!(!fixture.data("hub-driver.json").exists());
    assert!(fixture.backups().is_empty());
}

#[test]
fn repeated_toggles_keep_the_first_record_and_restore_all_supported_states() {
    for (initial, restored, record) in [
        (json!({}), json!({}), "no_section"),
        (json!({(SECTION): {}}), json!({(SECTION): {}}), "no_enable"),
        (
            json!({(SECTION): {"late": 2}}),
            json!({(SECTION): {"late": 2}}),
            "no_enable",
        ),
        (
            json!({(SECTION): {"enable": true, "other": 1}}),
            json!({(SECTION): {"enable": true, "other": 1}}),
            "enabled",
        ),
        (
            json!({(SECTION): {"enable": false, "other": 1}}),
            json!({(SECTION): {"enable": true, "other": 1}}),
            "disabled",
        ),
    ] {
        let fixture = Fixture::new(&initial);
        for original in [&initial, &restored] {
            fixture.toggle(HubToggle::Off).0.unwrap();
            assert_eq!(fixture.settings()[SECTION]["enable"], false);
            let journal = fixture.data("hub-driver.json");
            let saved = fs::read(&journal).unwrap();
            let expected = if record == "disabled" && original[SECTION]["enable"] == true {
                "enabled"
            } else {
                record
            };
            assert_eq!(
                serde_json::from_slice::<Value>(&saved).unwrap()["before"],
                expected
            );
            let backup_count = fixture.backups().len();
            if original[SECTION]["enable"] == false {
                assert_eq!(backup_count, 0);
                assert_eq!(
                    fs::read_to_string(&fixture.settings).unwrap(),
                    original.to_string()
                );
            }
            let bytes = fs::read(&fixture.settings).unwrap();
            assert_eq!(
                fixture.toggle(HubToggle::Off).0,
                Ok("すでに切ってあります。")
            );
            assert_eq!(fs::read(&fixture.settings).unwrap(), bytes);
            assert_eq!(fs::read(&journal).unwrap(), saved);
            assert_eq!(fixture.backups().len(), backup_count);
            fixture.toggle(HubToggle::On).0.unwrap();
            assert_eq!(fixture.settings(), restored);
            assert!(!journal.exists());
        }
    }
}

#[test]
fn restore_preserves_keys_added_after_disable() {
    let fixture = Fixture::new(&json!({"unrelated": {"enabled": true}}));
    fixture.toggle(HubToggle::Off).0.unwrap();
    let mut after = fixture.settings();
    after[SECTION]["added"] = json!([0, null]);
    fixture.write_settings(&after);
    fixture.toggle(HubToggle::On).0.unwrap();
    assert_eq!(
        fixture.settings(),
        json!({"unrelated": {"enabled": true}, (SECTION): {"added": [0, null]}})
    );
}

#[test]
fn missing_and_unreadable_records_only_enable_an_explicitly_disabled_driver() {
    for invalid_record in [
        None,
        Some("{"),
        Some(r#"{"schema":2,"before":"enabled"}"#),
        Some(r#"{"schema":1,"before":"future"}"#),
    ] {
        for initial in [
            json!({}),
            json!({(SECTION): {"enable": true}}),
            json!({(SECTION): {"enable": false}}),
        ] {
            let fixture = Fixture::new(&initial);
            let record = fixture.data("hub-driver.json");
            if let Some(invalid) = invalid_record {
                fs::write(&record, invalid).unwrap();
            }
            let before = fs::read(&fixture.settings).unwrap();
            fixture.toggle(HubToggle::On).0.unwrap();
            assert!(!record.exists());
            assert!(fixture.backups().is_empty());
            if initial[SECTION]["enable"] == false {
                assert_eq!(fixture.settings()[SECTION]["enable"], true);
            } else {
                assert_eq!(fs::read(&fixture.settings).unwrap(), before);
            }
        }
    }
}

#[test]
fn disable_replaces_only_an_unreadable_record() {
    let fixture = Fixture::new(&json!({(SECTION): {"enable": true}}));
    let record = fixture.data("hub-driver.json");
    fs::write(&record, b"{").unwrap();
    let (outcome, logged) = fixture.toggle(HubToggle::Off);
    assert!(outcome.is_ok());
    assert!(logged.contains("読めない記録を書き直しました"));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&record).unwrap()).unwrap()["before"],
        "enabled"
    );
}

#[test]
fn running_steamvr_or_unavailable_probe_leaves_files_untouched() {
    let fixture = Fixture::new(&json!({(SECTION): {"enable": false}}));
    let bytes = fs::read(&fixture.settings).unwrap();
    let record = fixture.data("hub-driver.json");
    fs::write(&record, b"preserve this fixture").unwrap();
    for action in [HubToggle::Off, HubToggle::On] {
        let driver = fixture.driver();
        let running = driver.toggle(action, || Ok(true), |_| {}).unwrap_err();
        assert_eq!(
            running.to_string(),
            "SteamVR を終了してから、もう一度実行してください。"
        );
        let unknown = driver.toggle(
            action,
            || Err(io::Error::other("synthetic process failure")),
            |_| {},
        );
        assert_eq!(unknown, Err(HubDriverError::ProcessUnavailable));
        assert_eq!(fs::read(&fixture.settings).unwrap(), bytes);
        assert_eq!(fs::read(&record).unwrap(), b"preserve this fixture");
        assert!(fixture.backups().is_empty());
    }
}

#[test]
fn keeps_five_newest_backups_without_removing_unrelated_files() {
    let fixture = Fixture::new(&json!({}));
    let folder = fixture.data(BACKUP_DIRECTORY);
    fs::create_dir(&folder).unwrap();
    let unrelated = folder.join("steamvr.vrsettings.keep");
    fs::write(&unrelated, b"unrelated").unwrap();
    for i in 0..8 {
        fixture.write_settings(&json!({"synthetic": i}));
        fixture.toggle(HubToggle::Off).0.unwrap();
        fixture.toggle(HubToggle::On).0.unwrap();
    }
    let copies: Vec<_> = fixture
        .backups()
        .into_iter()
        .filter(|path| path != &unrelated)
        .map(|path| {
            serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["synthetic"]
                .as_i64()
                .unwrap()
        })
        .collect();
    assert_eq!(copies, [3, 4, 5, 6, 7]);
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
}

#[test]
fn status_and_startup_notice_read_without_disclosing_paths() {
    let fixture = Fixture::new(&json!({(SECTION): {"enable": true}}));
    let driver = fixture.driver();
    let before = fs::read(&fixture.settings).unwrap();
    let status = driver.status(Some(true)).unwrap();
    for visible in [
        "OpenUT ドライバーの登録　あり",
        "VIVE Hub ドライバーの登録　あり",
        "enable　true",
        "記録　なし",
        "SteamVR　動作中",
    ] {
        assert!(status.contains(visible), "missing {visible}");
    }
    assert!(!status.contains(fixture.root.to_str().unwrap()));
    assert!(
        driver
            .startup_notice()
            .unwrap()
            .contains("openut driver hub-off")
    );
    assert_eq!(fs::read(&fixture.settings).unwrap(), before);
    assert!(!fixture.data("hub-driver.json").exists());
    fixture.write_settings(&json!({}));
    assert!(driver.startup_notice().is_some());
    fixture.toggle(HubToggle::Off).0.unwrap();
    assert!(driver.startup_notice().is_none());
    assert!(
        driver
            .status(None)
            .unwrap()
            .contains("元に戻すための記録　あり")
    );
    fs::write(fixture.data("hub-driver.json"), b"{").unwrap();
    assert!(
        driver
            .status(Some(false))
            .unwrap()
            .contains("元に戻すための記録　読めません")
    );
    fixture.registrations(json!([
        "C:/synthetic/my_vive_ultimate_tracker",
        "invalid\u{0}"
    ]));
    fixture.write_settings(&json!({}));
    assert!(driver.startup_notice().is_none());
}

#[cfg(windows)]
#[test]
fn windows_cli_status_reads_only_the_selected_fixture() {
    use std::path::Path;
    use std::process::Command;

    let fixture = Fixture::new(&json!({(SECTION): {"enable": false}}));
    let before = fs::read(&fixture.settings).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_openut"));
    fixture.registrations(json!([
        executable.with_file_name("openut"),
        fixture.root.join("synthetic/vive_ultimate_tracker"),
    ]));
    let output = Command::new(executable)
        .args(["driver", "status"])
        .env("LOCALAPPDATA", &fixture.root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let status = String::from_utf8(output.stdout).unwrap();
    assert!(status.contains("VIVE Hub ドライバーの登録　あり"));
    assert!(status.contains("enable　false"));
    assert!(!status.contains(fixture.root.to_str().unwrap()));
    assert!(!fixture.data("hub-driver.json").exists());
    assert_eq!(fs::read(&fixture.settings).unwrap(), before);
}
