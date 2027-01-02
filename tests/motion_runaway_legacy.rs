//! Captured from the unmodified 3b998d9 binary, built before LE-22 edits.
//! Axis-aligned position errors avoid host libm hypot differences in JSON.

use std::ffi::OsString;
use std::path::Path;

use openut::motion_eval::run_with_diagnostics;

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
fn absent_runaways_flag_preserves_old_text_and_json_bytes_in_both_modes() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/motion-eval-legacy/portable-input.jsonl");
    let cases: &[(&[&str], &[u8])] = &[
        (
            &[],
            include_bytes!("fixtures/motion-eval-legacy/plain-text.expected"),
        ),
        (
            &["--json"],
            include_bytes!("fixtures/motion-eval-legacy/plain-json.expected"),
        ),
        (
            &["--variant", "base=joint", "--variant", BEFORE_LE28],
            include_bytes!("fixtures/motion-eval-legacy/comparison-text.expected"),
        ),
        (
            &[
                "--variant",
                "base=joint",
                "--variant",
                BEFORE_LE28,
                "--json",
            ],
            include_bytes!("fixtures/motion-eval-legacy/comparison-json.expected"),
        ),
    ];
    for (extra, expected) in cases {
        let args = std::iter::once(path.as_os_str().to_owned())
            .chain(extra.iter().map(OsString::from))
            .chain(legacy_learning_args().map(OsString::from));
        let (mut output, mut diagnostic) = (Vec::new(), Vec::new());
        run_with_diagnostics(args, &mut output, &mut diagnostic).unwrap();
        let output = String::from_utf8(output).unwrap();
        let added = usize::from(extra.contains(&"--variant") && !extra.contains(&"--json"));
        assert_eq!(output.matches(SWAP_COLUMNS).count(), added, "{extra:?}");
        let output = without_named_values(
            output.replace(SWAP_COLUMNS, ""),
            extra.contains(&"--variant"),
        );
        let output = without_learning_rule_echoes(
            output,
            extra.contains(&"--variant"),
            extra.contains(&"--json"),
        );
        let output = with_former_counts(output, extra.contains(&"--variant"));
        assert_eq!(
            output.as_bytes(),
            *expected,
            "old bytes changed for {extra:?}"
        );
        assert!(diagnostic.is_empty());
    }
}
