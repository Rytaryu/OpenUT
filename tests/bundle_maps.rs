use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-maps-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(input: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.args(["bundle", "maps"]).arg(input);
    if !args.contains(&"--date") {
        command.args(["--date", "2027-01-03"]);
    }
    command.args(args).output().unwrap()
}

fn json_output(input: &Path, args: &[&str]) -> (Value, String) {
    let mut options = vec!["--format", "json"];
    options.extend_from_slice(args);
    let output = command(input, &options);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    (serde_json::from_str(&text).unwrap(), text)
}

fn load(id: &str, created: &str, last_read: &str) -> String {
    format!("[LoadMapsInMultiMap] map id:{id}, kf:200, mp:4000, t:{created}, last_t:{last_read}\n")
}

fn save(id: &str, created: &str, kf: u64, order: u64) -> String {
    format!(
        "[SaveMapsInMultiMap] id:{id}, kf:{kf}, mp:6000, t:{created}, last_t:01-02 21:30:00.123, order:{order}\n"
    )
}

fn info(fov: f64, matched: &str) -> String {
    format!("[MapInfo]: FOV: {fov} % isNew: 0 matched: {matched}\n")
}

const CREATED: &str = "12-30 20:00:00.456";
const READ_AT: &str = "01-02 21:30:00.123";
const PREPARE: &str = "[PrepareLoadMap] Has received host map UUID.\n";
const END: &str = "[INFO] Saving Room Setup\n";

#[test]
fn folder_rotation_preserves_one_session_and_private_read_only_json_and_text() {
    let scratch = Scratch::new();
    let before = format!(
        "private-prefix /private/location position=123.456 {PREPARE}{}{}",
        info(65.0, "10101010101010"),
        load("private-map-id", CREATED, READ_AT).trim_end(),
    );
    let after = format!(
        "\u{feff}{}{END}{}",
        info(72.5, "11111111111111"),
        save("private-map-id", CREATED, 240, 2),
    );
    let second = scratch.write("private-folder/slam.log.b", &after);
    let first = scratch.write("private-folder/slam.log.a", &before);
    scratch.write(
        "private-folder/debug.csv",
        load("ignored-map", CREATED, READ_AT),
    );
    fs::create_dir_all(scratch.0.join("private-folder/slam.log.directory")).unwrap();
    let directory = first.parent().unwrap();
    let (rows, rendered) = json_output(directory, &["--device-index", "7"]);
    assert_eq!(
        rows,
        json!([{
            "device_index": 7, "session": 0, "role": "client", "map": "MAP-A",
            "map_created": "2026-12-30 20:00:00.456",
            "loaded": {"kf": 200, "mp": 4000, "at": "2027-01-02 21:30:00.123"},
            "saved": {"kf": 240, "mp": 6000, "at": null, "order": 2},
            "fov_first": 65.0, "fov_last": 72.5,
            "matched_first": "10101010101010", "matched_last": "11111111111111"
        }])
    );
    let text = command(directory, &["--device-index", "7", "--format", "text"]);
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    for expected in [
        "トラッカー 7",
        "セッション 0",
        "MAP-A",
        "role client",
        "2026-12-30 20:00:00.456",
        "kf=200 mp=4000 at=2027-01-02 21:30:00.123",
        "kf=240 mp=6000 at=不明 order=2",
        "fov_first=65",
        "fov_last=72.5",
        "matched_first=10101010101010",
        "matched_last=11111111111111",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert_eq!(text.lines().count(), 1);
    let default = command(directory, &["--device-index", "7"]);
    assert_eq!(default.stdout, text.as_bytes());
    for private in [
        "private-map-id",
        "private-folder",
        "/private/location",
        "123.456",
        "slam.log",
    ] {
        assert!(!rendered.contains(private));
        assert!(!text.contains(private));
    }
    assert_eq!(fs::read(&first).unwrap(), before.as_bytes());
    assert_eq!(fs::read(second).unwrap(), after.as_bytes());
    assert_eq!(fs::read_dir(directory).unwrap().count(), 4);
}

#[test]
fn maps_use_id_and_creation_time_with_shared_alias_and_per_session_metrics() {
    let scratch = Scratch::new();
    let newer = "12-31 20:00:00.456";
    let path = scratch.write(
        "slam.log",
        format!(
            "{}{}{}{}{}{}{}{}{}{}{}{PREPARE}{}{END}{}{}",
            info(10.0, "00000000000001"),
            load("private-A", CREATED, READ_AT),
            info(20.0, "00000000000010"),
            load("private-A", newer, READ_AT),
            info(30.0, "00000000000100"),
            load("private-B", CREATED, READ_AT),
            info(40.0, "00000000001000"),
            save("private-B", CREATED, 250, 1),
            save("private-B", CREATED, 260, 2),
            load("private-A", CREATED, READ_AT),
            info(50.0, "00000000010000"),
            load("private-A", CREATED, READ_AT),
            save("private-A", CREATED, 300, 3),
            info(60.0, "00000000100000"),
        ),
    );
    let (rows, rendered) = json_output(&path, &[]);
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(
        rows.iter()
            .map(|row| row["session"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 0, 0, 1, 2, 3]
    );
    assert_eq!(
        rows.iter()
            .map(|row| row["map"].as_str())
            .collect::<Vec<_>>(),
        [
            Some("MAP-A"),
            Some("MAP-A"),
            Some("MAP-B"),
            Some("MAP-A"),
            Some("MAP-A"),
            None
        ]
    );
    assert_eq!(rows[1]["map_created"], "2026-12-31 20:00:00.456");
    assert_eq!(rows[0]["fov_first"], 10.0);
    assert_eq!(rows[0]["fov_last"], 20.0);
    assert_eq!(rows[1]["fov_first"], 30.0);
    assert_eq!(rows[2]["fov_first"], 40.0);
    assert_eq!(rows[2]["saved"]["kf"], 260);
    assert_eq!(rows[2]["saved"]["order"], 2);
    assert_eq!(rows[3]["fov_first"], 50.0);
    assert_eq!(rows[4]["role"], "client");
    assert_eq!(rows[4]["saved"]["kf"], 300);
    assert_eq!(rows[5]["fov_first"], 60.0);
    for row in rows.iter().filter(|row| row["session"] != 2) {
        assert!(row["role"].is_null());
    }
    assert!(rows.iter().all(|row| row["device_index"] == 0));
    assert!(!rendered.contains("private-"));
}

#[test]
fn repeated_same_map_load_starts_a_new_session_without_end_marker() {
    let scratch = Scratch::new();
    let path = scratch.write(
        "slam.log",
        format!(
            "{}{}{}{}",
            load("private-A", CREATED, READ_AT),
            load("private-B", CREATED, READ_AT),
            load("private-A", CREATED, READ_AT),
            load("private-B", CREATED, READ_AT),
        ),
    );
    let (rows, _) = json_output(&path, &[]);
    assert_eq!(
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| row["session"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 0, 1, 1]
    );
}

#[test]
fn direct_input_ignores_neighbors_and_unreadable_time_only_clears_its_field() {
    let scratch = Scratch::new();
    let path = scratch.write(
        "single-input",
        format!(
            "2099-01-01 00:00:00 {}{}{}",
            load("private-A", "invalid-private-time", READ_AT),
            save("private-A", "invalid-private-time", 250, 3),
            load("private-B", CREATED, "private-unreadable-time"),
        ),
    );
    scratch.write("slam.log", load("ignored-map", CREATED, READ_AT));
    let (rows, rendered) = json_output(&path, &["--device-index", "4294967295"]);
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["device_index"], u32::MAX);
    assert_eq!(rows[0]["session"], 0);
    assert!(rows[0]["map_created"].is_null());
    assert_eq!(rows[0]["loaded"]["kf"], 200);
    assert_eq!(rows[0]["loaded"]["at"], "2027-01-02 21:30:00.123");
    assert_eq!(rows[0]["saved"]["order"], 3);
    assert!(rows[0]["saved"]["at"].is_null());
    assert_eq!(rows[1]["session"], 1);
    assert_eq!(rows[1]["map_created"], "2026-12-30 20:00:00.456");
    assert_eq!(rows[1]["loaded"]["mp"], 4000);
    assert!(rows[1]["loaded"]["at"].is_null());
    for private in ["private-", "2099", "ignored-map", "single-input"] {
        assert!(!rendered.contains(private));
    }
}

#[test]
fn partial_sessions_never_invent_load_or_host_and_malformed_bytes_recover() {
    let scratch = Scratch::new();
    let mut contents = vec![b'x'; 70_000];
    contents
        .extend_from_slice(b"\n\xff\xfe\n[MapInfo]: FOV: NaN % isNew: 0 matched: private-bits\n");
    contents.extend_from_slice(save("private-map", CREATED, 17, 0).as_bytes());
    contents.extend_from_slice(END.as_bytes());
    contents.extend_from_slice(info(70.0, "00000000000001").as_bytes());
    let path = scratch.write("slam.log", contents);
    let (rows, rendered) = json_output(&path, &[]);
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert_eq!(rows[0]["map"], "MAP-A");
    assert!(rows[0]["loaded"].is_null());
    assert!(rows[0]["role"].is_null());
    assert_eq!(rows[0]["saved"]["kf"], 17);
    assert!(rows[0]["saved"]["at"].is_null());
    assert_eq!(rows[1]["session"], 1);
    assert!(rows[1]["map"].is_null());
    assert!(rows[1]["loaded"].is_null());
    assert!(rows[1]["saved"].is_null());
    assert!(rows[1]["role"].is_null());
    assert_eq!(rows[1]["fov_first"], 70.0);
    assert!(!rendered.contains("private"));
}

#[test]
fn empty_and_unknown_logs_are_successful_empty_reports() {
    let scratch = Scratch::new();
    let path = scratch.write("slam.log", "unknown-private-line position=123.456\n");
    let (rows, rendered) = json_output(&path, &[]);
    assert_eq!(rows, json!([]));
    assert!(!rendered.contains("123.456"));
    let output = command(&path, &[]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "地図の記録なし\n"
    );
    fs::write(&path, "").unwrap();
    assert_eq!(json_output(&path, &[]).0, json!([]));
}

#[test]
fn invalid_arguments_and_inputs_fail_privately_before_output() {
    let scratch = Scratch::new();
    let valid = scratch.write(
        "private-folder/slam.log",
        save("private-map", CREATED, 17, 0),
    );
    for args in [
        vec!["--device-index", "-1"],
        vec!["--device-index", "+1"],
        vec!["--device-index", "4294967296"],
        vec!["--device-index", "private-value"],
        vec!["--device-index", "1", "--device-index", "2"],
        vec!["--date", "2027-02-29"],
        vec!["--date", "2027-1-03"],
        vec!["--date", "2027-01-03", "--date", "2027-01-04"],
        vec!["--format", "private-format"],
        vec!["--format", "json", "--format", "text"],
        vec!["--with", "private-input"],
        vec!["--one-boot"],
        vec!["--help", "private-extra"],
        vec!["private-extra"],
    ] {
        let output = command(&valid, &args);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("openut bundle maps"), "{args:?}: {error}");
        for private in ["private-", "slam.log"] {
            assert!(!error.contains(private), "{error}");
        }
    }
    let missing = scratch.0.join("private-missing-input");
    let empty = scratch.0.join("private-empty-directory");
    fs::create_dir(&empty).unwrap();
    for path in [&missing, &empty] {
        let output = command(path, &["--format", "json"]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-"));
    }
    let help = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["bundle", "maps", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("openut bundle maps")
    );
    assert!(help.stderr.is_empty());
}
