//! Frozen e49f CLI output retains every original byte outside intervals.

use std::path::Path;
use std::process::Command;

/// LE-24 appends these two columns to the text of a comparison. This short
/// recording has no interval rows, so only the heading carries them.
const SWAP_COLUMNS: &str = " 行き来2回以上の区間% 行き来の最大回数";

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
            &[
                "--variant",
                "base=joint",
                "--variant",
                "guard=joint,runaway=true",
            ],
            include_bytes!("fixtures/motion-turn-legacy/comparison-text.expected"),
            5_056,
        ),
        (
            "comparison-json",
            &[
                "--variant",
                "base=joint",
                "--variant",
                "guard=joint,runaway=true",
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
            .output()
            .unwrap();
        assert!(result.status.success(), "{name}");
        assert!(result.stderr.is_empty(), "{name}");
        let output = String::from_utf8(result.stdout).unwrap();
        let added = usize::from(name == "comparison-text");
        assert_eq!(output.matches(SWAP_COLUMNS).count(), added, "{name}");
        let output = output.replace(SWAP_COLUMNS, "");
        assert_eq!(output.as_bytes(), expected, "{name}");
    }
}
