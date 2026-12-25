//! The summary by length and the estimate for fifteen minutes: LE-26 (7).

use super::*;

/// One loss, and how the tracker comes back from it.
#[derive(Clone, Copy)]
struct Spec {
    length: f64,
    yaw: f64,
    tilt: f64,
    far: bool,
    /// The last pose before the recovery is missing.
    late: bool,
}

fn yaw(length: f64, yaw: f64) -> Spec {
    Spec {
        length,
        yaw,
        tilt: 0.0,
        far: false,
        late: false,
    }
}

/// A night with these losses, ten seconds apart, of a single tracker.
fn night(specs: &[Spec]) -> Recording {
    let mut end = 25.0;
    let losses: Vec<_> = specs
        .iter()
        .map(|spec| {
            let start = end + 10.0;
            end = start + spec.length;
            (start, end, *spec)
        })
        .collect();
    let edges = losses.clone();
    sparse(
        end + 5.0,
        move |t| edges.iter().any(|(_, end, _)| (t - end).abs() < 1.0),
        |t, frame| {
            frame.keep(1);
            let tracker = frame.tracker(1);
            for (start, end, spec) in &losses {
                if (*start..*end).contains(&t) {
                    tracker.st = 4;
                    tracker.q = turned(tracker.q, spec.yaw, spec.tilt);
                }
                if spec.far && (*end..*end + 5.0).contains(&t) {
                    tracker.p[0] = 4.0;
                }
            }
            if losses
                .iter()
                .any(|(_, end, spec)| spec.late && (*end - 0.45..*end).contains(&t))
            {
                frame.drop_pose(1);
            }
        },
    )
}

fn estimate(nights: &[&[Spec]]) -> Value {
    let nights: Vec<_> = nights.iter().map(|specs| night(specs)).collect();
    let report = evaluated(&nights.iter().collect::<Vec<_>>(), &[]);
    report["quarter_hour"].clone()
}

/// The medians of both estimates; `None` where there is no estimate.
fn medians(estimate: &Value) -> [Option<f64>; 2] {
    ["high_deg", "low_deg"].map(|name| {
        let spread = &estimate[name];
        assert_eq!(spread["median"].is_null(), spread["max"].is_null());
        spread["median"].as_f64()
    })
}

#[test]
fn losses_are_summarized_by_length() {
    let far = |length| Spec {
        far: true,
        ..yaw(length, 5.0)
    };
    let recording = night(&[
        yaw(9.0, 7.0),
        yaw(10.0, 1.0),
        yaw(30.0, 2.0),
        yaw(59.5, 6.0),
        // Three wrong recoveries of the first length: two by the angle.
        yaw(20.0, 9.0),
        Spec {
            tilt: 8.5,
            ..yaw(20.0, 0.0)
        },
        far(20.0),
        Spec {
            late: true,
            ..yaw(20.0, 5.0)
        },
        // From a minute on, a large angle may also be drift.
        Spec {
            tilt: 3.0,
            ..yaw(60.0, 9.0)
        },
        far(299.5),
        Spec {
            tilt: 1.0,
            ..yaw(300.0, 4.0)
        },
    ]);
    // The list's own bound leaves the summary as it is.
    for args in [&[][..], &["--set", "loss_list_min_s=100"]] {
        let report = evaluated(&[&recording], args);
        let rows = report["lengths"].as_array().unwrap();
        let names: Vec<_> = rows.iter().map(|row| row["length"].clone()).collect();
        assert_eq!(names, ["10-60s", "1-5min", ">=5min"]);
        let counts = ["count", "not_recovered", "far", "over_8_deg", "angles"];
        let found: Vec<_> = rows.iter().map(|row| numbers(row, counts)).collect();
        assert_eq!(
            found,
            [
                [7.0, 0.0, 1.0, 2.0, 3.0],
                [2.0, 0.0, 1.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 0.0, 1.0],
            ]
        );
        let spreads: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    numbers(&row["yaw_deg"], ["median", "max"]),
                    numbers(&row["tilt_deg"], ["median", "max"]),
                )
            })
            .collect();
        assert_eq!(
            spreads,
            [
                ([2.0, 6.0], [0.0, 0.0]),
                ([9.0, 9.0], [3.0, 3.0]),
                ([4.0, 4.0], [1.0, 1.0]),
            ]
        );
    }
}

#[test]
fn a_loss_without_a_recovery_is_only_counted() {
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        frame.keep(1);
        if t >= 30.0 {
            frame.tracker(1).st = 4;
        }
    }));
    let report = evaluated(&[&recording], &[]);
    let row = &report["lengths"][0];
    let counts = ["count", "not_recovered", "far", "over_8_deg", "angles"];
    assert_eq!(numbers(row, counts), [1.0, 1.0, 0.0, 0.0, 0.0]);
    assert_eq!(row["yaw_deg"]["median"], Value::Null);
    assert_eq!(row["tilt_deg"]["max"], Value::Null);
}

#[test]
fn fifteen_minutes_are_estimated_from_the_long_losses() {
    let short = [yaw(30.0, 2.0); 5];
    let with = |more: &[Spec]| estimate(&[&[&short[..], more].concat()]);
    for (long, high, low) in [
        (yaw(300.0, 4.0), 12.0, 8.0),
        (yaw(450.0, 5.0), 10.0, 8.0),
        (yaw(300.0, 1.0), 3.0, 2.0),
    ] {
        let estimate = with(&[long]);
        assert_eq!(medians(&estimate), [Some(high), Some(low)]);
        let counts = ["losses", "nights", "b_deg", "b_losses"];
        assert_eq!(numbers(&estimate, counts), [1.0, 1.0, 2.0, 5.0]);
    }

    // Losses of one to five minutes, too far away, or without an angle.
    let expected = with(&[yaw(300.0, 4.0)]);
    for unused in [
        yaw(120.0, 7.0),
        Spec {
            far: true,
            ..yaw(300.0, 7.0)
        },
        Spec {
            late: true,
            ..yaw(300.0, 7.0)
        },
    ] {
        assert_eq!(with(&[yaw(300.0, 4.0), unused]), expected);
    }
}

#[test]
fn an_estimate_needs_enough_losses() {
    let short = [yaw(30.0, 2.0); 5];
    let few = estimate(&[&[&short[..4], &[yaw(300.0, 4.0)]].concat()]);
    assert_eq!(medians(&few), [Some(12.0), None]);
    assert_eq!(numbers(&few, ["b_deg", "b_losses"]), [2.0, 4.0]);
    // A wrong recovery does not count as the fifth.
    let wrong = [&short[..4], &[yaw(30.0, 9.0), yaw(300.0, 4.0)]].concat();
    assert_eq!(estimate(&[&wrong]), few);

    let none = estimate(&[&short]);
    assert_eq!(medians(&none), [None, None]);
    assert_eq!(numbers(&none, ["losses", "nights"]), [0.0, 0.0]);

    // Every night adds to the same estimate.
    let first = [&short[..3], &[yaw(300.0, 4.0), yaw(300.0, 8.0)]].concat();
    let second = [&short[..2], &[yaw(450.0, 5.0)]].concat();
    let both = estimate(&[&first, &second, &short[..1]]);
    assert_eq!(medians(&both), [Some(12.0), Some(8.0)]);
    let highest = ["high_deg", "low_deg"].map(|name| number(&both[name]["max"]));
    assert_eq!(highest, [24.0, 20.0]);
    let counts = ["losses", "nights", "b_deg", "b_losses"];
    assert_eq!(numbers(&both, counts), [3.0, 2.0, 2.0, 6.0]);
}
