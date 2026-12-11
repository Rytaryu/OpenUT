use super::*;
use crate::{Pose, Quat};

fn position(t: f64, cubic: bool) -> Vec3 {
    Vec3::new(
        0.6 + 0.5 * t + 0.2 * t * t + f64::from(cubic) * -0.03 * t.powi(3),
        -0.9 + 0.2 * t - 0.4 * t * t + f64::from(cubic) * 0.07 * t.powi(3),
        0.2 - 0.1 * t + 0.12 * t * t + f64::from(cubic) * 0.04 * t.powi(3),
    )
}

fn sample(at: Duration, p: Vec3) -> TimedSample {
    TimedSample {
        at,
        pose: Pose {
            position: p,
            rotation: Quat::IDENTITY,
        },
    }
}

fn polynomial(center: Duration, cubic: bool) -> Vec<TimedSample> {
    (-20..=20)
        .map(|i: i32| {
            let dt = Duration::from_millis(u64::from(i.unsigned_abs()) * 8);
            let at = if i >= 0 { center + dt } else { center - dt };
            sample(at, position(f64::from(i) * 0.008, cubic))
        })
        .collect()
}

#[test]
fn differentiates_raw_cubic_and_quadratic_positions_at_large_clock_values() {
    let center = Duration::from_secs(1_000_000_000);
    let expected = Vec3::new(0.4, -0.8, 0.24);
    for (order, cubic) in [(2, false), (3, true)] {
        let config = FigureEightConfig {
            accel_poly_order: order,
            ..Default::default()
        };
        let samples = polynomial(center, cubic);
        for axis in AxisMap::all() {
            let actual = at(
                &samples,
                center + Duration::from_secs(1),
                axis,
                center,
                &config,
            )
            .unwrap();
            assert!((actual - axis.apply_position(expected)).norm() < 1e-9);
        }
    }
}

#[test]
fn sinusoidal_gain_matches_the_local_cubic_reference() {
    let config = FigureEightConfig::default();
    let center = Duration::from_secs(4);
    for (frequency, gain) in [(2.6_f64, 0.99), (5.2, 0.96), (7.85, 0.91)] {
        let samples: Vec<_> = (0..=1_000)
            .map(|i| {
                let at = Duration::from_millis(i * 8);
                let t = at.as_secs_f64() - 4.0;
                sample(at, Vec3::new(0.15 * (frequency * t).cos(), 0.0, 0.0))
            })
            .collect();
        let actual = at(
            &samples,
            Duration::from_secs(8),
            AxisMap::IDENTITY,
            center,
            &config,
        )
        .unwrap();
        let actual_gain = actual.x / (-0.15 * frequency.powi(2));
        assert!(
            (actual_gain - gain).abs() <= 0.02,
            "{frequency}: {actual_gain}"
        );
        assert!(actual.y.abs() < 1e-12 && actual.z.abs() < 1e-12);
    }
}

#[test]
fn rejects_too_few_one_sided_and_gapped_windows_with_inclusive_limits() {
    let config = FigureEightConfig::default();
    let center = Duration::from_secs(2);
    let until = Duration::from_secs(3);
    let sparse: Vec<_> = [-96_i64, -48, 0, 48, 96]
        .map(|ms| {
            let at = Duration::from_millis((2_000 + ms) as u64);
            sample(at, position(ms as f64 / 1_000.0, true))
        })
        .into();
    assert!(at(&sparse, until, AxisMap::IDENTITY, center, &config).is_none());
    let samples = polynomial(center, true);
    for cutoff in [
        center - Duration::from_millis(80),
        center + Duration::from_millis(80),
    ] {
        let one_sided: Vec<_> = samples
            .iter()
            .copied()
            .filter(|s| {
                if cutoff < center {
                    s.at >= cutoff
                } else {
                    s.at <= cutoff
                }
            })
            .collect();
        assert!(at(&one_sided, until, AxisMap::IDENTITY, center, &config).is_none());
    }
    let mut boundary: Vec<_> = (-3_i64..=3)
        .map(|i| {
            let at = Duration::from_millis((2_000 + i * 50) as u64);
            sample(at, position(i as f64 * 0.05, true))
        })
        .collect();
    assert!(at(&boundary, until, AxisMap::IDENTITY, center, &config).is_some());
    boundary.remove(3);
    assert!(at(&boundary, until, AxisMap::IDENTITY, center, &config).is_none());
}

#[test]
fn sample_limit_excludes_future_positions_even_inside_the_polynomial_window() {
    let config = FigureEightConfig::default();
    let center = Duration::from_secs(2);
    let limit = center + Duration::from_millis(96);
    let mut samples = polynomial(center, true);
    let expected = at(&samples, limit, AxisMap::IDENTITY, center, &config).unwrap();
    for sample in &mut samples {
        if sample.at > limit {
            sample.pose.position = Vec3::new(100.0, -200.0, 300.0);
        }
    }
    samples.push(sample(
        center + Duration::from_millis(99),
        Vec3::new(f64::NAN, 0.0, 0.0),
    ));
    assert_eq!(
        at(&samples, limit, AxisMap::IDENTITY, center, &config),
        Some(expected)
    );
    assert!(
        at(
            &samples,
            center + Duration::from_millis(80),
            AxisMap::IDENTITY,
            center,
            &config
        )
        .is_none()
    );
}

#[test]
fn rejects_nonfinite_duplicate_unordered_and_invalid_configuration_inputs() {
    let config = FigureEightConfig::default();
    let center = Duration::from_secs(2);
    let until = Duration::from_secs(3);
    let valid = polynomial(center, true);
    let mut invalid = valid.clone();
    invalid[20].pose.position.y = f64::INFINITY;
    assert!(at(&invalid, until, AxisMap::IDENTITY, center, &config).is_none());
    let mut invalid = valid.clone();
    invalid.insert(20, invalid[20]);
    assert!(at(&invalid, until, AxisMap::IDENTITY, center, &config).is_none());
    let mut invalid = valid.clone();
    invalid.swap(19, 20);
    assert!(at(&invalid, until, AxisMap::IDENTITY, center, &config).is_none());
    for invalid in [
        FigureEightConfig {
            accel_half_window_ms: 0,
            ..config.clone()
        },
        FigureEightConfig {
            accel_poly_order: 4,
            ..config.clone()
        },
    ] {
        assert!(at(&valid, until, AxisMap::IDENTITY, center, &invalid).is_none());
    }
    assert!(at(&[], until, AxisMap::IDENTITY, center, &config).is_none());
}
