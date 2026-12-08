use std::ffi::OsStr;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_dongle::record::{RawReport, Record, RecordReader, RecordWriter};
use serde_json::Value;

const RECORD: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/dongle/m2-3-cli.jsonl"
);

fn run(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
        .args(args)
        .output()
        .expect("run the built offline tool")
}

fn check_private_values_are_absent(output: &str) {
    for private in [
        "FAKE_SERIAL_CLI_TEST",
        "FAKE_WIFI_NAME_CLI_TEST",
        "FAKE_WIFI_PASS_CLI_TEST",
        "FAKE_FIRMWARE_CLI_TEST",
        "7213345576a9",
        "13345576a9",
        "7404274766a8",
    ] {
        assert!(!output.contains(private), "unexpected raw test value");
    }
}

#[test]
fn decode_writes_one_safe_object_per_report_in_stream_order() {
    let output = run(["decode", RECORD]);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).expect("output is UTF-8");
    check_private_values_are_absent(&stdout);
    let events: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each report produces a JSON line"))
        .collect();
    assert_eq!(events.len(), 12);
    assert!(events.iter().all(Value::is_object));
    assert_eq!(events[0]["type"], "pose");
    assert_eq!(events[0]["tracker"], "A");
    assert!(events[0].get("extra").is_none());
    assert_eq!(events[1]["type"], "pair");
    assert_eq!(events[1]["tracker"], "B");
    assert_eq!(events[2]["message"]["field"], "NADS");
    assert!(events[2]["message"].get("value").is_none());
    assert_eq!(events[0]["mono_us"], 10_000_000);
    assert_eq!(events[11]["mono_us"], 11_100_000);
}

#[test]
fn summary_prints_receiving_intervals_and_pairing_only_count() {
    let output = run(["summary", RECORD, "--utc-offset", "+9"]);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).expect("output is UTF-8");
    check_private_values_are_absent(&stdout);
    for expected in [
        "トラッカー A",
        "トラッカー B",
        "受信中: 10.000 秒",
        "13.100 秒",
        "姿勢 3 件、文字列 7 件",
        "2 (追跡中) 2 件、3 (喪失、向きだけ有効) 1 件",
        "地図の状態: MS=4、P61:5=7",
        "取りこぼし（推定）: 6 件",
        "不明 1 件",
        "ペアリングの知らせだけに現れた名前: 1",
        "時刻が戻った行 (time_reversed): 1",
        "09:00:10",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} from {stdout}"
        );
    }
}

#[test]
fn summary_counts_flagged_pose_statuses_by_their_lower_nibble() {
    // Locally administered fixture address unrelated to any hardware.
    let address = [0x02, 0xf1, 0xe2, 0xd3, 0xc4, 0xa1];
    let pose = |status| {
        let mut payload = [0; 37];
        payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
        payload[36] = status;
        payload
    };
    let rows = [
        tracker_report(1_000, address, 0x0110, &pose(18)),
        tracker_report(1_008, address, 0x0110, &pose(19)),
    ];
    let scratch = TempDir::new();
    let input = scratch.0.join("flagged-pose-statuses.jsonl");
    write_test_recording(&input, &rows);

    let output = run([OsStr::new("summary"), input.as_os_str()]);
    assert!(output.status.success(), "{:?}", output.stderr);
    let report = String::from_utf8(output.stdout).expect("summary is UTF-8");
    assert!(report.contains("追跡の状態（姿勢）: 2 (追跡中) 1 件、3 (喪失、向きだけ有効) 1 件"));
    assert!(report.contains("追跡の印（姿勢）: 0x10 2 件"));
}

#[test]
fn summary_retains_button_state_across_battery_reports_and_counts_press_edges() {
    // Locally administered fixture address unrelated to any hardware.
    let address = [0x02, 0xf1, 0xe2, 0xd3, 0xc4, 0xa1];
    let pose = |buttons_raw| {
        let mut payload = [0; 37];
        payload[1] = buttons_raw;
        payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
        payload[36] = 2;
        payload
    };
    let scratch = TempDir::new();
    let summary_for = |name: &str, reports: &[u8]| {
        let rows: Vec<_> = reports
            .iter()
            .copied()
            .enumerate()
            .map(|(index, buttons_raw)| {
                tracker_report(
                    1_000 + u64::try_from(index).unwrap() * 8,
                    address,
                    0x0110,
                    &pose(buttons_raw),
                )
            })
            .collect();
        let input = scratch.0.join(name);
        write_test_recording(&input, &rows);
        let output = run([OsStr::new("summary"), input.as_os_str()]);
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).expect("summary is UTF-8")
    };

    let held = summary_for("button-held-summary.jsonl", &[0x80, 0x81, 0x31, 0x7f, 0x81]);
    assert!(held.contains("電池（最後の値）: 98%"));
    assert!(held.contains("電源ボタン押下: 1 回"));

    let pressed_again = summary_for(
        "button-pressed-again-summary.jsonl",
        &[0x80, 0x81, 0x31, 0x7f, 0x81, 0x80, 0x81],
    );
    assert!(pressed_again.contains("電源ボタン押下: 2 回"));
}

fn tracker_report(millis: u64, address: [u8; 6], kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0, 0x28, 0, 0];
    bytes.extend(address);
    bytes.extend(kind.to_le_bytes());
    bytes.push(payload.len().try_into().unwrap());
    bytes.extend_from_slice(payload);
    Record::Input(RawReport {
        mono_us: millis * 1_000,
        wall_ms: 1_764_288_000_000 + i64::try_from(millis).unwrap(),
        bytes,
    })
}

fn write_test_recording(path: &Path, rows: &[Record]) {
    let fixture = RecordReader::new(BufReader::new(fs::File::open(RECORD).unwrap())).unwrap();
    let mut recording = RecordWriter::new(Vec::new(), fixture.header()).unwrap();
    for row in rows {
        recording.write_record(row).unwrap();
    }
    fs::write(path, recording.into_inner()).unwrap();
}

#[test]
fn summary_prints_only_safe_timeline_changes_in_each_trackers_record_order() {
    // Locally administered fixture addresses are unrelated to any hardware.
    let a = [0x02, 0xf1, 0xe2, 0xd3, 0xc4, 0xa1];
    let b = [0x02, 0xf2, 0xe2, 0xd3, 0xc4, 0xb2];
    let mut initial = [0; 37];
    initial[0] = 0x31;
    initial[1] = 0x42;
    initial[36] = 2;
    let mut opaque_component = initial;
    opaque_component[34] = 0x89;
    opaque_component[35] = 0xab;
    let mut with_tail = initial.to_vec();
    with_tail.extend_from_slice(b"FAKE_K6_TAIL!");
    let mut button = initial;
    button[1] = 0x53;
    let mut sequence = button;
    sequence[0] = 0x64;
    let mut lost = sequence;
    lost[36] = 3;

    let pose = |at, address, payload: &[u8]| tracker_report(at, address, 0x0110, payload);
    let text = |at, address, payload: &[u8]| tracker_report(at, address, 0x0101, payload);
    let rows = [
        pose(1_000, a, &initial),
        pose(1_100, b, &initial),
        text(1_200, a, b"NAZZ"),
        pose(1_300, a, &with_tail),
        pose(1_350, a, &opaque_component),
        text(1_400, b, b"MS7,0"),
        text(1_410, b, b"P61:6,3"),
        text(1_415, b, b"P61:6,3"),
        text(1_501, a, b"3WHfake-k6-net,fake-k6-key,239"),
        text(1_502, a, b"WHfake-k6-net,fake-k6-key,239"),
        text(1_503, a, b"NADSFAKE_K6_SERIAL"),
        text(1_504, a, b"NASSFAKE_K6_SASS"),
        text(1_505, a, b"NASIFAKE_K6_SASI"),
        text(1_506, a, b"NAPIFAKE_K6_SAPI"),
        text(1_507, a, b"NADNFAKE_K6_PC"),
        text(1_508, a, b"CFAKE_K6_CALIBRATION"),
        text(1_509, a, b"WpFAKE_K6_OTHER_KEY"),
        text(1_510, a, b"NADIFAKE_K6_INTERNAL_ID"),
        text(1_511, a, b"ZQFAKE_K6_UNKNOWN_NOTICE"),
        text(1_512, a, b"MSFAKE_K6_MALFORMED_NOTICE"),
        pose(1_600, a, &button),
        pose(1_650, b, &initial),
        pose(1_700, a, &sequence),
        pose(1_750, b, &button),
        pose(1_800, a, &lost),
        text(1_900, a, b"WS"),
    ];

    let scratch = TempDir::new();
    let input = scratch.0.join("k6-timeline.jsonl");
    write_test_recording(&input, &rows);

    let output = run([
        OsStr::new("summary"),
        input.as_os_str(),
        OsStr::new("--setup-timeline"),
    ]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report = std::str::from_utf8(&output.stdout).unwrap();
    let lowercase = report.to_ascii_lowercase();
    assert!(
        !report.contains("[34]=") && !report.contains("[35]="),
        "unverified pose component appeared in the summary"
    );
    for private in [
        "fake-k6-net",
        "fake-k6-key",
        "fake_k6_",
        "zq",
        "02f1e2d3c4a1",
        "02f2e2d3c4b2",
        "f1e2d3c4a1",
        "f2e2d3c4b2",
        "02:f1:e2:d3:c4:a1",
        "02:f2:e2:d3:c4:b2",
        "46 41 4b 45 5f 4b 36",
    ] {
        assert!(!lowercase.contains(private), "unexpected raw test value");
    }
    for millis in 501..=512 {
        assert!(
            !report.contains(&format!("1.{millis:03} 秒")),
            "unexpected private or unknown timestamp"
        );
    }

    let (_, trackers) = report.split_once("トラッカー A\n").unwrap();
    let (a, b) = trackers.split_once("トラッカー B\n").unwrap();
    let a_timeline = setup_timeline(a);
    let b_timeline = setup_timeline(b);
    assert_eq!(
        a_timeline.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [
            "1.000", "1.000", "1.200", "1.600", "1.700", "1.800", "1.800", "1.900",
        ]
    );
    assert_eq!(
        b_timeline.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [
            "1.100", "1.100", "1.400", "1.410", "1.410", "1.415", "1.750",
        ]
    );
    for timeline in [&a_timeline, &b_timeline] {
        assert!(
            timeline[0]
                .1
                .starts_with("姿勢バイト: 先頭 [0]=0x31、残り [1]=0x42")
        );
        assert!(timeline[0].1.ends_with("[36]=0x02"));
        assert_eq!(timeline[1].1, "追跡の状態（姿勢）: 2 (追跡中)");
    }
    assert_eq!(a_timeline[2].1, "文字列: NAZZ");
    assert_eq!(a_timeline[3].1, "姿勢バイト: 残り [1]=0x53");
    assert_eq!(a_timeline[4].1, "姿勢バイト: 先頭 [0]=0x64");
    assert_eq!(a_timeline[5].1, "姿勢バイト: 残り [36]=0x03");
    assert_eq!(
        a_timeline[6].1,
        "追跡の状態（姿勢）: 3 (喪失、向きだけ有効)"
    );
    assert_eq!(a_timeline[7].1, "文字列: WS");
    assert_eq!(b_timeline[2].1, "文字列: MS");
    assert_eq!(b_timeline[3].1, "文字列: P61");
    assert_eq!(
        b_timeline[4].1,
        "追跡の状態（P61:6）: 3 (喪失、向きだけ有効)"
    );
    assert_eq!(b_timeline[5].1, "文字列: P61");
    assert_eq!(b_timeline[6].1, "姿勢バイト: 残り [1]=0x53");
    for (kind, count) in [
        ("WH", 2),
        ("NADS", 1),
        ("NASS", 1),
        ("NASI", 1),
        ("NAPI", 1),
        ("NADN", 1),
        ("NADI", 1),
        ("C…", 1),
        ("Ws/Wp/Wt", 1),
    ] {
        let line = format!("  機密の文字列: {kind} {count} 件");
        assert_eq!(
            a.lines().filter(|entry| entry == &line).count(),
            1,
            "wrong count for {kind}"
        );
        assert!(
            !b.lines().any(|entry| entry == line),
            "private count assigned to another tracker"
        );
    }
}

#[test]
fn summary_uses_export_pose_checks_before_recording_byte_changes() {
    let address = [0x02, 0xf1, 0xe2, 0xd3, 0xc4, 0xa1];
    let mut initial = [0; 39];
    initial[2..6].copy_from_slice(&100.0_f32.to_le_bytes());
    initial[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
    initial[36] = 2;
    let mut changed = initial;
    changed[1] = 0x42;
    let mut too_far = changed;
    too_far[2..6].copy_from_slice(&101.0_f32.to_le_bytes());
    let pose = |at, payload: &[u8]| tracker_report(at, address, 0x0110, payload);
    let rows = [
        pose(1_000, &initial),
        pose(2_000, &changed[..38]),
        pose(3_000, &too_far),
        pose(4_000, &changed),
    ];
    let scratch = TempDir::new();
    let input = scratch.0.join("pose-validation.jsonl");
    let sanitized = scratch.0.join("pose-validation-sanitized.jsonl");
    write_test_recording(&input, &rows);

    let exported = run([
        OsStr::new("export"),
        OsStr::new("--anonymize"),
        input.as_os_str(),
        sanitized.as_os_str(),
    ]);
    assert!(exported.status.success());
    assert!(exported.stderr.is_empty());
    let export_log = std::str::from_utf8(&exported.stdout).unwrap();
    assert!(export_log.contains("0x28 を 2 件省略しました（値が検査に不合格）"));

    for recording in [&input, &sanitized] {
        let output = run([
            OsStr::new("summary"),
            recording.as_os_str(),
            OsStr::new("--setup-timeline"),
        ]);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let report = std::str::from_utf8(&output.stdout).unwrap();
        let pose_changes: Vec<_> = setup_timeline(report)
            .into_iter()
            .filter(|(_, event)| event.starts_with("姿勢バイト:"))
            .collect();
        assert_eq!(pose_changes.len(), 2);
        assert_eq!(pose_changes[0].0, "1.000");
        assert_eq!(pose_changes[1], ("4.000", "姿勢バイト: 残り [1]=0x42"));
    }
}

#[test]
fn summary_opt_in_only_reports_changes_to_unshared_pose_bytes() {
    let tracker_a = [0x02, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5];
    let tracker_b = [0x02, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5];
    let mut initial_a = [0; 39];
    initial_a[34..].copy_from_slice(&[0x10, 0x12, 2, 0x50, 0x52]);
    let mut initial_b = initial_a;
    initial_b[34] = 0x61;
    initial_b[37] = 0x62;

    let mut changed_a = initial_a;
    changed_a[1] = 0x55;
    changed_a[34] = 0xa7;
    changed_a[36] = 3;
    changed_a[37] = 0xbc;
    let mut changed_b = initial_b;
    changed_b[35] = 0x28;
    changed_b[38] = 0xd9;
    let mut resumed_a = changed_a;
    resumed_a[37] = 0xd1;
    let mut invalid_a = resumed_a;
    invalid_a[2..6].copy_from_slice(&101.0_f32.to_le_bytes());
    invalid_a[34] = 0xe6;
    invalid_a[37] = 0xe7;
    let mut final_a = resumed_a;
    final_a[37] = 0xe5;

    let mut first_nan_a = final_a;
    first_nan_a[1] = 0x56;
    first_nan_a[34..36].copy_from_slice(&0x7e01_u16.to_le_bytes());
    first_nan_a[37] = 0xf1;
    let mut second_nan_a = first_nan_a;
    second_nan_a[34..36].copy_from_slice(&0x7f02_u16.to_le_bytes());
    second_nan_a[38] = 0xf2;
    let mut bad_velocity_a = first_nan_a;
    bad_velocity_a[28..30].copy_from_slice(&0x7c00_u16.to_le_bytes());
    bad_velocity_a[37] = 0xf3;

    let pose = |at, address, payload: &[u8]| tracker_report(at, address, 0x0110, payload);
    let rows = [
        pose(1_000, tracker_a, &initial_a),
        pose(1_100, tracker_b, &initial_b),
        pose(1_200, tracker_a, &changed_a),
        pose(1_250, tracker_a, &changed_a),
        pose(1_300, tracker_a, &changed_a[..37]),
        pose(1_350, tracker_a, &resumed_a),
        tracker_report(1_370, tracker_a, 0x0101, b"WHfixture-name,fixture-pass,7"),
        pose(1_400, tracker_a, &invalid_a),
        pose(1_450, tracker_a, &resumed_a),
        pose(1_500, tracker_b, &changed_b),
        pose(1_600, tracker_a, &final_a),
        pose(1_700, tracker_a, &first_nan_a),
        pose(1_750, tracker_a, &bad_velocity_a),
        pose(1_800, tracker_a, &second_nan_a),
        pose(1_850, tracker_a, &first_nan_a[..38]),
        pose(1_900, tracker_a, &second_nan_a[..38]),
        tracker_report(1_950, tracker_a, 0x0111, &first_nan_a),
    ];
    let scratch = TempDir::new();
    let input = scratch.0.join("opt-in-pose.jsonl");
    write_test_recording(&input, &rows);

    let run_summary = |path: &Path, raw: bool| {
        let args = [
            OsStr::new("summary"),
            path.as_os_str(),
            OsStr::new("--setup-timeline"),
        ];
        let output = run(args
            .into_iter()
            .chain(raw.then_some(OsStr::new("--raw-pose-bytes"))));
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stderr.is_empty());
        String::from_utf8(output.stdout).expect("summary is UTF-8")
    };
    let shared = run_summary(&input, false);
    let local = run_summary(&input, true);
    let warning = "この出力には、意味を確かめていないバイトの値が入っています。PC の中だけで使い、ほかの人に渡したり、レポジトリや Issue に貼ったりしないでください。";
    assert!(!shared.contains(warning));
    assert!(!shared.contains("姿勢バイト差分"));
    assert_eq!(local.lines().next(), Some(warning));
    assert_eq!(
        local
            .lines()
            .skip(1)
            .filter(|line| !line.contains("姿勢バイト差分"))
            .collect::<Vec<_>>(),
        shared.lines().collect::<Vec<_>>(),
    );
    let changes: Vec<_> = local
        .lines()
        .filter(|line| line.contains("姿勢バイト差分"))
        .map(|line| line.split_once('\t').expect("change has a wall time").0)
        .collect();
    assert_eq!(
        changes,
        [
            "1200000 us  トラッカー A  姿勢バイト差分 +34=A7 +37=BC",
            "1350000 us  トラッカー A  姿勢バイト差分 +37=D1",
            "1500000 us  トラッカー B  姿勢バイト差分 +35=28 +38=D9",
            "1600000 us  トラッカー A  姿勢バイト差分 +37=E5",
            "1700000 us  トラッカー A  姿勢バイト差分 +34=01 +35=7E +37=F1",
            "1800000 us  トラッカー A  姿勢バイト差分 +34=02 +35=7F +38=F2",
        ],
    );
    assert!(local.contains("姿勢バイト: 残り [1]=0x55"));
    assert!(shared.contains("[1]=0x56"));
    let lowercase = local.to_ascii_lowercase();
    for forbidden in [
        "fixture-name",
        "fixture-pass",
        "02a1a2a3a4a5",
        "02b1b2b3b4b5",
    ] {
        assert!(!lowercase.contains(forbidden));
    }

    let sanitized = scratch.0.join("opt-in-pose-sanitized.jsonl");
    let exported = run([
        OsStr::new("export"),
        OsStr::new("--anonymize"),
        input.as_os_str(),
        sanitized.as_os_str(),
    ]);
    assert!(exported.status.success(), "{:?}", exported.stderr);
    let export_log = std::str::from_utf8(&exported.stdout).unwrap();
    assert!(export_log.contains("0x28 を 4 件省略しました（値が検査に不合格）"));
    let shared_export = run_summary(&sanitized, true);
    assert_eq!(shared_export.lines().next(), Some(warning));
    assert!(!shared_export.contains("姿勢バイト差分"));

    let saved = scratch.0.join("opt-in-pose.txt");
    let output = run([
        OsStr::new("summary"),
        input.as_os_str(),
        OsStr::new("--out"),
        saved.as_os_str(),
        OsStr::new("--raw-pose-bytes"),
        OsStr::new("--setup-timeline"),
    ]);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(saved).unwrap(), local.as_bytes());
}

fn setup_timeline(tracker: &str) -> Vec<(&str, &str)> {
    let (_, section) = tracker.split_once("  セットアップ用の時系列:\n").unwrap();
    section
        .lines()
        .take_while(|line| line.starts_with("    "))
        .map(|line| {
            let (elapsed, rest) = line.trim_start().split_once(" 秒 ").unwrap();
            let (_, event) = rest.split_once(") ").unwrap();
            (elapsed, event)
        })
        .collect()
}

#[test]
fn summary_writes_the_console_report_as_utf8_without_a_bom() {
    let stdout = run(["summary", RECORD, "--utc-offset", "+9"]);
    assert!(stdout.status.success(), "{:?}", stdout.stderr);
    let report = std::str::from_utf8(&stdout.stdout).expect("console report is UTF-8");
    assert!(report.contains("トラッカー A"));
    assert!(report.contains("09:00:10"));

    let scratch = TempDir::new();
    for out_first in [true, false] {
        let destination = scratch.0.join(format!("集計-{out_first}.txt"));
        let path = destination.as_os_str();
        let output_option = [OsStr::new("--out"), path];
        let offset_option = [OsStr::new("--utc-offset"), OsStr::new("+9")];
        let (first, second) = if out_first {
            (output_option, offset_option)
        } else {
            (offset_option, output_option)
        };
        let output = run([OsStr::new("summary"), OsStr::new(RECORD)]
            .into_iter()
            .chain(first)
            .chain(second));
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
        let saved = fs::read(destination).expect("read the saved report");
        assert!(!saved.starts_with(b"\xef\xbb\xbf"));
        assert_eq!(saved, stdout.stdout);
    }
}

#[test]
fn summary_preserves_existing_output_and_the_input_record() {
    let scratch = TempDir::new();
    let input = scratch.0.join("input.jsonl");
    let original = fs::read(RECORD).expect("read the synthetic recording");
    fs::write(&input, &original).expect("write test input");
    let destination = scratch.0.join("summary.txt");
    let existing = "保存済みの集計\n";
    fs::write(&destination, existing).expect("write a preexisting report");

    for output_path in [&destination, &input] {
        let output = run([
            OsStr::new("summary"),
            input.as_os_str(),
            OsStr::new("--out"),
            output_path.as_os_str(),
        ]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert_eq!(fs::read(&input).expect("read the input"), original);
    assert_eq!(
        fs::read_to_string(destination).expect("read the preexisting report"),
        existing
    );
}

#[test]
fn summary_does_not_create_an_output_for_an_invalid_recording() {
    let scratch = TempDir::new();
    let input = scratch.0.join("invalid.jsonl");
    fs::write(&input, "invalid header\n").expect("write an invalid recording");
    let destination = scratch.0.join("summary.txt");
    let output = run([
        OsStr::new("summary"),
        input.as_os_str(),
        OsStr::new("--out"),
        destination.as_os_str(),
    ]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    assert!(!destination.exists());
}

#[test]
fn summary_rejects_missing_or_duplicate_out_arguments_without_writing() {
    let scratch = TempDir::new();
    for args in [
        &["--out"][..],
        &["--out", "--utc-offset"][..],
        &["--out", "first.txt", "--out", "second.txt"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
            .current_dir(&scratch.0)
            .args(["summary", RECORD])
            .args(args)
            .output()
            .expect("run the built offline tool");
        assert!(!output.status.success(), "accepted {args:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
        assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
    }
}

#[test]
fn rejects_bad_offsets_and_keeps_file_paths_private_in_errors() {
    assert_eq!(
        run(["summary", RECORD, "--utc-offset", "+24"])
            .status
            .code(),
        Some(1)
    );
    let missing = "missing-private-path-cli-test.jsonl";
    let output = run(["decode", missing]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(missing));
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "openut-summary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).expect("create test directory");
        Self(directory)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn offline_commands_accept_gzip_and_segmented_sessions_with_identical_results() {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let scratch = TempDir::new();
    let source = fs::read_to_string(RECORD).unwrap();
    let source: Vec<_> = source
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).unwrap();
            if value["type"] == "footer" {
                value["reason"] = Value::String("complete".into());
            }
            let mut bytes = serde_json::to_vec(&value).unwrap();
            bytes.push(b'\n');
            bytes
        })
        .collect();
    let source = source.concat();
    let plain = scratch.0.join("raw.jsonl");
    fs::write(&plain, &source).unwrap();
    let gzip = |bytes: &[u8]| {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    };
    let compressed = scratch.0.join("record.jsonl.gz");
    fs::write(&compressed, gzip(&source)).unwrap();
    let session = scratch.0.join("20260101-000000");
    fs::create_dir(&session).unwrap();
    let lines: Vec<_> = source.split_inclusive(|byte| *byte == b'\n').collect();
    let middle = lines.len() / 2;
    let mut first = lines[..middle].concat();
    let mut duration: Value = serde_json::from_slice(lines.last().unwrap()).unwrap();
    duration["reason"] = Value::String("duration".into());
    first.extend(serde_json::to_vec(&duration).unwrap());
    first.push(b'\n');
    let second = [lines[0], &lines[middle..].concat()].concat();
    fs::write(session.join("20260101-000000-001.jsonl"), first).unwrap();
    fs::write(session.join("20260101-000000-003.jsonl.gz"), gzip(&second)).unwrap();
    fs::write(
        session.join("20260101-000000-003.jsonl"),
        b"ignored duplicate",
    )
    .unwrap();
    fs::write(
        session.join("another-session-004.jsonl"),
        b"ignored unrelated file",
    )
    .unwrap();
    let inputs = [plain.as_path(), compressed.as_path(), session.as_path()];
    for command in ["decode", "summary"] {
        let expected = run([OsStr::new(command), inputs[0].as_os_str()]);
        assert!(expected.status.success());
        for input in &inputs[1..] {
            let actual = run([OsStr::new(command), input.as_os_str()]);
            assert!(
                actual.status.success(),
                "{}",
                String::from_utf8_lossy(&actual.stderr)
            );
            assert!(actual.stderr.is_empty());
            assert_eq!(actual.stdout, expected.stdout);
        }
    }
    let mut exported = Vec::new();
    for (index, input) in inputs.into_iter().enumerate() {
        let destination = scratch.0.join(format!("shared-{index}.jsonl"));
        let result = run([
            OsStr::new("export"),
            OsStr::new("--anonymize"),
            input.as_os_str(),
            destination.as_os_str(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stderr.is_empty());
        exported.push(fs::read(destination).unwrap());
    }
    assert_eq!(exported[0], exported[1]);
    assert_eq!(exported[0], exported[2]);
}
