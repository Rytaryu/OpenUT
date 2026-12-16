use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_dongle::record::{Device, Header, Mode, RecordWriter};
use serde_json::{Value, json};

const CSV_HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bm5-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn bundle(&self, name: &str, rows: &[(&str, u32)]) -> PathBuf {
        let path = self.write(format!("{name}/tracking_log/debug-private.csv"), csv(rows));
        path.parent().unwrap().to_path_buf()
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn visit(root: &Path, folder: &Path, found: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(root).unwrap().to_path_buf();
                if path.is_dir() {
                    found.insert(name, None);
                    visit(root, &path, found);
                } else {
                    found.insert(name, Some(fs::read(path).unwrap()));
                }
            }
        }
        let mut found = BTreeMap::new();
        visit(&self.0, &self.0, &mut found);
        found
    }

    fn run(&self, inputs: &[(&Path, &str)], extra: &[&str]) -> Output {
        let before = self.snapshot();
        let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
        command
            .current_dir(&self.0)
            .env("APPDATA", self.0.join("private-profile"))
            .env("LOCALAPPDATA", self.0.join("private-profile"))
            .args([
                "bundle",
                "facing",
                "--tracker",
                "host",
                "--date",
                "2026-12-13",
            ]);
        if !extra.contains(&"--format") {
            command.args(["--format", "json"]);
        }
        for (path, suffix) in inputs {
            let mut input = path.as_os_str().to_os_string();
            input.push(suffix);
            command.arg(input);
        }
        let output = command.args(extra).output().unwrap();
        assert_eq!(
            self.snapshot(),
            before,
            "offline analysis wrote to its input"
        );
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for private in [
                "bm5-private-test-",
                "private-profile",
                "debug-private.csv",
                "log.txt",
                "0-9876",
                "hidden-raw-map",
                "123.456",
                "77.777",
            ] {
                assert!(!text.contains(private), "output exposed {private}: {text}");
            }
            assert!(!text.contains(self.0.to_str().unwrap()));
        }
        output
    }

    fn report(&self, inputs: &[(&Path, &str)], extra: &[&str]) -> Value {
        serde_json::from_slice(&self.success(inputs, extra)).unwrap()
    }

    fn success(&self, inputs: &[(&Path, &str)], extra: &[&str]) -> Vec<u8> {
        let output = self.run(inputs, extra);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        output.stdout
    }

    fn error(&self, inputs: &[(&Path, &str)], extra: &[&str]) {
        let output = self.run(inputs, extra);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn csv(rows: &[(&str, u32)]) -> String {
    let mut output = CSV_HEADER.to_owned();
    for (time, status) in rows {
        writeln!(
            output,
            "{time},{status},123.456,450,654.321,100,77.777,110,0"
        )
        .unwrap();
    }
    output
}

fn reloc(time: &str, kind: u64, keyframe: &str, inliers: u64) -> String {
    format!(
        "{time}   477   724 I SLAM : [RelocByFeature] type: {kind}, KF ID: {keyframe}, Reloc_CamID: 1, inliers: {inliers}\n"
    )
}

fn losses(report: &Value) -> Vec<&Value> {
    report["nights"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|night| night["losses"].as_array().unwrap())
        .collect()
}

fn common_rows() -> [(&'static str, u32); 3] {
    [
        ("12-12 16:35:42.000", 200),
        ("12-12 16:35:43.000", 301),
        ("12-12 16:35:50.000", 200),
    ]
}

#[test]
fn parses_named_fields_counts_bad_lines_and_keeps_reports_private_and_repeatable() {
    let scratch = Scratch::new();
    let tracking = scratch.bundle("sample", &common_rows());
    let mut sys = String::new();
    for (time, keyframe, inliers) in [
        ("16:35:43.703", "0-9876", 52),
        ("16:35:44.054", "KF-B", 58),
        ("16:35:44.524", "KF-B", 60),
        ("16:35:49.150", "KF-B", 53),
    ] {
        sys.push_str(&reloc(&format!("12-12 {time}"), 0, keyframe, inliers));
    }
    // The camera is optional and field order does not define their meaning.
    sys.push_str(
        "12-12 16:35:49.623 I SLAM : [RelocByFeature] inliers: 59, KF ID: KF-B, type: 1\n",
    );
    sys.push_str("12-12 16:35:45.000 I SLAM : [RelocByFeature] type: 0, KF ID: KF-B\n");
    sys.push_str(
        "12-12 16:35:45.000 I SLAM : [RelocByFeature] type: 0.5, KF ID: KF-B, inliers: 7\n",
    );
    sys.push_str("bad timestamp : [RelocByFeature] type: 0, KF ID: KF-B, inliers: 7\n");
    sys.push_str(&reloc("09-15 13:58:56.843", 1, "0-9876", 135));
    sys.push_str("this unrelated pose line has no readable timestamp\n");
    scratch.write("sample/sys_log/current/log.txt", sys);
    let first = scratch.success(&[(&tracking, "")], &[]);
    assert_eq!(first, scratch.success(&[(&tracking, "")], &[]));
    let result: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(result["inputs"][0]["clock"], "local");
    assert_eq!(
        result["inputs"][0]["sys_log"],
        json!({
            "found": true, "files": 1, "lines": 9, "unparsed": 3, "assigned": 5, "outside": 1,
        })
    );
    assert_eq!(
        losses(&result)[0]["reloc"],
        json!({
            "lines": 5, "inlier_max": 60, "inlier_median": 58.0, "keyframes": 2,
            "by_type": [{"type": 0, "lines": 4}, {"type": 1, "lines": 1}],
        })
    );
    let text = scratch.success(&[(&tracking, "")], &["--format", "text"]);
    assert!(!String::from_utf8(text).unwrap().contains("RelocByFeature"));
    let later = scratch.bundle(
        "sample-later",
        &[
            ("12-12 17:35:42.000", 200),
            ("12-12 17:35:43.000", 301),
            ("12-12 17:35:50.000", 200),
        ],
    );
    scratch.write(
        "sample-later/sys_log/log.txt",
        reloc("12-12 17:35:45.000", 0, "0-9876", 57),
    );
    assert_eq!(
        scratch.success(&[(&tracking, ""), (&later, "")], &[]),
        scratch.success(&[(&later, ""), (&tracking, "")], &[]),
        "input argument order must not change candidates or report numbering",
    );
}

#[test]
fn boundaries_and_overlapping_pre_windows_assign_every_candidate_at_most_once() {
    let scratch = Scratch::new();
    let tracking = scratch.bundle(
        "edges",
        &[
            ("12-12 20:00:09.000", 200),
            ("12-12 20:00:10.000", 301),
            ("12-12 20:00:10.200", 200),
            ("12-12 20:00:10.400", 301),
            ("12-12 20:00:10.600", 200),
            ("12-12 20:00:10.800", 301),
            ("12-12 20:00:11.000", 200),
            ("12-12 20:00:20.000", 301),
            ("12-12 20:00:21.000", 301),
        ],
    );
    let mut sys = String::new();
    for time in [
        "08.999", "09.000", "09.900", "10.100", "10.300", "10.500", "10.700", "11.000", "21.000",
        "21.001",
    ] {
        sys.push_str(&reloc(&format!("12-12 20:00:{time}"), 0, "0-9876", 50));
    }
    scratch.write("edges/sys_log/log.txt", sys);
    let result = scratch.report(&[(&tracking, "")], &[]);
    let losses = losses(&result);
    assert_eq!(losses.len(), 4);
    assert_eq!(
        losses
            .iter()
            .map(|loss| loss["reloc"]["lines"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [3, 2, 1, 1]
    );
    assert_eq!(
        losses[0]["counted"], false,
        "short losses still receive reloc data"
    );
    assert_eq!(losses[3]["unfinished"], true);
    assert_eq!(result["inputs"][0]["sys_log"]["assigned"], 7);
    assert_eq!(result["inputs"][0]["sys_log"]["outside"], 3);
}

#[test]
fn startup_and_excluded_earlier_losses_do_not_donate_their_candidates() {
    let scratch = Scratch::new();
    let startup = scratch.bundle(
        "startup",
        &[
            ("12-12 20:00:09.000", 301),
            ("12-12 20:00:09.500", 200),
            ("12-12 20:00:10.000", 301),
            ("12-12 20:00:10.200", 200),
        ],
    );
    let mut sys = String::new();
    for time in ["09.200", "09.700", "10.100"] {
        sys.push_str(&reloc(&format!("12-12 20:00:{time}"), 1, "0-9876", 60));
    }
    scratch.write("startup/sys_log/log.txt", sys);
    let result = scratch.report(&[(&startup, "")], &[]);
    assert_eq!(losses(&result)[0]["reloc"]["lines"], 2);
    assert_eq!(result["inputs"][0]["sys_log"]["outside"], 1);

    let range = scratch.bundle(
        "range",
        &[
            ("12-12 20:00:09.000", 200),
            ("12-12 20:00:09.600", 301),
            ("12-12 20:00:09.900", 200),
            ("12-12 20:00:10.200", 301),
            ("12-12 20:00:10.500", 200),
        ],
    );
    let mut sys = String::new();
    for time in ["09.400", "09.700", "09.950"] {
        sys.push_str(&reloc(&format!("12-12 20:00:{time}"), 0, "0-9876", 60));
    }
    scratch.write("range/sys_log/log.txt", sys);
    let result = scratch.report(&[(&range, ",from=2026-12-12T20:00:10")], &[]);
    let selected = losses(&result);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["reloc"]["lines"], 1);
    assert_eq!(result["inputs"][0]["sys_log"]["assigned"], 1);
    assert_eq!(result["inputs"][0]["sys_log"]["outside"], 2);
}

#[test]
fn discovers_only_documented_sys_log_files_and_supports_missing_none_and_explicit_inputs() {
    let scratch = Scratch::new();
    let tracking = scratch.bundle("tree", &common_rows());
    let candidates = [
        ("tree/sys_log/previous/log.txt", 51),
        ("tree/sys_log/current/log.txt.02", 52),
        ("tree/sys_log/current/log.txt", 53),
        ("tree/sys_log/log.txt.01", 54),
    ];
    for (file, inliers) in candidates {
        scratch.write(file, reloc("12-12 16:35:45.000", 0, "0-9876", inliers));
    }
    for file in [
        "tree/sys_log/current/not-log.txt",
        "tree/sys_log/other/log.txt",
        "tree/sys_log/log.txt.bad",
    ] {
        scratch.write(file, reloc("12-12 16:35:45.000", 0, "KF-IGNORED", 999));
    }
    scratch.write(
        "tree/tracking_log/slam.log",
        "[1.000] I SLAM : [RelocByFeature] type: 0, KF ID: 0-9876, inliers: 999\n",
    );
    let hdlog = tracking.parent().unwrap();
    let expected = scratch.report(&[(&tracking, "")], &[]);
    assert_eq!(expected["inputs"][0]["sys_log"]["files"], 4);
    assert_eq!(losses(&expected)[0]["reloc"]["inlier_max"], 54);
    assert_eq!(losses(&expected)[0]["reloc"]["inlier_median"], 52.5);
    assert_eq!(expected, scratch.report(&[(hdlog, "")], &[]));
    // Swapping source-file contents cannot change the time-based aggregates.
    scratch.write(
        candidates[0].0,
        reloc("12-12 16:35:45.000", 0, "0-9876", 54),
    );
    scratch.write(
        candidates[3].0,
        reloc("12-12 16:35:45.000", 0, "0-9876", 51),
    );
    assert_eq!(expected, scratch.report(&[(&tracking, "")], &[]));
    let current = hdlog.join("sys_log/current");
    let result = scratch.report(
        &[(&tracking, &format!(",sys_log={}", current.display()))],
        &[],
    );
    assert_eq!(result["inputs"][0]["sys_log"]["files"], 2);
    assert_eq!(losses(&result)[0]["reloc"]["lines"], 2);
    let direct_file = tracking.join("debug-private.csv");
    let no_auto = scratch.report(&[(&direct_file, "")], &[]);
    assert!(no_auto["inputs"][0]["sys_log"].is_null());
    assert!(losses(&no_auto)[0]["reloc"].is_null());
    let explicit = scratch.report(
        &[(
            &direct_file,
            &format!(",sys_log={}", hdlog.join("sys_log").display()),
        )],
        &[],
    );
    assert_eq!(explicit["inputs"][0]["sys_log"]["files"], 4);
    let none = scratch.report(&[(&tracking, ",sys_log=none")], &[]);
    assert!(none["inputs"][0]["sys_log"].is_null());
    assert!(losses(&none)[0]["reloc"].is_null());
    let missing = scratch.bundle("missing", &common_rows());
    let absent = scratch.report(&[(&missing, "")], &[]);
    assert_eq!(absent["inputs"][0]["sys_log"]["found"], false);
    assert!(losses(&absent)[0]["reloc"].is_null());
    let empty = scratch.bundle("empty", &common_rows());
    fs::create_dir_all(scratch.0.join("empty/sys_log/current")).unwrap();
    let no_candidates = scratch.report(&[(&empty, "")], &[]);
    assert_eq!(no_candidates["inputs"][0]["sys_log"]["found"], true);
    assert_eq!(no_candidates["inputs"][0]["sys_log"]["files"], 0);
    assert_eq!(
        losses(&no_candidates)[0]["reloc"],
        json!({ "lines": 0, "inlier_max": null, "inlier_median": null,
            "keyframes": 0, "by_type": [] }),
    );
}

#[test]
fn utc_and_local_bundles_share_local_noon_ranges_map_times_and_clock_correction() {
    let scratch = Scratch::new();
    let utc = scratch.bundle(
        "utc",
        &[
            ("12-12 02:59:59.900", 200),
            ("12-12 03:00:00.100", 301),
            ("12-12 03:00:03.100", 200),
        ],
    );
    let local = scratch.bundle(
        "local",
        &[
            ("12-12 11:59:59.900", 200),
            ("12-12 12:00:00.100", 301),
            ("12-12 12:00:03.100", 200),
        ],
    );
    for (name, hour) in [("utc", "03"), ("local", "12")] {
        let mut sys = String::new();
        for seconds in ["00.500", "02.500", "03.100"] {
            sys.push_str(&reloc(
                &format!("12-12 {hour}:00:{seconds}"),
                0,
                "0-9876",
                55,
            ));
        }
        scratch.write(format!("{name}/sys_log/current/log.txt"), sys);
    }
    for (name, created, loaded) in [
        ("utc", "12-12 02:00:00.000", "12-12 02:59:59.900"),
        ("local", "12-12 11:00:00.000", "12-12 11:59:59.900"),
    ] {
        scratch.write(format!("{name}/tracking_log/slam.log"), format!(
            "[1.000] I SLAM : [PrepareLoadMap] Has received host map UUID.\n[2.000] I SLAM : [LoadMapsInMultiMap] map id:hidden-raw-map, kf:7, mp:9, t:{created}, last_t:{loaded}\n",
        ));
    }
    let mut utc_report = scratch.report(&[(&utc, ",clock=utc")], &["--utc-offset", "+09:00"]);
    let mut local_report = scratch.report(&[(&local, ",clock=local")], &["--utc-offset", "+09:00"]);
    assert_eq!(utc_report["inputs"][0]["clock"], "utc");
    assert_eq!(local_report["inputs"][0]["clock"], "local");
    utc_report["inputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("clock");
    local_report["inputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("clock");
    assert_eq!(utc_report, local_report);
    assert_eq!(utc_report["nights"][0]["night"], "2026-12-11");
    assert_eq!(utc_report["nights"][1]["night"], "2026-12-12");
    assert_eq!(losses(&utc_report)[0]["start"], "2026-12-12 12:00:00.100");
    assert_eq!(losses(&utc_report)[0]["reloc"]["lines"], 2);
    assert_eq!(
        utc_report["nights"][0]["maps"][0]["map_created"],
        "2026-12-12 11:00:00.000"
    );
    let range = ",clock=utc,from=2026-12-12T12:00:00,to=2026-12-12T12:00:02";
    let limited = scratch.report(&[(&utc, range)], &["--utc-offset", "+09:00"]);
    assert_eq!(
        losses(&limited)[0]["reloc"]["lines"],
        2,
        "a selected loss includes its full candidate interval"
    );
    let shifted = scratch.report(
        &[(&utc, ",clock=utc")],
        &["--utc-offset", "+09:00", "--clock-offset-s", "1.5"],
    );
    assert_eq!(losses(&shifted)[0]["start"], "2026-12-12 12:00:01.600");
    assert_eq!(
        losses(&shifted)[0]["reloc"],
        losses(&utc_report)[0]["reloc"]
    );
    let afternoon = scratch.bundle(
        "afternoon",
        &[
            ("12-12 03:30:00.000", 200),
            ("12-12 03:30:01.000", 301),
            ("12-12 03:30:03.000", 200),
        ],
    );
    let result = scratch.report(
        &[(&afternoon, ",clock=utc,sys_log=none")],
        &["--utc-offset", "+09:00"],
    );
    assert_eq!(result["nights"][0]["night"], "2026-12-12");
    scratch.error(&[(&utc, ",clock=utc")], &[]);
}

#[test]
fn per_input_year_and_zero_pre_window_work_and_dongle_rejects_bundle_only_options() {
    let scratch = Scratch::new();
    let tracking = scratch.bundle(
        "year",
        &[
            ("12-31 23:59:58.000", 200),
            ("12-31 23:59:59.800", 301),
            ("01-01 00:00:01.000", 200),
        ],
    );
    let sys = reloc("12-31 23:59:59.000", 0, "0-9876", 52)
        + &reloc("12-31 23:59:59.900", 0, "0-9876", 58);
    scratch.write("year/sys_log/log.txt", sys);
    let suffix = ",date=2027-01-02";
    let default = scratch.report(&[(&tracking, suffix)], &[]);
    assert_eq!(losses(&default)[0]["start"], "2026-12-31 23:59:59.800");
    assert_eq!(losses(&default)[0]["reloc"]["lines"], 2);
    let config = scratch.write("reloc-config.toml", "[facing]\nreloc_pre_s = 0\n");
    let zero = scratch.report(
        &[(&tracking, suffix)],
        &["--config", config.to_str().unwrap()],
    );
    assert_eq!(losses(&zero)[0]["reloc"]["lines"], 1);
    assert_eq!(zero["inputs"][0]["sys_log"]["outside"], 1);

    let header = Header {
        tool: "BM5_SYNTHETIC_TOOL".to_owned(),
        mode: Mode::Record,
        started_wall_ms: 0,
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: true,
    };
    let bytes = RecordWriter::new(Vec::new(), &header).unwrap().into_inner();
    let record = scratch.write("empty-synthetic.jsonl", bytes);
    for suffix in ["", ",clock=local", ",sys_log=none"] {
        let before = scratch.snapshot();
        let mut argument = record.as_os_str().to_os_string();
        argument.push(suffix);
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .args([
                "bundle",
                "facing",
                "--tracker",
                "A",
                "--dongle",
                "--format",
                "json",
            ])
            .arg(argument)
            .output()
            .unwrap();
        assert_eq!(scratch.snapshot(), before);
        if suffix.is_empty() {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(report["inputs"][0].get("clock").is_none());
            assert!(report["inputs"][0].get("sys_log").is_none());
        } else {
            assert!(
                !output.status.success(),
                "bundle-only option was accepted: {suffix}"
            );
            assert!(output.stdout.is_empty());
        }
    }
}
