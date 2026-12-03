use openut_bundle::{Date, TimeBase, TimeConfig, TimeError, TimeParser, Timestamp};

fn parser(year: i32, month: u8, day: u8, offset: i16) -> TimeParser {
    TimeParser::new(TimeConfig {
        date: Date::new(year, month, day).unwrap(),
        utc_offset_minutes: offset,
    })
}

fn timestamp(micros: i64, base: TimeBase) -> Result<Timestamp, TimeError> {
    Ok(Timestamp { micros, base })
}

#[test]
fn dates_validate_the_gregorian_calendar_and_have_a_stable_display() {
    for (year, month, day) in [(2024, 2, 29), (2000, 2, 29), (0, 2, 29), (2026, 12, 31)] {
        assert!(Date::new(year, month, day).is_some());
    }
    for (year, month, day) in [
        (2027, 2, 29),
        (1900, 2, 29),
        (2026, 4, 31),
        (2026, 0, 1),
        (2026, 13, 1),
        (2026, 1, 0),
    ] {
        assert!(Date::new(year, month, day).is_none());
    }
    assert_eq!(Date::default().to_string(), "1970-01-01");
    assert_eq!(Date::new(2026, 1, 2).unwrap().to_string(), "2026-01-02");
    assert_eq!(Date::new(-1, 1, 2).unwrap().to_string(), "-0001-01-02");
    assert_eq!(TimeConfig::default().utc_offset_minutes, 0);
}

#[test]
fn all_documented_shapes_convert_to_exact_microseconds() {
    for (text, micros, base) in [
        (
            "1796259649734000",
            1_796_259_649_734_000,
            TimeBase::Absolute,
        ),
        ("1796259649734", 1_796_259_649_734_000, TimeBase::Absolute),
        ("1796259649.734", 1_796_259_649_734_000, TimeBase::Absolute),
        (
            "2026-12-03 01:00:49.734",
            1_796_259_649_734_000,
            TimeBase::Absolute,
        ),
        (
            "12-03 01:00:49.734",
            1_796_259_649_734_000,
            TimeBase::Absolute,
        ),
        ("12.3456789", 12_345_678, TimeBase::Relative),
    ] {
        assert_eq!(
            parser(2026, 12, 3, 0).parse(text),
            timestamp(micros, base),
            "{text}"
        );
    }
}

#[test]
fn numeric_buckets_are_exact_at_each_boundary_and_stay_locked() {
    for (below, boundary, expected_below) in [
        ("999999999.9999999", "1000000000", 999_999_999_999_999),
        (
            "999999999999.9999",
            "1000000000000",
            999_999_999_999_999_900,
        ),
        (
            "999999999999999.999",
            "1000000000000000",
            999_999_999_999_999_999,
        ),
    ] {
        let mut below_parser = TimeParser::new(TimeConfig::default());
        assert_eq!(below_parser.parse(below).unwrap().micros, expected_below);
        assert_eq!(below_parser.parse(boundary), Err(TimeError::InvalidValue));
        let mut boundary_parser = TimeParser::new(TimeConfig::default());
        assert_eq!(
            boundary_parser.parse(boundary),
            timestamp(1_000_000_000_000_000, TimeBase::Absolute)
        );
        assert_eq!(boundary_parser.parse(below), Err(TimeError::InvalidValue));
    }
    let mut seconds = parser(1970, 1, 1, 540);
    assert_eq!(
        seconds.parse("1.796259649734e9"),
        timestamp(1_796_259_649_734_000, TimeBase::Absolute)
    );
    assert_eq!(
        seconds.parse("1796259649.734"),
        timestamp(1_796_259_649_734_000, TimeBase::Absolute)
    );
    assert_eq!(seconds.parse("1796259649734"), Err(TimeError::InvalidValue));
    assert_eq!(
        seconds.parse("1796259650"),
        timestamp(1_796_259_650_000_000, TimeBase::Absolute)
    );
}

#[test]
fn a_changed_format_is_an_unparsed_value_rather_than_a_new_format() {
    let shapes = [
        "1796259649734000",
        "1796259649734",
        "1796259649.734",
        "12.25",
        "2026-12-03 01:00:49.734",
        "12-03 01:00:49.734",
    ];
    for (first_index, first) in shapes.iter().enumerate() {
        for (next_index, next) in shapes.iter().enumerate() {
            if first_index != next_index {
                let mut parser = parser(2026, 12, 3, 0);
                assert!(parser.parse(first).is_ok());
                assert_eq!(
                    parser.parse(next),
                    Err(TimeError::InvalidValue),
                    "{first} then {next}"
                );
                assert!(
                    parser.parse(first).is_ok(),
                    "a bad row must not replace the selected format"
                );
            }
        }
    }
    let mut full = parser(1970, 1, 1, 0);
    assert_eq!(
        full.parse("1970-01-01 00:00:00"),
        timestamp(0, TimeBase::Absolute)
    );
    assert_eq!(
        full.parse("1970-01-01 00:00:00.001"),
        timestamp(1_000, TimeBase::Absolute)
    );
    assert_eq!(full.parse("unrecognized"), Err(TimeError::InvalidValue));
    assert_eq!(
        TimeParser::new(TimeConfig::default()).parse("unrecognized"),
        Err(TimeError::UnknownFormat)
    );
}

#[test]
fn local_strings_subtract_the_offset_but_numeric_and_relative_values_do_not() {
    assert_eq!(
        parser(1970, 1, 1, 540).parse("1970-01-01 09:00:00"),
        timestamp(0, TimeBase::Absolute)
    );
    assert_eq!(
        parser(1970, 1, 1, -90).parse("1969-12-31 22:30:00.000"),
        timestamp(0, TimeBase::Absolute)
    );
    assert_eq!(
        parser(2026, 12, 3, 540).parse("12-03 01:00:49.734"),
        timestamp(1_796_227_249_734_000, TimeBase::Absolute)
    );
    assert_eq!(
        parser(2026, 12, 3, 540).parse("1796259649.734"),
        timestamp(1_796_259_649_734_000, TimeBase::Absolute)
    );
    assert_eq!(
        parser(2026, 12, 3, 540).parse("12.25"),
        timestamp(12_250_000, TimeBase::Relative)
    );
    assert_eq!(
        parser(2026, 12, 3, -90).parse("-1.25"),
        timestamp(-1_250_000, TimeBase::Relative)
    );
    assert_eq!(
        parser(2026, 12, 3, 540).parse("-1796259649.734"),
        timestamp(-1_796_259_649_734_000, TimeBase::Absolute)
    );
}

#[test]
fn yearless_dates_use_the_extraction_date_and_reject_an_inferred_nonleap_day() {
    for date in [
        Date::new(2027, 1, 2).unwrap(),
        Date::new(2026, 12, 31).unwrap(),
    ] {
        let mut parser = TimeParser::new(TimeConfig {
            date,
            utc_offset_minutes: 0,
        });
        assert_eq!(
            parser.parse("12-31 23:59:59.960"),
            timestamp(1_798_761_599_960_000, TimeBase::Absolute)
        );
    }
    assert_eq!(
        parser(2024, 3, 1, 0).parse("02-29 00:00:00.000"),
        timestamp(1_709_164_800_000_000, TimeBase::Absolute)
    );
    let mut nonleap = parser(2027, 3, 1, 0);
    assert_eq!(
        nonleap.parse("02-29 00:00:00.000"),
        Err(TimeError::InvalidValue)
    );
    assert_eq!(
        nonleap.parse("1"),
        Err(TimeError::InvalidValue),
        "invalid civil values still lock the shape"
    );
    assert!(nonleap.parse("03-01 00:00:00.000").is_ok());
    assert_eq!(
        parser(2028, 1, 2, 0).parse("02-29 00:00:00.000"),
        Err(TimeError::InvalidValue)
    );
}

#[test]
fn invalid_dates_clocks_and_fraction_shapes_never_become_valid_timestamps() {
    for text in [
        "1900-02-29 00:00:00.000",
        "2026-04-31 00:00:00.000",
        "2026-00-01 00:00:00.000",
        "2026-01-00 00:00:00.000",
        "2026-01-01 24:00:00.000",
        "2026-01-01 00:60:00.000",
        "2026-01-01 00:00:60.000",
        "2026-01-01 00:00:00.1",
        "2026-01-01 00:00:00.1234",
        "2026-01-01 00:00:00.000Z",
        "12-03 01:00:49",
        "12-03 01:00:49.73",
        "12-03 01:00:49.7340",
    ] {
        assert_eq!(
            parser(2026, 12, 3, 0).parse(text),
            Err(TimeError::InvalidValue),
            "{text}"
        );
    }
    assert_eq!(
        parser(2000, 3, 1, 0).parse("2000-02-29 00:00:00"),
        timestamp(951_782_400_000_000, TimeBase::Absolute)
    );
    for date in [
        Date {
            year: 2026,
            month: 0,
            day: 1,
        },
        Date {
            year: i32::MIN,
            month: 1,
            day: 1,
        },
        Date {
            year: i32::MAX,
            month: 12,
            day: 31,
        },
    ] {
        assert_eq!(
            TimeParser::new(TimeConfig {
                date,
                utc_offset_minutes: 0
            })
            .parse("12-31 00:00:00.000"),
            Err(TimeError::InvalidValue)
        );
    }
}

#[test]
fn finite_decimal_conversion_is_checked_and_truncates_only_submicrosecond_precision() {
    for (text, expected) in [
        ("9223372036854775807", i64::MAX),
        ("-9223372036854775808", i64::MIN),
        ("9.223372036854775807e18", i64::MAX),
        ("+00012.3456789", 12_345_678),
        ("0.0000009", 0),
        ("-0.0000019", -1),
        (".5", 500_000),
        ("0e999999999999999999999999999999999999999999999", 0),
        ("1e-999999999999999999999999999999999999999999999", 0),
    ] {
        assert_eq!(
            TimeParser::new(TimeConfig::default())
                .parse(text)
                .unwrap()
                .micros,
            expected,
            "{text}"
        );
    }
    for text in [
        "NaN",
        "inf",
        "-Infinity",
        "9223372036854775808",
        "-9223372036854775809",
        "1e99999999999999999999999999999999999999999999",
    ] {
        assert_eq!(
            TimeParser::new(TimeConfig::default()).parse(text),
            Err(TimeError::InvalidValue)
        );
    }
    let huge = "9".repeat(10_000);
    assert_eq!(
        TimeParser::new(TimeConfig::default()).parse(&huge),
        Err(TimeError::InvalidValue)
    );
    let mut parser = TimeParser::new(TimeConfig::default());
    assert_eq!(parser.parse("NaN"), Err(TimeError::InvalidValue));
    assert_eq!(
        parser.parse("1796259649734000"),
        timestamp(1_796_259_649_734_000, TimeBase::Absolute)
    );
    assert_eq!(
        TimeParser::new(TimeConfig::default()).parse("🦀"),
        Err(TimeError::UnknownFormat)
    );
}
