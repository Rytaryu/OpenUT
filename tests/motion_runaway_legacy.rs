//! Captured from the unmodified 3b998d9 binary, built before LE-22 edits.
//! Axis-aligned position errors avoid host libm hypot differences in JSON.

use std::ffi::OsString;
use std::path::Path;

use openut::motion_eval::run_with_diagnostics;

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
            &[
                "--variant",
                "base=joint",
                "--variant",
                "guard=joint,runaway=true",
            ],
            include_bytes!("fixtures/motion-eval-legacy/comparison-text.expected"),
        ),
        (
            &[
                "--variant",
                "base=joint",
                "--variant",
                "guard=joint,runaway=true",
                "--json",
            ],
            include_bytes!("fixtures/motion-eval-legacy/comparison-json.expected"),
        ),
    ];
    for (extra, expected) in cases {
        let args =
            std::iter::once(path.as_os_str().to_owned()).chain(extra.iter().map(OsString::from));
        let (mut output, mut diagnostic) = (Vec::new(), Vec::new());
        run_with_diagnostics(args, &mut output, &mut diagnostic).unwrap();
        assert_eq!(output, *expected, "old bytes changed for {extra:?}");
        assert!(diagnostic.is_empty());
    }
}
