//! Strict pre-LE-27 output compatibility on the original synthetic corpus.
//! Plain JSON uses retained old processing on this runner; the other 25 modes
//! retain immutable executable captures. All 26 run with four job settings.
//!
//! Every input is synthetic. Gzip keeps both recordings and captured output
//! unchanged when Git checks out the tests on Windows.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::motion_eval::{parse_args, report, run_with_diagnostics};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

const SOURCE: &str = "5485bc64adaadcfb7aac48f843be64f30b36dac8";
const BINARY: &str = "f1625eed5ce18ffbe97adcba3c5b58ae6d594ad268574bc2e05f7306d2185843";

#[derive(Deserialize)]
struct Manifest {
    source_commit: String,
    captured_binary_sha256: String,
    inputs: Vec<Input>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Input {
    path: String,
    bytes: usize,
    sha256: String,
    gzip_sha256: String,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    args: Vec<String>,
    stdout: String,
    stderr: String,
    stdout_bytes: usize,
    stdout_sha256: String,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/motion-pass")
}

fn manifest() -> Manifest {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/motion-pass/manifest.json"
    ))
    .unwrap()
}

fn unpack(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    GzDecoder::new(fs::File::open(path).unwrap())
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn mismatch_context(expected: &[u8], actual: &[u8]) -> String {
    let offset = expected
        .iter()
        .zip(actual)
        .position(|(left, right)| left != right)
        .unwrap_or(expected.len().min(actual.len()));
    let context = |bytes: &[u8]| {
        let start = offset.saturating_sub(64);
        let end = offset.saturating_add(64).min(bytes.len());
        bytes[start..end].escape_ascii().to_string()
    };
    format!(
        "first differing byte {offset}; expected length {}; actual length {}; expected context {:?}; actual context {:?}",
        expected.len(),
        actual.len(),
        context(expected),
        context(actual)
    )
}

fn arguments(case: &Case, root: &Path, jobs: Option<&str>) -> Vec<OsString> {
    let mut args: Vec<_> = case
        .args
        .iter()
        .map(|arg| match arg.as_str() {
            "@NIGHT1" => root.join("night1.jsonl.gz").into_os_string(),
            "@NIGHT2" => root.join("night2").into_os_string(),
            other => OsString::from(other),
        })
        .collect();
    if let Some(jobs) = jobs {
        args.extend([OsString::from("--jobs"), OsString::from(jobs)]);
    }
    args
}

fn check_privacy(output: &[u8], root: &Path) {
    let text = std::str::from_utf8(output).unwrap();
    assert!(
        !text.contains(root.to_string_lossy().as_ref()),
        "an input path leaked into the report"
    );
    for private in [
        "synthetic-pass-",
        "synthetic LE-27",
        "\"p\":",
        "\"q\":",
        "\"position\":",
        "\"rotation\":",
        "\"translation\":",
        "\"axis_map\":",
        "\"body_origin\":",
        "\"origin_offset\":",
        "\"session\":",
        "\"serial\":",
    ] {
        assert!(
            !text.contains(private),
            "source identifiers or coordinates leaked into the report"
        );
    }
}

fn old_plain_json(case: &Case, root: &Path) -> &'static [u8] {
    static OUTPUT: OnceLock<Vec<u8>> = OnceLock::new();
    OUTPUT.get_or_init(|| {
        assert_eq!(case.name, "plain-json");
        let options = parse_args(arguments(case, root, None).into_iter())
            .unwrap()
            .unwrap();
        assert!(options.variants.is_empty() && options.json && !options.comparison());
        let report = super::legacy_plain::evaluate(&options).unwrap();
        assert_eq!(report.skipped.unjoined_segments, 0);
        let mut output = Vec::new();
        report::write_json(&report, &mut output).unwrap();
        check_privacy(&output, root);
        output
    })
}

fn captured_pre_optimization_bytes(jobs: Option<&str>) {
    let root = root();
    let manifest = manifest();
    assert_eq!(manifest.source_commit, SOURCE);
    assert_eq!(manifest.captured_binary_sha256, BINARY);
    assert_eq!(manifest.cases.len(), 26);
    let mut mismatches = Vec::new();
    for case in &manifest.cases {
        let expected = unpack(&root.join(&case.stdout));
        let expected_diagnostics = unpack(&root.join(&case.stderr));
        assert_eq!(expected.len(), case.stdout_bytes, "{}", case.name);
        assert_eq!(digest(&expected), case.stdout_sha256, "{}", case.name);
        assert!(expected_diagnostics.is_empty(), "{}", case.name);
        // Preserve every immutable capture's provenance even when this mode's
        // strict expected bytes come from the original processing on this host.
        check_privacy(&expected, &root);
        let expected = if case.name == "plain-json" {
            old_plain_json(case, &root)
        } else {
            expected.as_slice()
        };
        let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
        let result = run_with_diagnostics(
            arguments(case, &root, jobs).into_iter(),
            &mut output,
            &mut diagnostics,
        );
        assert!(result.is_ok(), "{} with jobs {jobs:?}", case.name);
        check_privacy(&output, &root);
        check_privacy(expected, &root);
        // Keep the byte comparison strict; show only bounded, escaped context
        // after both reports pass the privacy guard.
        if output.as_slice() != expected {
            eprintln!(
                "captured output changed for {} with jobs {jobs:?}: {}",
                case.name,
                mismatch_context(expected, &output)
            );
            mismatches.push((&case.name, "stdout"));
        }
        if diagnostics != expected_diagnostics {
            mismatches.push((&case.name, "diagnostics"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "captured outputs changed with jobs {jobs:?}: {mismatches:?}"
    );
}

#[test]
fn plain_json_matches_same_platform_pre_optimization_processing() {
    let root = root();
    let manifest = manifest();
    assert_eq!(manifest.source_commit, SOURCE);
    assert_eq!(manifest.captured_binary_sha256, BINARY);
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "plain-json")
        .unwrap();
    let captured = unpack(&root.join(&case.stdout));
    assert_eq!(captured.len(), case.stdout_bytes);
    assert_eq!(digest(&captured), case.stdout_sha256);
    check_privacy(&captured, &root);
    let expected = old_plain_json(case, &root);
    let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
    run_with_diagnostics(
        arguments(case, &root, None).into_iter(),
        &mut output,
        &mut diagnostics,
    )
    .unwrap();
    check_privacy(&output, &root);
    assert!(diagnostics.is_empty());
    assert!(
        output.as_slice() == expected,
        "{}",
        mismatch_context(expected, &output)
    );
}

// Independent tests let the standard test harness share CPU time between the
// four complete corpora; every mode still checks all 26 original cases.
#[test]
fn captured_pre_optimization_bytes_with_default_jobs() {
    captured_pre_optimization_bytes(None);
}

#[test]
fn captured_pre_optimization_bytes_with_one_job() {
    captured_pre_optimization_bytes(Some("1"));
}

#[test]
fn captured_pre_optimization_bytes_with_two_jobs() {
    captured_pre_optimization_bytes(Some("2"));
}

#[test]
fn captured_pre_optimization_bytes_with_eight_jobs() {
    captured_pre_optimization_bytes(Some("8"));
}

#[test]
fn compressed_baseline_inputs_keep_their_bytes_and_lifecycle_boundaries() {
    let root = root();
    let manifest = manifest();
    assert_eq!(manifest.inputs.len(), 3);
    let mut losses = 0;
    let mut gaps = 0;
    let mut calibrations = 0;
    let mut reconnects = 0;
    let mut headers = 0;
    for input in &manifest.inputs {
        let path = root.join(&input.path);
        let packed = fs::read(&path).unwrap();
        assert_eq!(digest(&packed), input.gzip_sha256);
        let bytes = unpack(&path);
        assert_eq!(bytes.len(), input.bytes);
        assert_eq!(digest(&bytes), input.sha256);
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let row: serde_json::Value = serde_json::from_slice(line).unwrap();
            match row["type"].as_str() {
                Some("header") => headers += 1,
                Some("pose") if row["st"] == 4 => losses += 1,
                Some("gap") => gaps += 1,
                Some("space") if row["cause"] == "calibration" => calibrations += 1,
                Some("est") if row["event"] == "reset" && row["reason"] == "reconnect" => {
                    reconnects += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!(headers, 3, "two nights include a split compressed session");
    assert!(losses > 0 && gaps > 0 && calibrations > 0 && reconnects > 0);
}

#[test]
fn invalid_jobs_and_unreadable_later_nights_never_write_partial_reports() {
    let root = root();
    for invalid in ["0", "not-a-number", "-1"] {
        let args = [
            root.join("night1.jsonl.gz").into_os_string(),
            OsString::from("--jobs"),
            OsString::from(invalid),
        ];
        let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
        assert!(run_with_diagnostics(args.into_iter(), &mut output, &mut diagnostics).is_err());
        assert!(output.is_empty() && diagnostics.is_empty());
    }
    let manifest = manifest();
    for name in [
        "plain-json",
        "variants-json",
        "together-json",
        "chain-json",
        "runaways-json",
        "long-json",
        "losses-json",
        "dense-json",
    ] {
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        let mut args = arguments(case, &root, Some("8"));
        args[1] = root.join("absent-night.jsonl.gz").into_os_string();
        let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
        assert_eq!(
            run_with_diagnostics(args.into_iter(), &mut output, &mut diagnostics).unwrap_err(),
            "動きの記録を読めませんでした。"
        );
        assert!(output.is_empty() && diagnostics.is_empty(), "{name}");
    }
    // Repeated successful work after failed multi-worker calls exercises the
    // public boundary again; no worker owns a writer or outlives the call.
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "runaways-json")
        .unwrap();
    let expected = unpack(&root.join(&case.stdout));
    for _ in 0..2 {
        let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
        run_with_diagnostics(
            arguments(case, &root, Some("8")).into_iter(),
            &mut output,
            &mut diagnostics,
        )
        .unwrap();
        assert!(output == expected, "a failed call changed later evaluation");
        assert!(diagnostics.is_empty());
    }
}
