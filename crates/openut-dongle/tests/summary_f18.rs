//! Synthetic recording replays for the reception-bounded summary contract (F-18).

use std::io::Cursor;

use openut_dongle::record::{RawReport, Record, RecordReader, RecordWriter};
use openut_dongle::summary::{SummaryOptions, write_summary_with_options};

const HEADER: &str = include_str!("../../../tests/fixtures/dongle/m2-3-cli.jsonl");
const WALL_MS: i64 = 1_764_288_000_000;
// A locally administered synthetic identifier; no real device data is used.
const ADDRESS: [u8; 6] = [0x02, 0xfa, 0xce, 0x29, 0x30, 0x01];

fn input(millis: u64, bytes: Vec<u8>) -> Record {
    Record::Input(RawReport {
        mono_us: millis * 1_000,
        wall_ms: WALL_MS + millis as i64,
        bytes,
    })
}

fn report(millis: u64, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0, 0x28, 0, 0];
    bytes.extend(ADDRESS);
    bytes.extend(kind.to_le_bytes());
    bytes.push(payload.len().try_into().unwrap());
    bytes.extend(payload);
    input(millis, bytes)
}

fn pose(millis: u64, status: u8) -> Record {
    let mut payload = [0; 37];
    payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
    payload[36] = status;
    report(millis, 0x0110, &payload)
}

fn text(millis: u64, value: &[u8]) -> Record {
    report(millis, 0x0101, value)
}

fn tick(millis: u64) -> Record {
    Record::Tick {
        mono_us: millis * 1_000,
        wall_ms: WALL_MS + millis as i64,
    }
}

fn summary(records: &[Record], options: SummaryOptions) -> String {
    let fixture = RecordReader::new(Cursor::new(HEADER)).unwrap();
    let mut recording = Vec::new();
    {
        let mut writer = RecordWriter::new(&mut recording, fixture.header()).unwrap();
        for record in records {
            writer.write_record(record).unwrap();
        }
        writer.flush().unwrap();
    }
    let mut output = Vec::new();
    write_summary_with_options(Cursor::new(recording), &mut output, None, options).unwrap();
    String::from_utf8(output).unwrap()
}

fn ranges<'a>(output: &'a str, prefix: &str) -> Vec<(&'a str, &'a str)> {
    output
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(prefix))
        .map(|line| {
            let (from, rest) = line.split_once(" 秒 ").unwrap();
            let end = rest
                .split_once("〜 ")
                .unwrap()
                .1
                .split_once(" 秒")
                .unwrap()
                .0;
            (from, end)
        })
        .collect()
}

fn losses(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter(|line| line.contains("追跡なし（姿勢、5 秒以上）:"))
        .collect()
}

#[test]
fn f18_a_state_totals_match_the_two_receiving_intervals() {
    let mut records: Vec<_> = (0..=20)
        .map(|sec| pose(sec * 1_000, if (10..16).contains(&sec) { 3 } else { 2 }))
        .collect();
    records.push(tick(30_000));
    records.extend((50..=55).map(|sec| pose(sec * 1_000, 2)));
    let output = summary(&records, SummaryOptions::default());
    assert_eq!(
        ranges(&output, "受信中: "),
        [("0.000", "22.000"), ("50.000", "55.000")]
    );
    assert!(
        output.contains(
            "状態の合計時間（姿勢）: 2 (追跡中) 21.000 秒、3 (喪失、向きだけ有効) 6.000 秒"
        ),
        "{output}"
    );
    assert!(output.contains("状態の切り替わり（姿勢）: 2 回"));
    assert_eq!(
        ranges(&output, "追跡なし（姿勢、5 秒以上）: "),
        [("10.000", "16.000")]
    );
    assert!(losses(&output)[0].contains("追跡中に戻った"));
}

fn interrupted(power_off: bool) -> Vec<Record> {
    let mut records: Vec<_> = (0..=14)
        .map(|sec| pose(sec * 1_000, if sec < 10 { 2 } else { 3 }))
        .collect();
    if power_off {
        records.push(text(14_000, b"APF"));
    }
    records.extend((40..=52).map(|sec| pose(sec * 1_000, if sec < 50 { 3 } else { 2 })));
    records
}

#[test]
fn f18_b_silence_closes_at_the_deadline_and_power_off_at_the_event() {
    let output = summary(&interrupted(false), SummaryOptions::default());
    assert_eq!(
        ranges(&output, "受信中: "),
        [("0.000", "16.000"), ("40.000", "52.000")]
    );
    assert!(output.contains("2 (追跡中) 12.000 秒、3 (喪失、向きだけ有効) 16.000 秒"));
    assert!(output.contains("状態の切り替わり（姿勢）: 2 回"));
    assert_eq!(
        ranges(&output, "追跡なし（姿勢、5 秒以上）: "),
        [("10.000", "16.000"), ("40.000", "50.000")]
    );
    assert!(losses(&output)[0].contains("受信が終わった"));
    assert!(losses(&output)[1].contains("追跡中に戻った"));

    let off = summary(&interrupted(true), SummaryOptions::default());
    assert_eq!(
        ranges(&off, "受信中: "),
        [("0.000", "14.000"), ("40.000", "52.000")]
    );
    assert!(off.contains("2 (追跡中) 12.000 秒、3 (喪失、向きだけ有効) 14.000 秒"));
    assert_eq!(
        ranges(&off, "追跡なし（姿勢、5 秒以上）: "),
        [("40.000", "50.000")]
    );
}

#[test]
fn f18_c_exact_threshold_and_eof_reason() {
    for (end_ms, count) in [(4_900, 0), (5_000, 1)] {
        let mut records: Vec<_> = (0..=4).map(|sec| pose(sec * 1_000, 3)).collect();
        records.push(tick(end_ms));
        let output = summary(&records, SummaryOptions::default());
        assert_eq!(losses(&output).len(), count, "{output}");
        if count == 1 {
            assert!(losses(&output)[0].contains("記録の終わり"));
        }
    }
}

#[test]
fn f18_d_selects_the_longest_twenty_then_displays_chronologically() {
    let mut records = Vec::new();
    let mut now = 0;
    let mut expected = Vec::new();
    // Increasing lengths ensure selecting the first twenty would be observably wrong.
    for length in 5..30 {
        let start = now;
        for _ in 0..length {
            records.push(pose(now * 1_000, 3));
            now += 1;
        }
        records.push(pose(now * 1_000, 2));
        if length >= 10 {
            expected.push((format!("{start}.000"), format!("{now}.000")));
        }
        now += 1;
    }
    let output = summary(&records, SummaryOptions::default());
    let actual: Vec<_> = ranges(&output, "追跡なし（姿勢、5 秒以上）: ")
        .into_iter()
        .map(|(from, end)| (from.to_owned(), end.to_owned()))
        .collect();
    assert_eq!(actual, expected, "{output}");
    let overflow: Vec<_> = output
        .lines()
        .filter(|line| line.contains("5 区間") && line.contains("35.000 秒"))
        .collect();
    assert_eq!(overflow.len(), 1, "{output}");
}

#[test]
fn sources_restart_only_at_their_first_report_in_each_receiving_interval() {
    let mut records = vec![text(0, b"P61:6,3")];
    records.extend((1..=6).map(|sec| pose(sec * 1_000, 2)));
    records.push(text(10_000, b"NAZZ"));
    records.push(text(11_000, b"P61:6,3"));
    records.extend((12..=16).map(|sec| pose(sec * 1_000, 2)));
    let output = summary(&records, SummaryOptions::default());
    assert_eq!(
        ranges(&output, "受信中: "),
        [("0.000", "8.000"), ("10.000", "16.000")]
    );
    assert!(
        output.contains("状態の合計時間（姿勢）: 2 (追跡中) 11.000 秒"),
        "{output}"
    );
    assert!(
        output.contains("状態の合計時間（P61:6）: 3 (喪失、向きだけ有効) 13.000 秒"),
        "{output}"
    );
    assert!(output.contains("状態の切り替わり（P61:6）: 0 回"));
}

#[test]
fn f18_e_sensitive_categories_remain_counts_only_in_both_modes() {
    let mut records = vec![pose(0, 2)];
    for (index, kind) in ["WH", "NADS", "NASS", "NASI", "NAPI", "NADN", "C"]
        .into_iter()
        .enumerate()
    {
        records.push(text(
            index as u64 * 100,
            format!("{kind}F18_FAKE_PRIVATE").as_bytes(),
        ));
    }
    for setup_timeline in [false, true] {
        let output = summary(
            &records,
            SummaryOptions {
                setup_timeline,
                ..SummaryOptions::default()
            },
        );
        for kind in ["WH", "NADS", "NASS", "NASI", "NAPI", "NADN", "C…"] {
            assert!(
                output.contains(&format!("機密の文字列: {kind} 1 件")),
                "{output}"
            );
        }
        for private in ["F18_FAKE_PRIVATE", "02face293001", "02:fa:ce:29:30:01"] {
            assert!(!output.contains(private));
        }
        if !setup_timeline {
            assert!(output.contains("詳細: --setup-timeline"));
        }
    }
}
