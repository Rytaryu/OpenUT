use openut_bundle::slamlog::leading_seconds;
use openut_bundle::{Date, MapAliases, MapRole, SlamParser};

#[test]
fn leading_elapsed_seconds_accept_documented_prefixes_only() {
    for (line, expected) in [
        ("[10041.708516] D SLAM : any body", 10041.708516),
        ("[ 6829.577537] I SLAM : any body", 6829.577537),
        ("[\t0.125]", 0.125),
        ("[0] I SLAM : zero", 0.0),
    ] {
        assert_eq!(leading_seconds(line), Some(expected));
    }
    for line in [
        "10041.708516] D SLAM : missing bracket",
        " [10041.708516] D SLAM : not at the beginning",
        "[10041.708516 D SLAM : missing close",
        "[]",
        "[ ]",
        "[not-a-number]",
        "[-1.2]",
        "[+1.2]",
        "[NaN]",
        "[inf]",
        "[1e3]",
        "[1.2.3]",
        "[1.2 ]",
        "[\n1.2]",
    ] {
        assert_eq!(leading_seconds(line), None, "{line:?}");
    }
    let overflow = format!("[{}.0]", "9".repeat(400));
    assert_eq!(leading_seconds(&overflow), None);
}

#[test]
fn folder_boundary_flushes_partial_line_and_starts_a_new_session() {
    let date = Date::new(2026, 12, 13).unwrap();
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date, 7, &mut aliases);
    let mut records = Vec::new();
    parser.push(
        b"[9000.0] I SLAM : [PrepareLoadMap] Has received host map UUID.\n\
[9001.0] I SLAM : [LoadMapsInMultiMap] map id:synthetic-map, kf:10, mp:20, t:12-12 20:00:00.000, last_t:12-12 21:00:00.000",
        |record| records.push(record),
    );
    parser.finish_folder(|record| records.push(record));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session, 0);
    assert_eq!(records[0].role, Some(MapRole::Client));
    assert!(records[0].loaded.is_some());
    assert!(records[0].saved.is_none());
    parser.push(
        b"[1.0] I SLAM : [SaveMapsInMultiMap] id:synthetic-map, kf:11, mp:22, t:12-12 20:00:00.000, last_t:12-12 21:00:00.000, order:1\n",
        |record| records.push(record),
    );
    parser.finish(|record| records.push(record));
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].session, 1);
    assert_eq!(records[1].device_index, 7);
    assert_eq!(records[1].role, None);
    assert_eq!(records[0].map, records[1].map);
    assert_eq!(records[1].map.as_deref(), Some("MAP-A"));
    assert!(records[1].loaded.is_none());
    assert_eq!(records[1].saved.as_ref().unwrap().at, None);
    assert_eq!(records[1].saved.as_ref().unwrap().kf, 11);
}

#[test]
fn folder_boundary_resets_the_ending_marker_without_an_extra_session() {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(Date::new(2026, 12, 13).unwrap(), 0, &mut aliases);
    let mut records = Vec::new();
    parser.push(b"[9.0] I SLAM : [INFO] Saving Room Setup\n", |record| {
        records.push(record)
    });
    parser.finish_folder(|record| records.push(record));
    parser.push(
        b"[1.0] I SLAM : [MapInfo]: FOV: 70 % isNew: 0 matched: 10101010101010\n",
        |record| records.push(record),
    );
    parser.finish(|record| records.push(record));
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].session, 0);
    assert_eq!(records[1].session, 1);
    assert_eq!(records[1].fov_first, Some(70.0));
}
