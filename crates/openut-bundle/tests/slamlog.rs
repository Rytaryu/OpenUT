use openut_bundle::{Date, MAX_LINE_BYTES, MapAliases, MapRole, MapSession, SlamParser};

fn date() -> Date {
    Date::new(2027, 1, 3).unwrap()
}

fn load(id: &str, kf: &str, created: &str) -> String {
    format!(
        "[LoadMapsInMultiMap] map id:{id}, kf:{kf}, mp:4000, t:{created}, last_t:01-02 21:30:00.123\n"
    )
}

fn save(id: &str) -> String {
    format!(
        "[SaveMapsInMultiMap] id:{id}, kf:240, mp:6000, t:12-30 20:00:00.456, last_t:01-02 21:30:00.123, order:2\n"
    )
}

fn parse(text: &[u8], size: usize) -> Vec<MapSession> {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date(), 7, &mut aliases);
    let mut rows = Vec::new();
    for chunk in text.chunks(size) {
        parser.push(chunk, |row| rows.push(row));
    }
    parser.finish(|row| rows.push(row));
    rows
}

#[test]
fn five_forms_keep_load_save_and_first_last_metrics_together() {
    let text = format!(
        "\u{feff}unconfirmed-prefix [PrepareLoadMap] Has received host map UUID.\r\n\
         [MapInfo]: FOV: 65 % isNew: 0 matched: 10101010101010\n\
         {}\
         [MapInfo]: FOV: 72.5 % isNew: 0 matched: 11111111111111\n\
         [INFO] Saving Room Setup .....\n\
         {}",
        load("secret-map-123", "200", "12-30 20:00:00.456"),
        save("secret-map-123"),
    );
    let expected = parse(text.as_bytes(), text.len());
    for size in [1, 2, 3, 17, 64] {
        assert_eq!(parse(text.as_bytes(), size), expected);
    }
    assert_eq!(expected.len(), 1);
    let row = &expected[0];
    assert_eq!((row.device_index, row.session), (7, 0));
    assert_eq!(row.role, Some(MapRole::Client));
    assert_eq!(row.map.as_deref(), Some("MAP-A"));
    assert_eq!(row.map_created.as_deref(), Some("2026-12-30 20:00:00.456"));
    let loaded = row.loaded.as_ref().unwrap();
    assert_eq!((loaded.kf, loaded.mp), (200, 4000));
    assert_eq!(loaded.at.as_deref(), Some("2027-01-02 21:30:00.123"));
    let saved = row.saved.as_ref().unwrap();
    assert_eq!((saved.kf, saved.mp, saved.order), (240, 6000, 2));
    assert_eq!(saved.at, None);
    assert_eq!((row.fov_first, row.fov_last), (Some(65.0), Some(72.5)));
    assert_eq!(row.matched_first.as_deref(), Some("10101010101010"));
    assert_eq!(row.matched_last.as_deref(), Some("11111111111111"));
}

#[test]
fn partial_save_has_no_invented_load_role_or_row_time() {
    let rows = parse(save("private-id").trim_end().as_bytes(), 5);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].loaded, None);
    assert_eq!(rows[0].role, None);
    assert_eq!(rows[0].saved.as_ref().unwrap().at, None);

    let rows = parse(b"[MapInfo]: FOV: 0 % isNew: 1 matched: 00000000000000", 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].map, None);
    assert_eq!(rows[0].map_created, None);
    assert_eq!(rows[0].loaded, None);
    assert_eq!(rows[0].saved, None);

    let rows = parse(b"[INFO] Saving Room Setup\n", 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session, 0);
    assert_eq!(rows[0].map, None);
    assert_eq!(rows[0].map_created, None);
    assert_eq!(rows[0].loaded, None);
    assert_eq!(rows[0].saved, None);
}

#[test]
fn map_changes_keep_session_and_real_end_advances_session() {
    let text = format!(
        "[PrepareLoadMap] Has received host map UUID.\n{}{}\
         [INFO] Saving Room Setup\n{}\
         unknown database close line\n\
         [MapInfo]: FOV: 70 % isNew: 0 matched: 00000000000001\n{}",
        load("map-one", "1", "12-30 20:00:00.456"),
        load("map-two", "2", "12-30 20:00:00.456"),
        save("map-two"),
        load("map-one", "3", "12-30 20:00:00.456"),
    );
    let rows = parse(text.as_bytes(), 7);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter().map(|row| row.session).collect::<Vec<_>>(),
        [0, 0, 1]
    );
    assert_eq!(rows[0].map.as_deref(), Some("MAP-A"));
    assert_eq!(rows[1].map.as_deref(), Some("MAP-B"));
    assert_eq!(rows[2].map.as_deref(), Some("MAP-A"));
    assert_eq!(rows[0].role, Some(MapRole::Client));
    assert_eq!(rows[1].role, Some(MapRole::Client));
    assert_eq!(rows[2].role, None);
    assert!(rows[1].saved.is_some());
    assert_eq!(rows[2].fov_first, Some(70.0));
}

#[test]
fn aliases_are_shared_across_devices_and_extend_beyond_z() {
    let mut aliases = MapAliases::new();
    let mut rows = Vec::new();
    {
        let mut parser = SlamParser::new(date(), 1, &mut aliases);
        for id in 0..28 {
            parser.push(
                load(&format!("secret-{id}"), "1", "12-30 20:00:00.456").as_bytes(),
                |row| rows.push(row),
            );
        }
        parser.finish(|row| rows.push(row));
    }
    {
        let mut parser = SlamParser::new(date(), 9, &mut aliases);
        parser.push(save("secret-0").as_bytes(), |row| rows.push(row));
        parser.finish(|row| rows.push(row));
    }
    assert_eq!(rows[25].map.as_deref(), Some("MAP-Z"));
    assert_eq!(rows[26].map.as_deref(), Some("MAP-AA"));
    assert_eq!(rows[27].map.as_deref(), Some("MAP-AB"));
    assert_eq!(rows[28].map.as_deref(), Some("MAP-A"));
    assert_eq!(rows[28].device_index, 9);
    assert!(!format!("{aliases:?} {rows:?}").contains("secret-"));
}

#[test]
fn physical_file_boundary_flushes_line_but_keeps_session() {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date(), 0, &mut aliases);
    let mut rows = Vec::new();
    parser.push(
        load("private-map", "2", "12-30 20:00:00.456")
            .trim_end()
            .as_bytes(),
        |row| rows.push(row),
    );
    parser.finish_file(|row| rows.push(row));
    assert!(rows.is_empty());
    parser.push(b"\xef\xbb\xbf[INFO] Saving Room Setup\r\n", |row| {
        rows.push(row)
    });
    parser.push(save("private-map").as_bytes(), |row| rows.push(row));
    parser.finish(|row| rows.push(row));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session, 0);
    assert!(rows[0].loaded.is_some());
    assert!(rows[0].saved.is_some());
}

#[test]
fn malformed_known_lines_do_not_destroy_previous_values() {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date(), 0, &mut aliases);
    let mut rows = Vec::new();
    parser.push(
        load("private-map", "12", "12-30 20:00:00.456").as_bytes(),
        |row| rows.push(row),
    );
    parser.push(
        b"[MapInfo]: FOV: 65 % isNew: 0 matched: 10101010101010\n",
        |row| rows.push(row),
    );
    for invalid in [
        load("other-map", "18446744073709551616", "12-30 20:00:00.456"),
        load("other-map", "-1", "12-30 20:00:00.456"),
        "[MapInfo]: FOV: NaN % isNew: 0 matched: 10101010101010\n".into(),
        "[MapInfo]: FOV: 101 % isNew: 0 matched: 10101010101010\n".into(),
        "[MapInfo]: FOV: 1 % isNew: 2 matched: 10101010101010\n".into(),
        "[MapInfo]: FOV: 1 % isNew: 0 matched: private-value\n".into(),
    ] {
        parser.push(invalid.as_bytes(), |row| rows.push(row));
    }
    parser.push(
        b"unknown position=123.456,789.123\n[LoadMapsInMultiMap] Loading /private/map_id.db\n",
        |row| rows.push(row),
    );
    parser.finish(|row| rows.push(row));
    assert_eq!(parser.stats().recognized, 2);
    assert_eq!(parser.stats().unparsed, 6);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].loaded.as_ref().unwrap().kf, 12);
    assert_eq!(rows[0].fov_last, Some(65.0));
    assert_eq!(rows[0].map.as_deref(), Some("MAP-A"));
}

#[test]
fn oversized_invalid_utf8_and_private_partial_lines_recover_without_leaks() {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date(), 0, &mut aliases);
    let mut rows = Vec::new();
    parser.push(b"private-map-id /private/folder position=123.456", |_| {});
    assert!(!format!("{parser:?}").contains("private"));
    parser.push(&vec![b'x'; MAX_LINE_BYTES + 1], |_| {});
    parser.push(b"\n\xff\xfe\n", |_| {});
    parser.push(save("private-map-id").as_bytes(), |row| rows.push(row));
    parser.finish(|row| rows.push(row));
    assert_eq!(parser.stats().unparsed, 2);
    assert_eq!(parser.stats().recognized, 1);
    assert_eq!(rows.len(), 1);
    let rendered = format!("{parser:?} {rows:?}");
    for private in ["private-map-id", "/private/folder", "123.456"] {
        assert!(!rendered.contains(private));
    }
}

#[test]
fn year_rule_accepts_previous_leap_year_and_rejects_invalid_calendar() {
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(Date::new(2025, 1, 3).unwrap(), 0, &mut aliases);
    let mut rows = Vec::new();
    parser.push(
        load("private-map", "1", "02-29 20:00:00.456").as_bytes(),
        |row| rows.push(row),
    );
    parser.finish(|row| rows.push(row));
    assert_eq!(
        rows[0].map_created.as_deref(),
        Some("2024-02-29 20:00:00.456")
    );
    assert_eq!(parser.stats().unparsed, 0);
}

#[test]
fn unreadable_timestamps_only_null_the_affected_fields() {
    let text = concat!(
        "[LoadMapsInMultiMap] map id:private-one, kf:12, mp:34, t:not-a-time, last_t:01-02 21:30:00.123\n",
        "[LoadMapsInMultiMap] map id:private-two, kf:56, mp:78, t:12-30 20:00:00.456, last_t:not-a-time\n",
        "[SaveMapsInMultiMap] id:private-two, kf:90, mp:123, t:12-30 20:00:00.456, last_t:02-29 20:00:00.456, order:7\n",
        "[SaveMapsInMultiMap] id:private-three, kf:4, mp:5, t:12-30 24:00:00.456, last_t:, order:8\n",
    );
    let mut aliases = MapAliases::new();
    let mut parser = SlamParser::new(date(), 0, &mut aliases);
    let mut rows = Vec::new();
    parser.push(text.as_bytes(), |row| rows.push(row));
    parser.finish(|row| rows.push(row));
    assert_eq!(parser.stats().recognized, 4);
    assert_eq!(parser.stats().unparsed, 0);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.session == 0));
    assert_eq!(rows[0].map_created, None);
    let loaded = rows[0].loaded.as_ref().unwrap();
    assert_eq!((loaded.kf, loaded.mp), (12, 34));
    assert_eq!(loaded.at.as_deref(), Some("2027-01-02 21:30:00.123"));
    assert_eq!(
        rows[1].map_created.as_deref(),
        Some("2026-12-30 20:00:00.456")
    );
    assert_eq!(rows[1].loaded.as_ref().unwrap().at, None);
    let saved = rows[1].saved.as_ref().unwrap();
    assert_eq!((saved.kf, saved.mp, saved.order), (90, 123, 7));
    assert_eq!(saved.at, None);
    assert_eq!(rows[2].map_created, None);
    assert_eq!(rows[2].saved.as_ref().unwrap().order, 8);
}

#[test]
fn starts_without_end_marker_partition_sessions_by_the_three_documented_rules() {
    let first = load("private-one", "1", "12-30 20:00:00.456");
    let second = load("private-two", "2", "12-30 20:00:00.456");
    let prepare = "[PrepareLoadMap] Has received host map UUID.\n";
    for text in [
        format!("{first}{prepare}{second}"),
        format!("{}{prepare}{second}", save("private-one")),
        format!("{}{second}", save("private-one")),
        format!("{first}{first}"),
    ] {
        let rows = parse(text.as_bytes(), 3);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session, 0);
        assert_eq!(rows[1].session, 1);
    }
    let rows = parse(format!("{first}{prepare}{second}").as_bytes(), 1);
    assert_eq!(rows[0].role, None);
    assert_eq!(rows[0].saved, None);
    assert_eq!(rows[1].role, Some(MapRole::Client));

    // A repeated load must also be found after another map was referenced.
    let rows = parse(format!("{first}{second}{first}").as_bytes(), 7);
    assert_eq!(
        rows.iter().map(|row| row.session).collect::<Vec<_>>(),
        [0, 0, 1]
    );
}

#[test]
fn one_record_per_id_and_t_reuses_alias_and_last_save_values() {
    let text = format!(
        "[PrepareLoadMap] Has received host map UUID.\n{}{}{}{}",
        load("private-one", "1", "12-29 20:00:00.456"),
        load("private-one", "2", "12-30 20:00:00.456"),
        save("private-one"),
        save("private-one")
            .replace("kf:240, mp:6000", "kf:241, mp:6001")
            .replace("order:2", "order:3"),
    );
    let rows = parse(text.as_bytes(), 1);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.session == 0));
    assert!(rows.iter().all(|row| row.map.as_deref() == Some("MAP-A")));
    assert!(rows.iter().all(|row| row.role == Some(MapRole::Client)));
    assert_eq!(
        rows[0].map_created.as_deref(),
        Some("2026-12-29 20:00:00.456")
    );
    assert_eq!(rows[0].saved, None);
    assert_eq!(
        rows[1].map_created.as_deref(),
        Some("2026-12-30 20:00:00.456")
    );
    let saved = rows[1].saved.as_ref().unwrap();
    assert_eq!((saved.kf, saved.mp, saved.order), (241, 6001, 3));
}

#[test]
fn map_info_follows_last_reference_including_a_return_to_an_earlier_map() {
    let text = format!(
        "[MapInfo]: FOV: 11 % isNew: 0 matched: 00000000000001\n{}\
         [MapInfo]: FOV: 20 % isNew: 0 matched: 00000000000010\n{}\
         [MapInfo]: FOV: 30 % isNew: 0 matched: 00000000000011\n{}\
         [MapInfo]: FOV: 40 % isNew: 0 matched: 00000000000100\n",
        load("private-one", "1", "12-30 20:00:00.456"),
        load("private-two", "2", "12-30 20:00:00.456"),
        save("private-one"),
    );
    let rows = parse(text.as_bytes(), 2);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].fov_first, rows[0].fov_last),
        (Some(11.0), Some(40.0))
    );
    assert_eq!(rows[0].matched_first.as_deref(), Some("00000000000001"));
    assert_eq!(rows[0].matched_last.as_deref(), Some("00000000000100"));
    assert_eq!(
        (rows[1].fov_first, rows[1].fov_last),
        (Some(30.0), Some(30.0))
    );
    assert_eq!(rows[1].matched_first.as_deref(), Some("00000000000011"));
    assert_eq!(rows[1].matched_last.as_deref(), Some("00000000000011"));
}

#[test]
fn prepare_before_any_map_shares_role_and_unknown_only_input_emits_nothing() {
    let text = format!(
        "[MapInfo]: FOV: 65 % isNew: 0 matched: 10101010101010\n\
         [PrepareLoadMap] Has received host map UUID.\n{}{}",
        load("private-one", "1", "12-30 20:00:00.456"),
        load("private-two", "2", "12-30 20:00:00.456"),
    );
    let rows = parse(text.as_bytes(), 3);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.session == 0));
    assert!(rows.iter().all(|row| row.role == Some(MapRole::Client)));
    assert_eq!(rows[0].fov_first, Some(65.0));
    assert_eq!(rows[1].fov_first, None);
    assert!(parse(b"unknown /private/file coordinates=1,2,3\n", 1).is_empty());
}
