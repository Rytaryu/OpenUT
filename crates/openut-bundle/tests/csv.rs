use std::cell::Cell;

use openut_bundle::{
    Column, Columns, CsvReader, Date, ReadError, ReadStats, Row, TimeBase, TimeConfig,
};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

fn config() -> TimeConfig {
    TimeConfig {
        date: Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    }
}

fn read(bytes: &[u8], chunk_size: usize) -> (Vec<Row>, ReadStats) {
    let mut reader = CsvReader::new(bytes.chunks(chunk_size), Columns::default(), config());
    let rows = reader.by_ref().collect::<Result<Vec<_>, _>>().unwrap();
    (rows, reader.stats())
}

#[test]
fn arbitrary_chunks_bom_crlf_and_final_line_without_newline_have_identical_results() {
    let fixture = include_str!("../../../tests/fixtures/bundle/lk1-synthetic.csv");
    let input = format!("\u{feff}{}", fixture.trim_end().replace('\n', "\r\n"));
    let baseline = read(input.as_bytes(), input.len());
    assert_eq!(
        baseline.1,
        ReadStats {
            rows: 2,
            unparsed: 0,
            empty_file: false
        }
    );
    assert_eq!(
        baseline.0[0].vector(Column::ImuPos),
        Some([1.2345, 2.0, -3.0])
    );
    assert_eq!(baseline.0[0].status(), 200);
    assert_eq!(baseline.0[1].time.base, TimeBase::Relative);
    for size in [1, 2, 3, 7, 64, 180] {
        assert_eq!(read(input.as_bytes(), size), baseline);
    }
}

#[test]
fn malformed_lines_are_counted_and_the_next_valid_line_is_read() {
    let mut input = format!("{HEADER}\n0,200,1,2,3,80\n").into_bytes();
    for line in [
        "0.01,200,1,2,80",         // too few columns
        "0.02,200,1,2,3,80,extra", // one extra nonempty column
        "0.03,200,1,2,3,80,,",     // two extra columns
        "0.04,\"200\",1,2,3,80",   // any quotation mark rejects the whole line
        "0.05,bad,1,2,3,80",
        "0.06,200,nan,2,3,80",
        "0.07,200,1,2,3,inf",
    ] {
        input.extend_from_slice(line.as_bytes());
        input.push(b'\n');
    }
    input.extend_from_slice(b"0.08,200,1,2,3,\xff\n");
    input.extend_from_slice(b"0.09,301,4,5,6,70\n");
    let (rows, stats) = read(&input, 1);
    assert_eq!(stats.rows, 2);
    assert_eq!(stats.unparsed, 8);
    assert_eq!(rows[1].line, 11);
    assert_eq!(rows[1].time.micros, 90_000);
}

#[test]
fn required_header_failures_report_logical_and_searched_names_without_row_values() {
    let mut reader = CsvReader::new(
        [b"SYS_ENQTS,IMU_pose_x,synthetic-private-header\n".as_slice()].into_iter(),
        Columns::default(),
        config(),
    );
    let error = reader.next().unwrap().unwrap_err();
    let ReadError::MissingColumns { line, columns } = &error else {
        panic!("missing columns")
    };
    assert_eq!(*line, 1);
    assert_eq!(
        columns
            .iter()
            .map(|missing| missing.column)
            .collect::<Vec<_>>(),
        [Column::Status, Column::ImuPos, Column::Inlier]
    );
    let output = format!("{error} {error:?}");
    assert!(output.contains("status") && output.contains("pose_tracking_status"));
    assert!(output.contains("imu_pos") && output.contains("IMU_pose_y"));
    assert!(!output.contains("synthetic-private-header"));
    assert!(reader.next().is_none());
}

#[test]
fn optional_fields_are_missing_individually_and_row_debug_does_not_expose_values() {
    let input = format!(
        "{HEADER},MapState,Blur,ignored\n0,200,1234.5,2,3,80,MAP_REUSE_OK,synthetic-private-optional,synthetic-private-ignored\n0,200,1234.5,2,3,80,MAP reuse,bad,other\n0,200,1234.5,2,3,80,123,bad,other\n"
    );
    let mut reader = CsvReader::new(input.as_bytes().chunks(5), Columns::default(), config());
    assert_eq!(reader.time_config(), config());
    let rows = reader.by_ref().collect::<Result<Vec<_>, _>>().unwrap();
    let report = reader.columns_report().unwrap();
    assert!(report.found.contains(&Column::MapState));
    assert!(report.missing.contains(&Column::ImuRot));
    assert_eq!(rows[0].map_state(), Some("MAP_REUSE_OK"));
    assert_eq!(rows[0].number(Column::Blur), None);
    assert_eq!(rows[1].map_state(), None);
    assert_eq!(rows[2].map_state(), None);
    assert_eq!(reader.stats().unparsed, 0);
    let output = format!("{:?}", rows[0]);
    assert!(!output.contains("1234.5"));
    assert!(!output.contains("1.2345"));
    assert!(!output.contains("synthetic-private"));
    assert!(!output.contains("MAP_REUSE_OK"));
}

#[test]
fn only_selected_trimmed_original_fields_affect_duplicate_identity() {
    let input = format!(
        "{HEADER},Blur,ignored\n0,200,1,2,3,80, bad ,first\n0,200, 1 ,2,3,80,bad,second\n0,200,1.0,2,3,80,bad,second\n0,200,1,2,3,80,other,second\n"
    );
    let (mut rows, _) = read(input.as_bytes(), 3);
    for row in &mut rows {
        row.line = 2;
    }
    assert_eq!(
        rows[0], rows[1],
        "trimming and ignored fields do not alter duplicate identity"
    );
    assert_eq!(
        rows[0].vector(Column::ImuPos),
        rows[2].vector(Column::ImuPos)
    );
    assert_ne!(
        rows[0], rows[2],
        "1 and 1.0 are different original field text"
    );
    assert_ne!(
        rows[0], rows[3],
        "unreadable optional fields retain their original text"
    );
    let absent = format!("{HEADER}\n0,200,1,2,3,80\n");
    let (other, _) = read(absent.as_bytes(), 4);
    assert_ne!(
        rows[0], other[0],
        "absent optional columns differ from unreadable ones"
    );
}

#[test]
fn partially_missing_optional_vectors_keep_each_component_presence_in_identity() {
    let mut rows = Vec::new();
    for extra in ["", ",IMU_Yaw", ",IMU_Pitch", ",IMU_Yaw,IMU_Pitch,IMU_Roll"] {
        let fields = match extra {
            "" => "",
            ",IMU_Yaw,IMU_Pitch,IMU_Roll" => ",bad,bad,bad",
            _ => ",bad",
        };
        let input = format!("{HEADER}{extra}\n0,200,1,2,3,80{fields}\n");
        let (parsed, stats) = read(input.as_bytes(), 3);
        assert_eq!(stats.unparsed, 0);
        assert_eq!(parsed[0].vector(Column::ImuRot), None);
        rows.push(parsed.into_iter().next().unwrap());
    }
    for left in 0..rows.len() {
        for right in left + 1..rows.len() {
            assert_ne!(
                rows[left], rows[right],
                "different present components are not copies"
            );
        }
    }
}

#[test]
fn oversized_lines_are_discarded_once_and_recover_with_bounded_partial_storage() {
    use openut_bundle::MAX_LINE_BYTES;

    let header = format!("{HEADER},ignored\n");
    let prefix = "0,200,1,2,3,80,";
    let exact = format!("{prefix}{}", "x".repeat(MAX_LINE_BYTES - prefix.len()));
    let input = format!("{header}{exact}\n{exact}x\n1,301,4,5,6,70,ok\n");
    for chunk_size in [1, 79, MAX_LINE_BYTES + 1] {
        let (rows, stats) = read(input.as_bytes(), chunk_size);
        assert_eq!(stats.rows, 2);
        assert_eq!(stats.unparsed, 1);
        assert_eq!(rows[1].line, 4);
        assert_eq!(rows[1].time.micros, 1_000_000);
    }
    let input = format!("{header}{exact}\n{}", "x".repeat(MAX_LINE_BYTES * 3));
    let (_, stats) = read(input.as_bytes(), 79);
    assert_eq!(stats.rows, 1);
    assert_eq!(
        stats.unparsed, 1,
        "an oversized EOF line is counted just once"
    );
}

#[test]
fn unknown_first_time_is_fatal_while_later_shape_changes_are_unparsed() {
    let input = format!("{HEADER}\nnot-a-time,200,1,2,3,80\n1,200,1,2,3,80\n");
    let mut reader = CsvReader::new(input.as_bytes().chunks(4), Columns::default(), config());
    assert_eq!(reader.next(), Some(Err(ReadError::UnknownTime { line: 2 })));
    assert!(reader.next().is_none());
    let input = format!(
        "{HEADER}\n0,200,1,2,3,80\n1700000000,200,1,2,3,80\n2026-12-03 01:00:00.000,200,1,2,3,80\n1,200,1,2,3,80\n"
    );
    let (_, stats) = read(input.as_bytes(), 9);
    assert_eq!(stats.rows, 2);
    assert_eq!(stats.unparsed, 2);
}

#[test]
fn empty_files_are_counted_without_a_missing_header_error() {
    for bytes in [
        b"".as_slice(),
        b"\r\n\n  \n".as_slice(),
        b"\xef\xbb\xbf\r\n\n".as_slice(),
    ] {
        let mut reader = CsvReader::new(bytes.chunks(1), Columns::default(), config());
        assert!(reader.next().is_none());
        assert!(reader.columns_report().is_none());
        assert_eq!(
            reader.stats(),
            ReadStats {
                rows: 0,
                unparsed: 0,
                empty_file: true
            }
        );
    }
}

#[test]
fn the_reader_pulls_only_what_is_needed_and_streams_ninety_thousand_rows() {
    let pulled = Cell::new(0_u64);
    let header = format!("{HEADER}\n");
    let data = b"0,200,1,2,3,80\n";
    let chunks = std::iter::once(header.as_bytes())
        .chain(std::iter::repeat_n(data.as_slice(), 90_000))
        .inspect(|_| pulled.set(pulled.get() + 1));
    let mut reader = CsvReader::new(chunks, Columns::default(), config());
    assert_eq!(pulled.get(), 0);
    assert!(reader.next().unwrap().is_ok());
    assert_eq!(
        pulled.get(),
        2,
        "a single row does not consume later chunks"
    );
    for row in reader.by_ref() {
        assert!(row.is_ok());
    }
    assert_eq!(reader.stats().rows, 90_000);
    assert_eq!(reader.stats().unparsed, 0);
}

#[test]
fn arbitrary_byte_chunks_do_not_panic() {
    let mut state = 0x1234_5678_u32;
    for _ in 0..128 {
        let mut bytes = format!("{HEADER}\n").into_bytes();
        for _ in 0..256 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            bytes.push((state >> 24) as u8);
        }
        bytes.extend_from_slice(b"\n1,200,1,2,3,80\n");
        let reader = CsvReader::new(bytes.chunks(3), Columns::default(), config());
        for _ in reader {}
    }
}
