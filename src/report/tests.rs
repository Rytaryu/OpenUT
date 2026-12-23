use super::*;

#[test]
fn prepared_environment_reports_the_typed_beta_preference() {
    for value in ["true", "false", "'private-value'"] {
        let config = format!("[update]\ncheck = false\nbeta = {value}\n");
        let bundle = prepare(
            &Environment::default(),
            Some(&config),
            Vec::new(),
            None,
            KnownValues::default(),
            now(),
        )
        .unwrap();
        let environment = bundle
            .entries
            .iter()
            .find(|entry| entry.name == "environment.txt")
            .unwrap();
        let text = std::str::from_utf8(&environment.bytes).unwrap();
        match value {
            "false" => assert!(!text.contains("update.beta")),
            "true" => assert!(text.contains("update.beta = true")),
            _ => assert!(text.contains("update.beta = （読めない値）")),
        }
        assert!(text.contains("update.check = false"));
        assert!(!text.contains("private-value"));
    }
}
use openut_dongle::record::{Device, EndReason, Header, Mode, RawReport, Record, RecordWriter};

mod attempts;

fn date(day: u8) -> LogDate {
    LogDate {
        year: 2026,
        month: 12,
        day,
    }
}

fn now() -> i64 {
    LogTime::from_local(date(6), 0, 0, 0, 0, UtcOffset(0))
        .unwrap()
        .0
}

#[test]
fn readme_omission_lines_name_the_affected_export_files() {
    let bundle = PreparedBundle {
        entries: Vec::new(),
        omissions: vec![Omission::EnvironmentPrivacy, Omission::RecordingPrivacy],
        omitted_record_lines: 12,
        omitted_log_lines: 0,
        includes_recording: false,
        created_ms: now(),
        recordings: vec![RecordingSummary {
            name: "dongle/20261206-000000.jsonl".to_owned(),
            first_wall_ms: Some(now() - 1000),
            last_wall_ms: Some(now()),
            omitted_lines: 12,
            has_footer: false,
        }],
        attempts: Vec::new(),
        attempt_omissions: Default::default(),
    };
    let readme = bundle.readme();
    assert!(readme.contains("environment.txt は、個人の情報を除けなかったため、入れていません\n"));
    assert!(readme.contains("個人の情報を除けなかった dongle/ のファイルは入れていません\n"));
    assert!(readme.contains("dongle/20261206-000000.jsonl の先頭から12行を除きました。\n"));
    assert!(readme.contains("範囲（UTC）: 2026-12-05 23:59:59 ～ 2026-12-06 00:00:00"));
    assert!(readme.contains("締めの行: なし"));
    assert_eq!(
        Omission::RecordingSize.message(),
        "大きさの上限を超える dongle/ のファイルは入れていません"
    );
}

#[test]
fn readme_keeps_timestamp_and_contents_without_removed_instructions() {
    for recording in [false, true] {
        let entries = if recording {
            vec![Entry {
                name: "dongle/record.jsonl".to_owned(),
                bytes: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        let bundle = PreparedBundle {
            entries,
            omissions: Vec::new(),
            omitted_record_lines: 0,
            omitted_log_lines: 0,
            includes_recording: recording,
            created_ms: now(),
            recordings: Vec::new(),
            attempts: Vec::new(),
            attempt_omissions: Default::default(),
        };
        let expected = if recording {
            "OpenUTの問題の報告\n作成日時（UTC）: 2026-12-06 00:00:00\n\n中身:\nREADME.txt\ndongle/record.jsonl\n"
        } else {
            "OpenUTの問題の報告\n作成日時（UTC）: 2026-12-06 00:00:00\n\n中身:\nREADME.txt\n"
        };
        assert_eq!(bundle.readme(), expected);
    }
}

fn known_short_values() -> KnownValues {
    let mut known = KnownValues::default();
    for (kind, value) in [
        (SecretKind::Pc, "AB"),
        (SecretKind::User, "cd"),
        (SecretKind::Wifi, "ef"),
        (SecretKind::WifiPassword, "gh"),
    ] {
        known.add(kind, value);
    }
    known
}

fn recording(reports: &[RawReport], ticks: usize) -> Vec<u8> {
    let header = Header {
        tool: "openut 0.0.0".to_owned(),
        mode: Mode::Record,
        started_wall_ms: now() - 1000,
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    for report in reports {
        writer.write_record(&Record::Input(report.clone())).unwrap();
    }
    for index in 0..ticks {
        writer
            .write_record(&Record::Tick {
                mono_us: 1_000_000 + index as u64 * 1000,
                wall_ms: now() - 500 + index as i64,
            })
            .unwrap();
    }
    writer
        .write_record(&Record::Footer {
            mono_us: 2_000_000,
            wall_ms: Some(now()),
            reports: reports.len() as u64,
            malformed: 0,
            estimated_lost: None,
            dropped_reports: None,
            reason: EndReason::Complete,
            time_reversed: 0,
        })
        .unwrap();
    writer.into_inner()
}

fn secret_report() -> RawReport {
    // Fabricated wire values, including deliberately short Wi-Fi fields.
    let payload = b"WHef,gh,aux,";
    let mut bytes = vec![
        0x28,
        0x34,
        0x12,
        1,
        2,
        3,
        4,
        5,
        6,
        1,
        1,
        payload.len() as u8,
    ];
    bytes.extend(payload);
    RawReport {
        mono_us: 0,
        wall_ms: now() - 1000,
        bytes,
    }
}

#[test]
fn short_names_are_removed_from_each_path_context_but_not_ordinary_words() {
    let input =
        "\\\\AB\\share\\ //ab/share/ \\\\?\\UNC\\AB\\share\\ C:\\Users\\cd\\ C:/Users/CD/\n";
    let mut redactor = Redactor::new(known_short_values());
    let output = redactor.redact(input).unwrap();
    assert!(output.contains("\\\\PC-1\\share\\"));
    assert!(output.contains("//PC-1/share/"));
    assert!(output.contains("\\\\?\\UNC\\PC-1\\share\\"));
    assert!(output.contains("C:\\Users\\USER-1\\"));
    assert!(output.contains("C:/Users/USER-1/"));
    assert!(redactor.check(&output));
    assert_eq!(
        redactor.redact("ok id ms AB cd ef gh\n").unwrap(),
        "ok id ms AB cd ef gh\n"
    );
    assert_eq!(
        redactor
            .redact("\\\\?\\C:\\safe\\ \\\\.\\device\\ https://github.com/\n")
            .unwrap(),
        "\\\\?\\C:\\safe\\ \\\\.\\device\\ https://github.com/\n"
    );
    assert!(!redactor.check("C:/Users/AB/file\n"));
    assert!(!redactor.check("//xy/share/\n"));
    let escaped = r#""\\\\AB\\share\\" "C:\\Users\\cd\\file" "\\\\?\\UNC\\AB\\share\\""#;
    let escaped = redactor.redact(escaped).unwrap();
    assert!(escaped.contains(r"\\\\PC-1\\share\\"));
    assert!(escaped.contains(r"C:\\Users\\USER-1\\file"));
    assert!(escaped.contains(r"\\\\?\\UNC\\PC-1\\share\\"));
    assert!(!redactor.check(r"\\\\AB\\share\\"));
    assert!(!redactor.check(r"C:\\Users\\cd\\file"));
    assert!(redactor.check(&escaped));
}

#[test]
fn known_values_and_user_profile_are_removed_without_case_or_utf8_leaks() {
    let mut known = KnownValues::default();
    known.add(SecretKind::Tracker, "SYNTHETIC-TRACKER-207");
    known.add(SecretKind::Radio, "AA:BB:CC:DD:EE:FF");
    known.add(SecretKind::Pc, "EXAMPLE-COMPUTER");
    known.add(SecretKind::User, "架空の利用者");
    known.add_user_profile("D:\\unusual\\synthetic-profile");
    let mut redactor = Redactor::new(known);
    let output = redactor.redact("synthetic-tracker-207 aa:bb:cc:dd:ee:ff example-computer 架空の利用者 D:/unusual/synthetic-profile\n").unwrap();
    for value in [
        "synthetic-tracker-207",
        "aa:bb:cc:dd:ee:ff",
        "example-computer",
        "架空の利用者",
        "synthetic-profile",
    ] {
        assert!(!output.to_lowercase().contains(value));
    }
    assert!(redactor.check(&output));
    assert!(!redactor.check("EXAMPLE-COMPUTER"));
    let mut unicode = KnownValues::default();
    unicode.add(SecretKind::User, "İSİM");
    let mut unicode = Redactor::new(unicode);
    let replaced = unicode.redact("前 i\u{307}si\u{307}m 後\n").unwrap();
    assert!(replaced.contains("USER-1"));
    assert!(!replaced.contains("i\u{307}"));
    assert!(unicode.redact("前 İSİM 後\n").unwrap().contains("USER-1"));
}

#[test]
fn complete_known_names_and_profiles_with_spaces_survive_context_boundaries() {
    // All names and paths in this fixture are fabricated.
    let mut known = KnownValues::default();
    known.add_user_profile(r"C:\Users\SYNTHETIC PERSON");
    let mut redactor = Redactor::new(known);
    let output = redactor
        .redact(concat!(
            "C:\\Users\\SYNTHETIC PERSON\\file.txt\n",
            "C:/Users/SYNTHETIC PERSON/file.txt\n",
            "\"C:\\\\Users\\\\SYNTHETIC PERSON\\\\file.txt\"\n",
        ))
        .unwrap();
    for private in ["SYNTHETIC", "PERSON"] {
        assert!(!output.contains(private));
    }
    assert_eq!(output.matches("file.txt").count(), 3);
    assert!(output.contains(r"\\file.txt"));
    assert!(redactor.check(&output));

    let mut known = KnownValues::default();
    known.add(SecretKind::User, "FAKE USER NAME");
    known.add(SecretKind::Pc, "FAKE PC NAME");
    let mut redactor = Redactor::new(known);
    let output = redactor
        .redact("C:/Users/FAKE USER NAME/file.txt \\\\FAKE PC NAME\\share\\file.txt\n")
        .unwrap();
    for private in ["FAKE", "USER NAME", "PC NAME"] {
        assert!(!output.contains(private));
    }
    assert!(output.contains("file.txt"));
    assert!(output.contains(r"\share\file.txt"));
    assert!(redactor.check(&output));
}

#[test]
fn config_summary_has_a_closed_allowlist_and_reuses_the_configuration_parser() {
    let source = r#"log_dir = '\\AB\share\logs'
[watch]
hub_process_names = ["ab.exe"]
[bridge]
send_velocity = true
angular_velocity = "off"
extra_prediction_ms = 17
identify_wait_ms = 999
[space]
axis_map = "+x+y+z"
body_rotation = "nonsense-private-value"
[setup]
handedness = "left"
camera_axis = "+Z"
progress = "button"
[k4]
wifi_country = "JP"
[record]
next_start = true
[future_private_name]
private_key = "synthetic-password"
"#;
    let output = config_summary(source);
    assert!(output.contains("log_dir = （既定と違う。値は入れない）"));
    assert!(output.contains("watch.hub_process_names = （既定と違う。値は入れない）"));
    assert!(output.contains("bridge.angular_velocity = \"off\""));
    assert!(output.contains("bridge.extra_prediction_ms = 17"));
    assert!(output.contains("bridge.identify_wait_ms = （読めない値）"));
    assert!(output.contains("space.body_rotation = （読めない値）"));
    assert!(output.contains("k4.wifi_country = \"JP\""));
    assert!(!output.contains("record.next_start"));
    assert!(output.contains("知らない設定の項目: 2"));
    assert!(!output.contains("bridge.send_velocity"));
    for private in [
        "AB",
        "ab.exe",
        "share",
        "future_private_name",
        "private_key",
        "synthetic-password",
        "nonsense-private-value",
    ] {
        assert!(
            !output.contains(private),
            "free input was copied: {private}"
        );
    }
    assert_eq!(
        config_summary("[bridge]\nangular_velocity = ['private']"),
        "bridge.angular_velocity = （読めない値）\n"
    );
    assert_eq!(config_summary("not valid toml"), "設定: （読めない値）\n");
    assert!(
        !config_summary("[bridge]\nangular_velocity = 'local'\n")
            .contains("bridge.angular_velocity")
    );
}

#[test]
fn obsolete_k4_identify_wait_values_are_excluded_from_prepared_report_files() {
    for (value, private) in [
        ("2400", "= 2400"),
        ("'synthetic-private-value'", "synthetic-private-value"),
    ] {
        let config = format!(
            "[bridge]\nidentify_wait_ms = 1200\n[k4]\nhost_pick_ms = 1300\nidentify_wait_ms = {value}\n"
        );
        let summary = config_summary(&config);
        assert!(summary.contains("bridge.identify_wait_ms = 1200"));
        assert!(summary.contains("k4.host_pick_ms = 1300"));
        assert!(summary.contains("知らない設定の項目: 1"));
        assert!(!summary.contains("k4.identify_wait_ms"));
        assert!(!summary.contains(private));

        // No known private values are registered: the closed allowlist alone
        // must keep the obsolete input out of the exported environment file.
        let bundle = prepare(
            &Environment::default(),
            Some(&config),
            Vec::new(),
            None,
            KnownValues::default(),
            now(),
        )
        .unwrap();
        let environment = bundle
            .entries
            .iter()
            .find(|entry| entry.name == "environment.txt")
            .unwrap();
        let text = std::str::from_utf8(&environment.bytes).unwrap();
        assert!(text.contains("bridge.identify_wait_ms = 1200"));
        assert!(text.contains("k4.host_pick_ms = 1300"));
        assert!(text.contains("知らない設定の項目: 1"));
        for entry in &bundle.entries {
            let text = String::from_utf8_lossy(&entry.bytes);
            assert!(!text.contains("k4.identify_wait_ms"));
            assert!(!text.contains(private));
        }
    }
}

#[test]
fn body_origin_reports_only_the_closed_names_and_omits_the_hub_default() {
    assert_eq!(
        config_summary("[space]\nbody_origin='dongle'"),
        "space.body_origin = \"dongle\"\n"
    );
    assert_eq!(config_summary("[space]\nbody_origin='vive_hub'"), "");
    for value in [
        "'hub'",
        "'synthetic-private-value'",
        "''",
        "42",
        "false",
        "['dongle']",
    ] {
        assert_eq!(
            config_summary(&format!("[space]\nbody_origin={value}")),
            "space.body_origin = （読めない値）\n"
        );
    }
}

#[test]
fn environment_copies_only_numeric_versions_and_typed_states() {
    let env = Environment {
        windows_version: Some("10 (26100)".to_owned()),
        steamvr_found: true,
        openut_driver: DriverState::Registered,
        hub_driver: DriverState::Disabled,
        tracker_firmware: vec![
            Some("1.0.999.178".to_owned()),
            Some("PRIVATE-MACHINE".to_owned()),
        ],
        ..Environment::default()
    };
    let text = env.text(None);
    assert!(text.starts_with(&crate::build_info::current().environment_header()));
    assert!(text.contains("Windows: 10 (26100)"));
    assert!(text.contains("Tracker 1 firmware: 1.0.999.178"));
    assert!(text.contains("Tracker 2 firmware: 不明"));
    assert!(!text.contains("PRIVATE-MACHINE"));
    let hostile = Environment {
        windows_version: Some("hostname-private".to_owned()),
        ..env
    };
    assert!(hostile.text(None).contains("Windows: 不明"));
    assert!(
        Environment::default()
            .text(None)
            .contains("VIVE Hub server: 不明")
    );
    for (value, expected) in [(true, "あり"), (false, "なし")] {
        let env = Environment {
            hub_running: Some(value),
            ..Environment::default()
        };
        assert!(
            env.text(None)
                .contains(&format!("VIVE Hub server: {expected}"))
        );
    }
}

#[test]
fn obsolete_command_preference_is_never_exported() {
    for value in ["false", "true", "'obsolete'", "[]"] {
        let text = config_summary(&format!("[develop]\nunconfirmed_commands = {value}\n"));
        assert!(!text.contains("develop"));
        assert!(!text.contains("unconfirmed_commands"));
        assert!(!text.contains("obsolete"));
    }
}

#[test]
fn obsolete_recording_preference_is_never_exported() {
    for value in ["false", "true", "'obsolete'", "[]"] {
        let text = config_summary(&format!("[record]\nnext_start = {value}\n"));
        assert!(!text.contains("next_start"));
        assert!(!text.contains("obsolete"));
    }
}

#[test]
fn motion_recording_summary_exports_only_the_valid_nondefault_boolean() {
    assert_eq!(
        config_summary("[record]\nmotion = true\n"),
        "record.motion = true\n"
    );
    assert_eq!(config_summary("[record]\nmotion = false\n"), "");
    for value in ["'synthetic-private-motion-value'", "12", "1.5", "[]"] {
        let text = config_summary(&format!("[record]\nmotion = {value}\n"));
        assert_eq!(text, "record.motion = （読めない値）\n");
        assert!(!text.contains("synthetic-private-motion-value"));
    }
}

#[test]
fn generated_session_names_cannot_copy_private_or_path_like_names() {
    for valid in [
        "20261206-000000",
        "20261206-235959-2",
        "20261206-235959-1234",
    ] {
        assert!(valid_session_name(valid), "{valid}");
    }
    for invalid in [
        "PRIVATE-PC",
        "20261306-000000",
        "20261206-246000",
        "20261206-000000-1",
        "20261206-000000-02",
        "20261206-000000/../private",
        "20261206-000000-18446744073709551616",
        "20261206-00000あ",
    ] {
        assert!(!valid_session_name(invalid), "{invalid}");
    }
    let bundle = prepare(
        &Environment::default(),
        None,
        Vec::new(),
        [SessionRecording {
            session: "PRIVATE-PC".to_owned(),
            recording: anonymized_recording(Cursor::new(recording(&[], 2))).unwrap(),
        }],
        KnownValues::default(),
        now(),
    )
    .unwrap();
    assert!(!bundle.includes_recording);
    assert!(bundle.omissions.contains(&Omission::RecordingPrivacy));
    assert!(!bundle.readme().contains("PRIVATE-PC"));
}

fn two_session_bundle() -> PreparedBundle {
    prepare(
        &Environment::default(),
        None,
        Vec::new(),
        ["20261206-120000", "20261206-110000"].map(|session| SessionRecording {
            session: session.to_owned(),
            recording: anonymized_recording(Cursor::new(recording(&[], 30))).unwrap(),
        }),
        KnownValues::default(),
        now(),
    )
    .unwrap()
}

#[test]
fn new_session_uses_the_budget_first_and_previous_requires_one_mebibyte() {
    let mut bundle = two_session_bundle();
    let newest = bundle
        .entries
        .iter()
        .find(|entry| entry.name.starts_with("dongle/"))
        .unwrap()
        .bytes
        .len();
    bundle.limit_recordings_with(newest + 700, 500);
    assert_eq!(bundle.recordings.len(), 2);
    let entries: Vec<_> = bundle
        .entries
        .iter()
        .filter(|entry| entry.name.starts_with("dongle/"))
        .collect();
    assert_eq!(entries[0].bytes.len(), newest);
    assert!(entries[1].bytes.len() <= 700);
    assert!(bundle.recordings[1].omitted_lines > 0);
    assert!(bundle.recordings[1].has_footer);
    for entry in entries {
        let mut reader = RecordReader::new(Cursor::new(&entry.bytes)).unwrap();
        while reader.read_record().unwrap().is_some() {}
        assert_eq!(reader.stats().malformed, 0);
    }
    let summary = &bundle.recordings[1];
    assert!(summary.first_wall_ms.unwrap() > now() - 500);
    assert_eq!(summary.last_wall_ms, Some(now()));

    let mut bundle = two_session_bundle();
    bundle.limit_recordings(newest + PREVIOUS_RECORD_MIN_BYTES - 1);
    assert_eq!(bundle.recordings.len(), 1);
    assert_eq!(bundle.recordings[0].name, "dongle/20261206-120000.jsonl");
}

#[test]
fn residual_alias_collision_omits_a_file_instead_of_asserting_privacy_success() {
    let mut known = KnownValues::default();
    // The prescribed alias contains this source value, so it cannot pass the independent check.
    known.add(SecretKind::User, "USER");
    let mut redactor = Redactor::new(known);
    assert!(redactor.redact("C:/Users/USER/file\n").is_none());
}

#[test]
fn complete_tail_never_cuts_a_line_or_a_utf8_character() {
    let bytes = "old line\n日本語の行\nlast line\nincomplete".as_bytes();
    let (tail, removed) = complete_tail(bytes, 13);
    assert_eq!(tail, b"last line\n");
    assert_eq!(removed, 2);
    assert!(std::str::from_utf8(&tail).is_ok());
    assert_eq!(complete_tail(b"one\ntwo\n", 4), (b"two\n".to_vec(), 1));
    assert_eq!(complete_tail(b"no complete line", 500), (Vec::new(), 0));
}

#[test]
fn truncated_anonymized_recording_preserves_header_footer_and_reader_contract() {
    let raw = recording(&[], 100);
    let checked = anonymized_recording(Cursor::new(raw)).unwrap();
    let original = &checked.bytes;
    let header_end = original.iter().position(|byte| *byte == b'\n').unwrap() + 1;
    let (small, removed) = trim_recording(original, header_end + 300).unwrap();
    assert!(removed > 0);
    assert!(small.len() <= header_end + 300);
    assert_eq!(&small[..header_end], &original[..header_end]);
    assert_eq!(
        small.split(|byte| *byte == b'\n').rev().nth(1),
        original.split(|byte| *byte == b'\n').rev().nth(1)
    );
    let mut reader = RecordReader::new(Cursor::new(&small)).unwrap();
    assert!(reader.header().anonymized);
    let mut ticks = 0;
    while let Some(record) = reader.read_record().unwrap() {
        ticks += usize::from(matches!(record, Record::Tick { .. }));
    }
    assert!(ticks < 100);
    assert_eq!(reader.stats().malformed, 0);
    assert!(trim_recording(original, header_end - 1).is_none());
    assert!(anonymized_recording(Cursor::new(b"not a recording")).is_none());
    let hostile = String::from_utf8(recording(&[], 0))
        .unwrap()
        .replace("openut 0.0.0", "C:/Users/cd/private");
    assert!(anonymized_recording(Cursor::new(hostile)).is_none());
    for tool in ["openut 0.0.0+AB", "openut 0.0.0-AB"] {
        let hostile = String::from_utf8(recording(&[], 0))
            .unwrap()
            .replace("openut 0.0.0", tool);
        assert!(anonymized_recording(Cursor::new(hostile)).is_none());
    }
    let beta = String::from_utf8(recording(&[], 0))
        .unwrap()
        .replace("openut 0.0.0", "openut 0.1.0-beta.1");
    assert!(anonymized_recording(Cursor::new(beta)).is_some());
}

#[test]
fn only_the_newest_oversized_log_is_trimmed_and_older_oversized_days_are_omitted() {
    let mut newest = b"x\n".repeat(LOG_BYTES / 2);
    newest.extend(b"last\n");
    let bundle = prepare(
        &Environment::default(),
        None,
        vec![
            LogInput {
                date: date(6),
                bytes: newest,
            },
            LogInput {
                date: date(5),
                bytes: b"old\n".to_vec(),
            },
        ],
        None,
        KnownValues::default(),
        now(),
    )
    .unwrap();
    let logs: Vec<_> = bundle
        .entries
        .iter()
        .filter(|entry| entry.name.starts_with("logs/"))
        .collect();
    assert_eq!(logs.len(), 1);
    assert!(logs[0].bytes.len() <= LOG_BYTES);
    assert!(logs[0].bytes.ends_with(b"last\n"));
    assert!(bundle.omitted_log_lines > 0);
    assert!(bundle.omissions.contains(&Omission::LogsSize));
    assert!(std::str::from_utf8(&logs[0].bytes).is_ok());
}

#[test]
fn short_wifi_fields_never_reappear_in_a_replayed_export_or_a_secret_log() {
    let raw = secret_report();
    let decoded = openut_dongle::decode::Decoder::default().decode_with_secrets(&raw.bytes);
    let secret = decoded.wifi_secret.unwrap();
    let log = format!("secret {secret} {secret:?}\n");
    assert!(!log.contains("gh"));
    let checked = anonymized_recording(Cursor::new(recording(&[raw], 2))).unwrap();
    let text = String::from_utf8_lossy(&checked.bytes);
    assert!(!text.contains("6768")); // the fabricated short password in hex
    let bundle = prepare(
        &Environment::default(),
        Some("log_dir='\\\\AB\\share\\logs'"),
        vec![LogInput {
            date: date(6),
            bytes: log.into_bytes(),
        }],
        Some(SessionRecording {
            session: "20261206-000000".to_owned(),
            recording: checked,
        }),
        known_short_values(),
        now(),
    )
    .unwrap();
    assert!(bundle.includes_recording);
    assert!(!bundle.readme().contains("体の動き"));
    assert!(
        bundle
            .entries
            .iter()
            .all(|entry| !entry.name.contains("AB") && !entry.name.contains("cd"))
    );
    assert!(
        bundle
            .entries
            .iter()
            .all(|entry| !String::from_utf8_lossy(&entry.bytes).contains("share"))
    );
}

#[test]
fn command_wifi_debug_cannot_copy_short_network_values_into_report_logs() {
    let secret = openut_command::WifiSecret::new(5000, "ef", "xy", "gh");
    let text = format!("{secret} {secret:?}\n");
    assert!(!text.contains("ef"));
    assert!(!text.contains("gh"));
    assert!(Redactor::new(known_short_values()).redact(&text).is_some());
}

#[test]
fn only_the_newest_seven_days_and_safe_archive_names_are_selected() {
    let logs = (1..=7)
        .map(|day| LogInput {
            date: date(day),
            bytes: format!("day {day}\n").into_bytes(),
        })
        .collect();
    let bundle = prepare(
        &Environment::default(),
        None,
        logs,
        None,
        KnownValues::default(),
        now(),
    )
    .unwrap();
    let names: Vec<_> = bundle
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert!(names.contains(&"logs/openut-20261206.log"));
    assert!(!names.contains(&"logs/openut-20261207.log"));
    assert_eq!(parse_log_name("openut-20261206.log"), Some(date(6)));
    for invalid in [
        "../openut-20261206.log",
        "openut-20260230.log",
        "tracker-names.json",
        "calibration.json",
        "OpenUT.log",
        "openut-20261206.log/private",
    ] {
        assert_eq!(parse_log_name(invalid), None);
    }
}

#[test]
fn this_run_inventory_keeps_serial_radio_and_wifi_values_after_a_disconnect() {
    let text = |payload: &[u8], mono_us| {
        let mut bytes = vec![
            0x28,
            0x34,
            0x12,
            1,
            2,
            3,
            4,
            5,
            6,
            1,
            1,
            payload.len() as u8,
        ];
        bytes.extend(payload);
        RawReport {
            mono_us,
            wall_ms: now(),
            bytes,
        }
    };
    let serial = text(b"NADSSYNTHETIC-DISCONNECTED-SERIAL", 0);
    let wifi = text(b"WHSYNTHETIC-NET-584,SYNTHETIC-PASSWORD-584,5842,", 1);
    let factory = text(b"NASSSYNTHETIC-FACTORY-SERIAL", 2);
    let name_without_wh = text(b"WsSYNTHETIC-SETTING-NET", 3);
    let password_without_wh = text(b"WpSYNTHETIC-SETTING-PASSWORD", 4);
    let disconnected = RawReport {
        mono_us: 5,
        wall_ms: now(),
        bytes: vec![0x18, 12, 0, 0, 0, 1, 1, 2, 3, 4, 5, 6],
    };
    let mut inventory = KnownValues::default();
    let mut decoder = openut_dongle::decode::Decoder::default();
    assert!(inventory.observe_report(&mut decoder, &serial));
    assert!(inventory.observe_report(&mut decoder, &wifi));
    assert!(!inventory.observe_report(&mut decoder, &serial));
    assert!(inventory.observe_report(&mut decoder, &factory));
    assert!(inventory.observe_report(&mut decoder, &name_without_wh));
    assert!(inventory.observe_report(&mut decoder, &password_without_wh));
    inventory.observe_report(&mut decoder, &disconnected);
    let mut merged = KnownValues::default();
    merged.merge(&inventory);
    let mut redactor = Redactor::new(merged);
    let private = "SYNTHETIC-DISCONNECTED-SERIAL 0203040506 02:03:04:05:06 SYNTHETIC-NET-584 SYNTHETIC-PASSWORD-584 SYNTHETIC-FACTORY-SERIAL SYNTHETIC-SETTING-NET SYNTHETIC-SETTING-PASSWORD 5842\n";
    let output = redactor.redact(private).unwrap();
    for value in [
        "SYNTHETIC-DISCONNECTED-SERIAL",
        "0203040506",
        "02:03:04:05:06",
        "SYNTHETIC-NET-584",
        "SYNTHETIC-PASSWORD-584",
        "SYNTHETIC-FACTORY-SERIAL",
        "SYNTHETIC-SETTING-NET",
        "SYNTHETIC-SETTING-PASSWORD",
    ] {
        assert!(!output.contains(value));
    }
    assert!(output.contains("TRACKER-1"));
    assert!(output.contains("WIFI-1"));
    assert!(output.contains("5842")); // the public frequency is not a password
    assert!(redactor.check(&output));
}
