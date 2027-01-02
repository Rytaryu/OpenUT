//! Frozen e49f CLI output retains every original byte outside intervals.

use std::path::Path;
use std::process::Command;

#[path = "support/motion_legacy.rs"]
mod motion_legacy;
use motion_legacy::{legacy_learning_args, without_learning_rule_echoes};

/// LE-24 appends these two columns to the text of a comparison. This short
/// recording has no interval rows, so only the heading carries them.
const SWAP_COLUMNS: &str = " 行き来2回以上の区間% 行き来の最大回数";

/// The values which restore the runaway stop as it was before LE-28 (#1173).
const BEFORE_LE28: &str = "guard=joint,runaway=true,runaway_rule=3,runaway_return=0,runaway_back_s=0,runaway_resid_move_m=0";

/// Both forms echo the settings of a variant twice. Nothing else may show
/// that the values above were named.
fn without_named_values(mut output: String, compared: bool) -> String {
    for value in [
        r#""runaway_back_s": "0""#,
        r#""runaway_resid_move_m": "0""#,
        r#""runaway_return": "0""#,
        r#""runaway_rule": "3""#,
    ] {
        assert_eq!(output.matches(value).count(), 2 * usize::from(compared));
        // One line of text, or the two indentations in JSON.
        for separator in [", ", ",\n        ", ",\n              "] {
            output = output.replace(&format!("{separator}{value}"), "");
        }
        assert!(!output.contains(value));
    }
    output
}

/// The stop of `guard` has no model and holds 93 tracked poses. They used to be
/// counted as unexplained differences (#1228). Nothing else may change.
fn with_former_counts(mut output: String, compared: bool) -> String {
    let mut moved = 0;
    // One line of text, or the two indentations in JSON.
    for (stopped, other) in [
        ("走り出し=", " その他="),
        (
            "\"differences_runaway\": ",
            ",\n                  \"differences_other\": ",
        ),
        (
            "\"differences_runaway\": ",
            ",\n                \"differences_other\": ",
        ),
    ] {
        let counted = format!("{stopped}93{other}0");
        moved += output.matches(&counted).count();
        output = output.replace(&counted, &format!("{stopped}0{other}93"));
    }
    assert_eq!(moved, 2 * usize::from(compared));
    output
}

#[test]
fn part_turn_change_preserves_old_cli_text_and_json_bytes_in_both_modes() {
    // Captured using the unmodified e49f202a engine and binary before LE-23.
    // Axis-aligned, nonzero errors avoid host-libm-dependent rounding. Git
    // attributes preserve the expected bytes on autocrlf Windows checkouts.
    let input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/motion-turn-legacy/legacy-input.jsonl");
    let cases: [(&str, &[&str], &[u8], usize); 4] = [
        (
            "plain-text",
            &[],
            include_bytes!("fixtures/motion-turn-legacy/plain-text.expected"),
            10_720,
        ),
        (
            "plain-json",
            &["--json"],
            include_bytes!("fixtures/motion-turn-legacy/plain-json.expected"),
            33_190,
        ),
        (
            "comparison-text",
            &["--variant", "base=joint", "--variant", BEFORE_LE28],
            include_bytes!("fixtures/motion-turn-legacy/comparison-text.expected"),
            5_056,
        ),
        (
            "comparison-json",
            &[
                "--variant",
                "base=joint",
                "--variant",
                BEFORE_LE28,
                "--json",
            ],
            include_bytes!("fixtures/motion-turn-legacy/comparison-json.expected"),
            12_433,
        ),
    ];
    for (name, args, expected, size) in cases {
        assert_eq!(expected.len(), size, "{name}: unmodified captured bytes");
        let result = Command::new(env!("CARGO_BIN_EXE_openut"))
            .args(["motion", "eval"])
            .arg(&input)
            .args(args)
            .args(legacy_learning_args())
            .output()
            .unwrap();
        assert!(result.status.success(), "{name}");
        assert!(result.stderr.is_empty(), "{name}");
        let output = String::from_utf8(result.stdout).unwrap();
        let added = usize::from(name == "comparison-text");
        assert_eq!(output.matches(SWAP_COLUMNS).count(), added, "{name}");
        let output = without_named_values(
            output.replace(SWAP_COLUMNS, ""),
            name.starts_with("comparison"),
        );
        let output = without_learning_rule_echoes(
            output,
            name.starts_with("comparison"),
            name.ends_with("json"),
        );
        let output = with_former_counts(output, name.starts_with("comparison"));
        assert_eq!(output.as_bytes(), expected, "{name}");
    }
}
