use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

const CREATED: &str = "12-01 19:00:00.000";
const READ_AT: &str = "12-07 20:00:00.000";
const MAP_ID: &str = "synthetic-private-map-marker";
const PREPARE: &str = "[PrepareLoadMap] Has received host map UUID.";
const END: &str = "[INFO] Saving Room Setup";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-slam-order-private-{}-{}",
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

    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn collect(root: &Path, path: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    collect(root, &entry.path(), files);
                } else {
                    files.insert(
                        entry.path().strip_prefix(root).unwrap().to_owned(),
                        fs::read(entry.path()).unwrap(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        collect(&self.0, &self.0, &mut files);
        files
    }

    fn summaries(&self) {
        for (date, next) in [("2026-12-07", "2026-12-08"), ("2026-12-08", "2026-12-09")] {
            self.write(
                &format!("summaries/{date}.json"),
                serde_json::to_vec(&json!({
                    "schema": 2,
                    "date": date,
                    "observed_until": format!("{next} 00:00:00.000"),
                    "map": {"age_days": 6, "intervals": [{
                        "from": format!("{date} 00:00:00.000"),
                        "state": "ready",
                        "created_at": "2026-12-01 19:00:05"
                    }]},
                    "trackers": [{"slots": [0], "serial": "synthetic-private-serial",
                        "tracking_s": 3600.0, "lost_s": 0.0, "losses": 0}]
                }))
                .unwrap(),
            );
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load() -> String {
    format!("[LoadMapsInMultiMap] map id:{MAP_ID}, kf:200, mp:4000, t:{CREATED}, last_t:{READ_AT}")
}

fn save() -> String {
    format!(
        "[SaveMapsInMultiMap] id:{MAP_ID}, kf:240, mp:6000, t:{CREATED}, last_t:{READ_AT}, order:2"
    )
}

fn info(fov: u32) -> String {
    format!("[MapInfo]: FOV: {fov} % isNew: 0 matched: 10101010101010")
}

fn line(seconds: &str, message: &str) -> String {
    format!("[{seconds}] I SLAM       : {message}\n")
}

fn maps(input: &Path, format: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["bundle", "maps"])
        .arg(input)
        .args(["--date", "2026-12-10", "--format", format])
        .output()
        .unwrap()
}

fn successful(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn private(text: &str, scratch: &Scratch) {
    for marker in [
        MAP_ID,
        "synthetic-private-serial",
        "private-hdlog",
        "slam.log",
        "debug.csv",
        scratch.0.to_str().unwrap(),
    ] {
        assert!(!text.contains(marker), "private marker {marker}: {text}");
    }
}

#[test]
fn wrapped_file_numbers_use_the_first_readable_seconds_and_keep_one_complete_map() {
    let scratch = Scratch::new();
    let folder = scratch.0.join("private-hdlog/tracking_log");
    // The first usable prefix may belong to an unrelated message after bad lines.
    scratch.write(
        "private-hdlog/tracking_log/slam.log.17",
        format!(
            "not a seconds prefix\n[not-a-number] I SLAM : ignored\n{}{}{}",
            line(" 100.000000", "Trigger preintegrate"),
            line("100.100000", PREPARE),
            line("100.200000", &load()),
        ),
    );
    scratch.write(
        "private-hdlog/tracking_log/slam.log.0",
        line("200.000000", &info(65)),
    );
    scratch.write(
        "private-hdlog/tracking_log/slam.log.1",
        format!(
            "{}{}",
            line("300.000000", END),
            line(
                "300.100000",
                "[Map::SetLastEnterTime] sys:12-07 20:00:00.000, order:2"
            )
        ),
    );
    scratch.write(
        "private-hdlog/tracking_log/slam.log.2",
        line("400.000000", &save()),
    );
    let before = scratch.snapshot();
    let first = successful(maps(&folder, "json"));
    assert_eq!(first, successful(maps(&folder, "json")));
    let rows: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(
        rows,
        json!([{
            "device_index": 0, "session": 0, "role": "client", "map": "MAP-A",
            "map_created": "2026-12-01 19:00:00.000",
            "loaded": {"kf": 200, "mp": 4000, "at": "2026-12-07 20:00:00.000"},
            "saved": {"kf": 240, "mp": 6000, "at": null, "order": 2},
            "fov_first": 65.0, "fov_last": 65.0,
            "matched_first": "10101010101010", "matched_last": "10101010101010"
        }])
    );
    private(&first, &scratch);
    let text = successful(maps(&folder, "text"));
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("セッション 0"));
    assert!(text.contains("保存 kf=240 mp=6000 at=不明"));
    private(&text, &scratch);
    assert_eq!(scratch.snapshot(), before);
}

#[test]
fn equal_seconds_use_file_names_and_unreadable_files_follow_in_file_name_order() {
    let scratch = Scratch::new();
    let folder = scratch.0.join("private-hdlog");
    scratch.write("private-hdlog/slam.log.0-none-b", format!("{}\n", info(40)));
    scratch.write("private-hdlog/slam.log.0-none-a", format!("{}\n", info(30)));
    scratch.write("private-hdlog/slam.log.1", line("1.000000", &load()));
    scratch.write("private-hdlog/slam.log.2-b", line("2.000000", &info(20)));
    scratch.write("private-hdlog/slam.log.2-a", line("2.000000", &info(10)));
    let rows: Value = serde_json::from_str(&successful(maps(&folder, "json"))).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["fov_first"], 10.0);
    assert_eq!(rows[0]["fov_last"], 40.0);
    assert!(rows[0]["saved"].is_null());
}

#[test]
fn descending_seconds_inside_a_file_do_not_reorder_its_map_events() {
    let scratch = Scratch::new();
    let file = scratch.write(
        "private-hdlog/slam.log",
        format!(
            "{}{}{}",
            line("1.000000", &load()),
            line("20.000000", &info(10)),
            line("10.000000", &info(20)),
        ),
    );
    let rows: Value = serde_json::from_str(&successful(maps(&file, "json"))).unwrap();
    assert_eq!(rows[0]["fov_first"], 10.0);
    assert_eq!(rows[0]["fov_last"], 20.0);
}

fn debug_csv(first: &str, last: &str) -> String {
    format!(
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll\n\
         {first},200,0,650,0,100,0,90,0\n\
         {last},200,0,650,0,100,0,90,0\n"
    )
}

#[test]
fn facing_and_night_keep_backup_maps_separate_even_when_current_seconds_restart() {
    let scratch = Scratch::new();
    scratch.summaries();
    let hdlog = scratch.0.join("private-hdlog/data/hdlog");
    scratch.write(
        "private-hdlog/data/hdlog/tracking_log_backup/debug.csv",
        debug_csv("12-07 20:00:00.000", "12-07 20:00:00.100"),
    );
    scratch.write(
        "private-hdlog/data/hdlog/tracking_log/debug.csv",
        debug_csv("12-07 20:01:00.000", "12-07 20:01:00.100"),
    );
    scratch.write(
        "private-hdlog/data/hdlog/tracking_log_backup/slam.log",
        format!(
            "{}{}{}",
            line("9000.000000", PREPARE),
            line("9001.000000", &load()),
            line("9002.000000", &info(65))
        ),
    );
    scratch.write(
        "private-hdlog/data/hdlog/tracking_log/slam.log",
        line("1.000000", &save()),
    );
    let before = scratch.snapshot();
    let facing = || {
        successful(
            Command::new(env!("CARGO_BIN_EXE_openut"))
                .args([
                    "bundle",
                    "facing",
                    "--tracker",
                    "host",
                    "--date",
                    "2026-12-10",
                    "--format",
                    "json",
                ])
                .arg(&hdlog)
                .output()
                .unwrap(),
        )
    };
    let text = facing();
    assert_eq!(text, facing());
    private(&text, &scratch);
    let report: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(report["nights"].as_array().unwrap().len(), 1);
    let maps = report["nights"][0]["maps"].as_array().unwrap();
    assert_eq!(maps.len(), 2);
    assert_eq!(maps[0]["map"], "MAP-A");
    assert_eq!(maps[0]["kf_loaded"], 200);
    assert!(maps[0]["kf_saved"].is_null());
    assert!(maps[0]["kf_change"].is_null());
    assert_eq!(maps[1]["map"], "MAP-A");
    assert!(maps[1]["kf_loaded"].is_null());
    assert_eq!(maps[1]["kf_saved"], 240);
    assert!(maps[1]["kf_change"].is_null());

    let night = || {
        successful(
            Command::new(env!("CARGO_BIN_EXE_openut"))
                .args(["bundle", "night", "--night", "2026-12-07", "--summaries"])
                .arg(scratch.0.join("summaries"))
                .arg(&hdlog)
                .args(["--date", "2026-12-10"])
                .output()
                .unwrap(),
        )
    };
    let text = night();
    assert_eq!(text, night());
    private(&text, &scratch);
    let rows: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["kf_loaded"], 200);
    assert_eq!(rows[0]["kf_saved"], 240);
    assert_eq!(rows[0]["fov_first"], 65.0);
    // The saved-only current session cannot inherit the backup session's FOV.
    assert!(rows[0]["fov_last"].is_null());
    assert_eq!(scratch.snapshot(), before);
}
