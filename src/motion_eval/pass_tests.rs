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
