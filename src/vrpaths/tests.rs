use super::*;

// A small synthetic decoder for portable parser/routing tests, not a code-page
// implementation. The Windows tests below exercise the actual CP932 API.
fn fixture_legacy(bytes: &[u8]) -> Option<(char, usize)> {
    match bytes.get(..2)? {
        [0x83, 0x5c] => Some(('ソ', 2)),
        [0x83, 0x74] => Some(('フ', 2)),
        [0x83, 0x67] => Some(('ト', 2)),
        _ => None,
    }
}

#[test]
fn utf8_is_authoritative_with_or_without_bom_and_any_unicode_paths() {
    let value = serde_json::json!({
        "runtime": ["C:/SteamVR"],
        "config": ["C:/利用者/設定"],
        "external_drivers": ["C:/日本語/openut", "D:/équipe/中文/🦀/driver"],
    });
    for bom in [false, true] {
        let mut bytes = if bom { vec![0xef, 0xbb, 0xbf] } else { vec![] };
        bytes.extend(value.to_string().as_bytes());
        assert_eq!(
            parse_with(&bytes, |_| panic!(
                "valid UTF-8 must not use legacy decoding"
            )),
            Ok(value.clone())
        );
    }
}

#[test]
fn separate_utf8_and_legacy_strings_retain_paths_and_dbcs_backslash_bytes() {
    let bytes = [
        br#"{"runtime":["C:/"#.as_slice(),
        "日本語".as_bytes(),
        br#""],"external_drivers":["D:/"#,
        &[0x83, 0x5c, 0x83, 0x74, 0x83, 0x67],
        br#"/openut"],"other":7}"#,
    ]
    .concat();
    let value = parse_with(&bytes, fixture_legacy).unwrap();
    assert_eq!(value["runtime"][0], "C:/日本語");
    assert_eq!(value["external_drivers"][0], "D:/ソフト/openut");
    assert_eq!(value["other"], 7);
    assert!(std::str::from_utf8(&bytes).is_err());
}

#[test]
fn ambiguous_strings_and_undecodable_or_malformed_input_fail_closed() {
    for bytes in [
        [
            br#"{"x":""#.as_slice(),
            "日本語".as_bytes(),
            &[0x83, 0x5c],
            br#""}"#,
        ]
        .concat(),
        [
            br#"{"x":""#.as_slice(),
            &[0x83, 0x5c],
            "日本語".as_bytes(),
            br#""}"#,
        ]
        .concat(),
        [br#"{"x":""#.as_slice(), &[0x83], br#""}"#].concat(),
        [br#"{"x":""#.as_slice(), &[0xff], br#""}"#].concat(),
        [r#"{"x":"ソフト","bad":""#.as_bytes(), &[0x83], br#""}"#].concat(),
        [b"{".as_slice(), &[0x83, 0x5c], b":7}"].concat(),
    ] {
        assert!(parse_with(&bytes, fixture_legacy).is_err());
    }
    for bytes in [
        b"not json".as_slice(),
        br#"{"x":"unterminated"#,
        br#"{"x":"\q"}"#,
    ] {
        assert_eq!(parse_with(bytes, fixture_legacy), Err(ReadError::Json));
    }
}

#[test]
fn legacy_strings_keep_escaped_quotes_backslashes_and_unicode_escapes() {
    let bytes = [
        br#"{"path":"C:/"#.as_slice(),
        &[0x83, 0x5c, 0x83, 0x74, 0x83, 0x67],
        br#"/a\"b\\c/\u65e5\u672c"}"#,
    ]
    .concat();
    assert_eq!(
        parse_with(&bytes, fixture_legacy).unwrap()["path"],
        "C:/ソフト/a\"b\\c/日本"
    );
    let malformed = [br#"{"path":""#.as_slice(), &[0x83, 0x5c]].concat();
    assert_eq!(parse_with(&malformed, fixture_legacy), Err(ReadError::Json));
}

#[cfg(windows)]
#[test]
fn native_code_pages_decode_losslessly_and_are_not_fixed_to_japanese() {
    for (code_page, text) in [
        (932, "利用者/設定/東京/茨城/管理/音声/日本語ソフト"),
        (1252, "équipe"),
    ] {
        let value = serde_json::json!({"external_drivers": [format!("C:/{text}/openut")]});
        let bytes = fixture_bytes(&value.to_string(), code_page);
        assert!(std::str::from_utf8(&bytes).is_err());
        with_code_page(code_page, || assert_eq!(parse(&bytes), Ok(value)));
    }
    assert_eq!(
        native_windows::first_char(&[0x83, 0x5c], 932),
        Some(('ソ', 2))
    );
    assert_eq!(native_windows::first_char(&[0x83], 932), None);
    assert_eq!(native_windows::first_char(&[0xff], 65001), None);
    assert_eq!(native_windows::first_char(&[0x83, 0x5c], u32::MAX), None);
    assert!(native_windows::encode("🦀", 932).is_none());
    assert!(native_windows::encode("日本語", 1252).is_none());
    with_code_page(65001, || {
        let value = serde_json::json!({"path":"C:/日本語/🦀"});
        assert_eq!(parse(value.to_string().as_bytes()), Ok(value));
        assert_eq!(parse(&[b'"', 0x83, b'"']), Err(ReadError::Encoding));
    });
}

#[cfg(windows)]
#[test]
fn native_cp932_mixed_strings_and_ambiguous_path_use_the_same_rules() {
    let bytes = [
        br#"{"runtime":["C:/"#.as_slice(),
        "中文🦀".as_bytes(),
        br#""],"external_drivers":["D:/"#,
        &[0x83, 0x5c, 0x83, 0x74, 0x83, 0x67],
        br#"/openut"]}"#,
    ]
    .concat();
    with_code_page(932, || {
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed["runtime"][0], "C:/中文🦀");
        assert_eq!(parsed["external_drivers"][0], "D:/ソフト/openut");
        let ambiguous = [
            br#"{"external_drivers":["C:/"#.as_slice(),
            "日本語".as_bytes(),
            &[0x83, 0x5c],
            br#"/openut"]}"#,
        ]
        .concat();
        assert_eq!(parse(&ambiguous), Err(ReadError::Encoding));
        // These CP932 bytes also admit a different mixed UTF-8/CP932 reading.
        // No untagged decoder can prove which path was intended.
        let ambiguous_legacy = fixture_bytes(r#"{"path":"縺あ"}"#, 932);
        assert_eq!(parse(&ambiguous_legacy), Err(ReadError::Encoding));
    });
}
