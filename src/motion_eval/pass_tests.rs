use super::*;
use crate::motion_eval::{parallel, parse_args};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

fn input() -> std::path::PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "openut-pass-{}-{}.jsonl.gz",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/motion-pass/night1.jsonl.gz"),
        &path,
    )
    .unwrap();
    path
}

fn options(path: &Path, flags: &[&str]) -> Options {
    parse_args(std::iter::once(path.as_os_str().to_owned()).chain(flags.iter().map(OsString::from)))
        .unwrap()
        .unwrap()
}

fn velocity_input() -> std::path::PathBuf {
    let path = input();
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(&path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    assert!(text.contains("\"send_velocity\":false"));
    assert!(text.contains("\"v\":[0,0,0]"));
    let text = text
        .replacen("\"send_velocity\":false", "\"send_velocity\":true", 1)
        .replace("\"v\":[0,0,0]", "\"v\":[0.25,0,0]");
    let mut output = flate2::write::GzEncoder::new(
        std::fs::File::create(&path).unwrap(),
        flate2::Compression::default(),
    );
    output.write_all(text.as_bytes()).unwrap();
    output.finish().unwrap();
    path
}

fn sum(value: &ErrorSum) -> (u64, [u64; 3], BTreeMap<String, u64>) {
    (
        value.count,
        [
            value.total.to_bits(),
            value.end.to_bits(),
            value.maximum.to_bits(),
        ],
        value
            .drift
            .iter()
            .map(|(name, value)| (name.clone(), value.to_bits()))
            .collect(),
    )
}

#[test]
fn combined_horizons_preserve_length_by_length_accumulation_bits() {
    // A second conversion would change the first tracked pose's nonzero
    // recorded velocity, including the first pose after the real loss.
    let path = velocity_input();
    let selected = super::super::select::select_many(&path, &LENGTHS).unwrap();
    for flags in [
        vec![],
        vec!["--variant", "test=joint"],
        vec!["--variant", "test=ridge,gate=turn"],
    ] {
        let options = options(&path, &flags);
        let variant = options.variants.first();
        for together in [false, true] {
            let (new, _) =
                combined_replay(&path, &options, variant, together, None, &selected).unwrap();
            for (&length, new) in LENGTHS.iter().zip(new) {
                let (old, _) = artificial_replay_observed(
                    &path,
                    length,
                    &options,
                    variant,
                    together,
                    None,
                    &mut |_, _, _, _| {},
                )
                .unwrap();
                assert_eq!(
                    new.keys().collect::<Vec<_>>(),
                    old.keys().collect::<Vec<_>>()
                );
                for (key, new) in new {
                    let old = &old[&key];
                    assert_eq!(new.rejected, old.rejected);
                    assert_eq!(new.intervals.len(), old.intervals.len());
                    for (new, old) in new.intervals.iter().zip(&old.intervals) {
                        assert_eq!(sum(&new.estimate), sum(&old.estimate));
                        assert_eq!(sum(&new.hold), sum(&old.hold));
                        assert_eq!(
                            (
                                new.model,
                                &new.reason,
                                &new.reference,
                                new.score_bin,
                                new.clamped,
                                new.switched,
                                new.fixing
                            ),
                            (
                                old.model,
                                &old.reason,
                                &old.reference,
                                old.score_bin,
                                old.clamped,
                                old.switched,
                                old.fixing
                            )
                        );
                        assert_eq!(
                            format!("{:?}", new.details.as_ref().map(|d| d.report(key, new))),
                            format!("{:?}", old.details.as_ref().map(|d| d.report(key, old)))
                        );
                    }
                }
            }
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unmodified_plain_json_90_second_errors_match_the_5485_replay() {
    use sha2::{Digest, Sha256};

    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/motion-pass");
    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/motion-pass/manifest.json"
    ))
    .unwrap();
    assert_eq!(
        manifest["source_commit"],
        "5485bc64adaadcfb7aac48f843be64f30b36dac8"
    );
    assert_eq!(
        manifest["captured_binary_sha256"],
        "f1625eed5ce18ffbe97adcba3c5b58ae6d594ad268574bc2e05f7306d2185843"
    );
    let case = |name: &str| {
        manifest["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap()
    };
    let captured = |name: &str| {
        let case = case(name);
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(
            std::fs::File::open(fixture.join(case["stdout"].as_str().unwrap())).unwrap(),
        )
        .read_to_end(&mut bytes)
        .unwrap();
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(case["stdout_sha256"], digest);
        assert_eq!(case["stdout_bytes"].as_u64(), Some(bytes.len() as u64));
        bytes
    };
    let options = parse_args(
        case("plain-json")["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| match arg.as_str().unwrap() {
                "@NIGHT1" => fixture.join("night1.jsonl.gz").into_os_string(),
                "@NIGHT2" => fixture.join("night2").into_os_string(),
                other => OsString::from(other),
            }),
    )
    .unwrap()
    .unwrap();
    assert!(options.json && options.variants.is_empty());
    assert_eq!(options.paths.len(), 2);
    let old_intervals: Vec<serde_json::Value> = std::str::from_utf8(&captured("intervals-text"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let old_report: serde_json::Value = serde_json::from_slice(&captured("plain-json")).unwrap();
    let length = 90 * SECOND;
    let horizon = LENGTHS.iter().position(|value| *value == length).unwrap();
    for (night, path) in options.paths.iter().enumerate() {
        // These windows were captured by the unmodified 5485 executable, so a
        // shared new selector cannot hide a changed replay interval.
        let mut old_windows: BTreeMap<Key, Vec<GridWindow>> = BTreeMap::new();
        for row in &old_intervals {
            if row["night"].as_u64() != Some(night as u64 + 1)
                || row["length_s"].as_f64() != Some(90.0)
                || row["together"].as_bool() != Some(false)
            {
                continue;
            }
            let (slot, dev) = row["tracker"].as_str().unwrap().split_once(" / ").unwrap();
            let key = Key(slot.chars().next().unwrap(), dev.parse().unwrap());
            let start = row["start_s"].as_f64().unwrap() * SECOND as f64;
            assert_eq!(start.fract(), 0.0);
            old_windows.entry(key).or_default().push(GridWindow {
                slot: key.0,
                dev: key.1,
                start_us: start as u64,
                end_us: start as u64 + length,
            });
        }
        assert!(old_windows.contains_key(&Key('B', 2)));
        let selected = super::super::select::select_many(path, &LENGTHS).unwrap();
        // The captured interval rows omit keys with no accepted window.
        assert_eq!(
            selected[horizon]
                .windows
                .values()
                .flatten()
                .collect::<Vec<_>>(),
            old_windows.values().flatten().collect::<Vec<_>>()
        );
        let (mut new, _) = combined_replay(path, &options, None, false, None, &selected).unwrap();
        let new = new.swap_remove(horizon);
        let (old, _) = artificial_replay_observed(
            path,
            length,
            &options,
            None,
            false,
            None,
            &mut |_, _, _, _| {},
        )
        .unwrap();
        assert_eq!(
            new.keys().collect::<Vec<_>>(),
            old.keys().collect::<Vec<_>>()
        );
        for (key, new) in new {
            let old = &old[&key];
            assert_eq!(new.intervals.len(), old.intervals.len());
            let captured = old_report["trackers"][key.name()]["artificial"]["90.0"]
                ["estimate"]["end_m"]["median"]
                .as_f64();
            for (index, (new, old)) in new.intervals.iter().zip(&old.intervals).enumerate() {
                assert_eq!(
                    sum(&new.estimate),
                    sum(&old.estimate),
                    "night {} tracker {} interval {index}; old end {} bits {:x}; new end {} bits {:x}; captured median {captured:?} bits {:?}",
                    night + 1,
                    key.name(),
                    old.estimate.end,
                    old.estimate.end.to_bits(),
                    new.estimate.end,
                    new.estimate.end.to_bits(),
                    captured.map(f64::to_bits)
                );
                assert_eq!(sum(&new.hold), sum(&old.hold));
            }
        }
    }
}

#[test]
fn one_selection_pass_is_shared_by_every_variant_and_together_replay() {
    for (flags, count) in [
        (vec![], 2),
        (vec!["--variant", "a=joint", "--variant", "b=ridge"], 3),
        (
            vec!["--variant", "a=joint", "--variant", "b=ridge", "--together"],
            5,
        ),
        (
            vec![
                "--variant",
                "a=joint",
                "--variant",
                "b=ridge",
                "--prior",
                "chain",
            ],
            4,
        ),
    ] {
        let path = input();
        let options = options(&path, &flags);
        let before = parallel::open_count(&path);
        if options.comparison() {
            super::super::comparison::evaluate(&options).unwrap();
        } else {
            evaluate(&options).unwrap();
        }
        assert_eq!(parallel::open_count(&path) - before, count, "{flags:?}");
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn all_selection_grids_keep_their_own_flags_coverage_and_statistics() {
    let path = input();
    let before = parallel::open_count(&path);
    let all = super::super::select::select_many(&path, &LENGTHS).unwrap();
    assert_eq!(parallel::open_count(&path) - before, 1);
    for (&length, together) in LENGTHS.iter().zip(all) {
        let separate = select(&path, length).unwrap();
        assert_eq!(together.windows, separate.windows);
        assert_eq!(together.rejected, separate.rejected);
        assert_eq!(together.stats, separate.stats);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn bounded_workers_join_before_returning_ordered_errors_and_values() {
    let active = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let run = |&value: &usize| {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(2));
        active.fetch_sub(1, Ordering::SeqCst);
        match value {
            1 => Err(ReadError::MissingHeader),
            2 => Err(ReadError::InvalidInput),
            _ => Ok(value),
        }
    };
    assert_eq!(
        parallel::map_ordered(&[0, 1, 2, 3, 4, 5], 2, run),
        Err(ReadError::MissingHeader)
    );
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert!(peak.load(Ordering::SeqCst) <= 2);
    assert_eq!(
        parallel::map_ordered(&[3, 2, 1], usize::MAX, |&x| Ok(x * 2)).unwrap(),
        [6, 4, 2]
    );
    assert_eq!(
        parallel::map_ordered(&[1], 0, |&x| Ok(x)),
        Err(ReadError::InvalidInput)
    );
}

#[test]
fn a_worker_panic_is_joined_and_converted_to_an_error() {
    let result = std::panic::catch_unwind(|| {
        parallel::map_ordered(&[0, 1, 2], 2, |&index| -> Result<usize, ReadError> {
            if index == 1 {
                panic!("synthetic worker failure");
            }
            Ok(index)
        })
    });
    assert_eq!(result.unwrap(), Err(ReadError::InvalidInput));
}
