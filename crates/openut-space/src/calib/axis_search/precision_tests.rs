use super::*;
use crate::{Calibration, Pose, Quat, Vec3};
use std::time::Duration;

fn samples(count: usize) -> Vec<SamplePair> {
    (0..count)
        .map(|index| {
            let phase = index as f64 * 0.37;
            let position = Vec3::new(
                phase.sin() * 0.3,
                (phase * 1.9).cos() * 0.15,
                phase.cos() * 0.1,
            );
            let rotation = Quat::yaw(phase.sin() * 0.2);
            let tracker = Pose { position, rotation };
            SamplePair {
                controller_at: Duration::from_millis(index as u64),
                tracker,
                controller: Pose {
                    position: Quat::yaw(0.4).rotate(position) * 0.98 + Vec3::new(0.1, -0.2, 0.3),
                    rotation: Quat::yaw(0.4) * rotation,
                },
            }
        })
        .collect()
}

fn coarse() -> FigureEightFit {
    FigureEightFit {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::IDENTITY,
        offset_ms: 0,
        sample_count: 0,
        position_rms_m: 0.0,
        orientation_spread_rad: 0.0,
        lever_arm_m: Vec3::ZERO,
        lever_m: 0.0,
        lever_se_m: 0.0,
        axis_residual_ratio: Some(3.0),
        scale_mode: ScaleMode::Estimated,
        off_pivot_rms_m: 0.02,
    }
}

#[test]
fn absolute_jackknife_error_uses_the_block_estimator_and_rejects_invalid_replicates() {
    let error = jackknife_error(&[0.99, 1.0, 1.01]).unwrap();
    assert!((error - (2.0_f64 / 3.0 * 0.0002).sqrt()).abs() < 1e-15);
    assert!((jackknife_error(&[0.49, 0.5, 0.51]).unwrap() - error).abs() < 1e-15);
    assert_eq!(jackknife_error(&[0.98; 6]), Some(0.0));
    for scales in [
        vec![],
        vec![1.0],
        vec![1.0, 0.0],
        vec![1.0, -1.0],
        vec![1.0, f64::NAN],
        vec![1.0, f64::INFINITY],
        vec![1.0, f64::MAX],
    ] {
        assert!(jackknife_error(&scales).is_none());
    }
}

#[test]
fn uncertainty_at_the_limit_keeps_the_estimated_scale() {
    let maximum = 0.015_f64;
    assert!(!imprecise_scale(Some(maximum), maximum));
    assert!(!imprecise_scale(Some(0.0), maximum));
    assert!(imprecise_scale(
        Some(f64::from_bits(maximum.to_bits() + 1)),
        maximum
    ));
    assert!(imprecise_scale(None, maximum));
    assert!(imprecise_scale(Some(f64::NAN), maximum));
    assert!(imprecise_scale(Some(f64::INFINITY), maximum));
}

#[test]
fn too_many_blocks_do_not_allocate_or_visit_offset_candidates() {
    let positions = samples(3);
    let full = RefinedFit {
        fit: coarse(),
        evidence: RefinementDiagnostics {
            position_offset_ms: 0,
            orientation_offset_ms: 0,
            theta_orientation_weight: 3.0,
            position_only_yaw_rad: 0.4,
        },
        orientations: positions.clone(),
        positions,
    };
    let config = FigureEightConfig {
        scale_jackknife_blocks: usize::MAX,
        ..FigureEightConfig::default()
    };
    assert_eq!(
        jackknife_scale_se(
            &full,
            &|_| panic!("too few samples must stop before offset fits"),
            &config
        ),
        None
    );
}

#[test]
fn a_block_with_all_translation_excitation_leaves_an_unsolved_replicate() {
    let positions: Vec<_> = (0..72)
        .map(|index| {
            let phase = index as f64 * 0.6;
            let position = if index < 12 {
                Vec3::new(
                    phase.sin() * 0.3,
                    (phase * 1.3).sin() * 0.15,
                    phase.cos() * 0.2,
                )
            } else {
                Vec3::ZERO
            };
            let pose = Pose {
                position,
                rotation: Quat::IDENTITY,
            };
            SamplePair {
                controller_at: Duration::from_millis(index),
                tracker: pose,
                controller: pose,
            }
        })
        .collect();
    let config = FigureEightConfig::default();
    let (outcome, diagnostics) = figure_eight_refined(
        &positions,
        [(0, positions.clone())],
        |_| positions.clone(),
        &config,
    );
    let fit = outcome.unwrap();
    assert_eq!(diagnostics.scale_se, None);
    assert_eq!(fit.scale_mode, ScaleMode::FixedImprecise);
    assert_eq!(fit.calibration.scale, 1.0);
    assert!((diagnostics.estimated_scale.unwrap() - 1.0).abs() < 1e-9);
    assert!(fit.position_rms_m < 1e-9);
}

#[test]
fn offset_interpolation_cannot_introduce_controller_ids_outside_the_full_sample() {
    let positions = samples(36);
    let config = FigureEightConfig::default();
    let full = refine_selected(coarse(), &|_| positions.clone(), &config).unwrap();
    let expected = jackknife_scale_se(&full, &|_| positions.clone(), &config).unwrap();
    let extra = SamplePair {
        controller_at: Duration::from_secs(999),
        tracker: Pose {
            position: Vec3::new(f64::NAN, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
        controller: Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
    };
    let actual = jackknife_scale_se(
        &full,
        &|_| {
            let mut aligned = positions.clone();
            aligned.insert(0, extra);
            aligned
        },
        &config,
    )
    .unwrap();
    assert!((actual - expected).abs() < 1e-12);
}
