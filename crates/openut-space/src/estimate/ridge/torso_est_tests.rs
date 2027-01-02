use super::*;
use crate::Quat;

fn setup() -> (
    Ridge,
    TrackerSample,
    BTreeMap<ReferenceId, Reference>,
    EstimatedTorso,
    Params,
) {
    let params = Params {
        ood_mix: 2.0,
        torso_est: 1.0,
        ..Params::default()
    };
    let sample = TrackerSample {
        dev: 2,
        at_us: 1_000_000,
        status: 4,
        position: Vec3::ZERO,
        rotation: Quat::yaw(0.3),
        velocity: Vec3::ZERO,
        state: 1,
    };
    let hmd = Reference {
        id: ReferenceId::Hmd,
        at_us: sample.at_us,
        position: Vec3::new(0.2, 1.6, -0.3),
        rotation: Quat::yaw(0.4),
        valid: true,
        worn: Some(true),
    };
    let refs = BTreeMap::from([(hmd.id, hmd)]);
    let torso = EstimatedTorso {
        dev: 7,
        at_us: sample.at_us,
        position: Vec3::new(0.1, 0.9, -0.2),
        rotation: Quat::yaw(-0.7),
        variance: 0.09,
    };
    let mut ridge = Ridge::new();
    ridge.slots.push(ReferenceId::Tracker(7));
    ridge.set_torso(Some(7));
    (ridge, sample, refs, torso, params)
}
fn model(mask: u8, waist: [[f64; 3]; 3], hip: [[f64; 3]; 3]) -> Frozen {
    let coefficients = indices(mask)
        .map(|i| {
            if (BASE..BASE + 3).contains(&i) {
                waist[i - BASE]
            } else if (HIP_START..HIP_START + 3).contains(&i) {
                hip[i - HIP_START]
            } else {
                [0.0; 3]
            }
        })
        .collect();
    let d = dimension(mask);
    let lower = (0..d)
        .flat_map(|i| (0..=i).map(move |j| if i == j { 1.0 } else { 0.0 }))
        .collect();
    Frozen {
        mask,
        sigma: 0.1,
        score: None,
        hold_score: None,
        coefficients: Arc::new(coefficients),
        factor: Some((Arc::new(lower), 1.0)),
        range: None,
    }
}
#[test]
fn torso_error_matches_the_difference_matrix_and_independent_finite_differences() {
    let (ridge, sample, refs, torso, params) = setup();
    for mask in [1, 1 | HIP_MASK] {
        let bw = [[0.4, 0.2, -0.3], [0.1, 0.5, 0.2], [-0.2, 0.3, 0.6]];
        let bh = [[0.2, -0.1, 0.4], [0.3, 0.6, -0.2], [0.1, -0.4, 0.5]];
        let model = model(mask, bw, bh);
        let frame = ridge
            .estimated_frame(&sample, &refs, torso, &params)
            .unwrap();
        let actual = model.torso_variance(&frame).unwrap();
        // Independently form the two row-vector coefficient transforms.
        let y = frame.yaw.transpose();
        let w = frame.torso_error.unwrap().yaw.transpose();
        let mut square = 0.0;
        for output in 0..3 {
            for axis in 0..3 {
                let a = (0..3).map(|i| bw[i][output] * y.rows[i][axis]).sum::<f64>();
                let b = if mask & HIP_MASK != 0 {
                    (0..3).map(|i| bh[i][output] * w.rows[i][axis]).sum::<f64>()
                } else {
                    0.0
                };
                square += (a - b).powi(2);
            }
        }
        assert!((actual - torso.variance * square / 3.0).abs() < 1e-9);
        let epsilon = 0.001;
        let mut finite_square = 0.0;
        for delta in [
            Vec3::new(epsilon, 0.0, 0.0),
            Vec3::new(0.0, epsilon, 0.0),
            Vec3::new(0.0, 0.0, epsilon),
        ] {
            let plus = ridge
                .estimated_frame(
                    &sample,
                    &refs,
                    EstimatedTorso {
                        position: torso.position + delta,
                        ..torso
                    },
                    &params,
                )
                .unwrap();
            let minus = ridge
                .estimated_frame(
                    &sample,
                    &refs,
                    EstimatedTorso {
                        position: torso.position - delta,
                        ..torso
                    },
                    &params,
                )
                .unwrap();
            let derivative =
                (model.predict(&plus).unwrap() - model.predict(&minus).unwrap()) * (0.5 / epsilon);
            finite_square += derivative.dot(derivative);
        }
        assert!((actual - torso.variance * finite_square / 3.0).abs() < 1e-9);
    }
}
#[test]
fn shared_torso_error_cancels_instead_of_adding_two_independent_variances() {
    let (ridge, sample, mut refs, mut torso, params) = setup();
    refs.get_mut(&ReferenceId::Hmd).unwrap().rotation = Quat::IDENTITY;
    torso.rotation = Quat::yaw(std::f64::consts::FRAC_PI_2);
    let identity = Mat3::IDENTITY.rows;
    let frame = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    assert!(
        model(1 | HIP_MASK, identity, identity)
            .torso_variance(&frame)
            .unwrap()
            < 1e-25
    );
    assert_eq!(
        model(0, identity, identity).torso_variance(&frame),
        Some(0.0)
    );
}
#[test]
fn connection_prefers_the_lower_variance_including_the_torso_error() {
    let (mut ridge, sample, refs, mut torso, params) = setup();
    let torso_model = model(1 | HIP_MASK, Mat3::IDENTITY.rows, [[0.0; 3]; 3]);
    let base_model = model(0, [[0.0; 3]; 3], [[0.0; 3]; 3]);
    ridge.subsets = [base_model, torso_model]
        .into_iter()
        .map(|model| {
            let mut s = Subset::new(model.mask);
            s.samples = params.ridge_ready_samples;
            s.coefficients = Some(model.coefficients);
            s.factor = model.factor;
            s.residual.sum = if model.mask == 0 { 0.04 } else { 0.0001 };
            s.residual.weight = 1.0;
            s
        })
        .collect();
    torso.variance = 100.0;
    let frame = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    assert_eq!(ridge.mix_candidate(&frame, &params).unwrap().mask, 0);
    torso.variance = 0.0;
    let frame = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    assert_eq!(
        ridge.mix_candidate(&frame, &params).unwrap().mask,
        1 | HIP_MASK
    );
    let mut legacy = params.clone();
    legacy.torso_est = 0.0;
    assert_eq!(
        ridge.mix_candidate(&frame, &legacy).unwrap().mask,
        1 | HIP_MASK
    );
}

#[test]
fn unmixed_torso_selection_compares_only_in_range_subsets() {
    let (mut ridge, sample, refs, mut torso, mut params) = setup();
    params.ood_mix = 0.0;
    let with_torso = model(1 | HIP_MASK, Mat3::IDENTITY.rows, [[0.0; 3]; 3]);
    let without_torso = model(0, [[0.0; 3]; 3], [[0.0; 3]; 3]);
    ridge.subsets = [without_torso, with_torso]
        .into_iter()
        .map(|model| {
            let mut subset = Subset::new(model.mask);
            subset.samples = params.ridge_ready_samples;
            subset.coefficients = Some(model.coefficients);
            subset.factor = model.factor;
            subset.residual.sum = if model.mask == 0 { 0.04 } else { 0.0001 };
            subset.residual.weight = 1.0;
            subset
        })
        .collect();
    let select = |ridge: &Ridge, frame: &Frame| match ridge.candidate(frame, true, &params) {
        Candidate::Available(candidate) => candidate.mask,
        _ => panic!("an in-range candidate is missing"),
    };
    torso.variance = 100.0;
    let frame = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    ridge.min = frame.values;
    ridge.max = frame.values;
    assert_eq!(select(&ridge, &frame), 0);

    torso.variance = 0.0;
    let frame = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    assert_eq!(select(&ridge, &frame), 1 | HIP_MASK);
    ridge.max[BASE] -= 1.0;
    assert_eq!(select(&ridge, &frame), 0);
    ridge.max[1] -= 1.0;
    assert!(matches!(
        ridge.candidate(&frame, true, &params),
        Candidate::OutOfRange
    ));
}
#[test]
fn inference_frame_uses_the_received_rotation_and_fixed_slots_without_observing() {
    let (mut ridge, sample, refs, torso, params) = setup();
    let before = format!("{ridge:?}");
    let inferred = ridge
        .estimated_frame(&sample, &refs, torso, &params)
        .unwrap();
    let mut explicit = refs.clone();
    explicit.insert(
        ReferenceId::Tracker(torso.dev),
        Reference {
            id: ReferenceId::Tracker(torso.dev),
            at_us: torso.at_us,
            position: torso.position,
            rotation: torso.rotation,
            valid: true,
            worn: None,
        },
    );
    let axes = Axes::new(&sample, &explicit).unwrap();
    let manual = Frame::measure(
        &axes,
        &ridge.slots,
        ridge.torso,
        sample.dev,
        &explicit,
        &params,
    );
    let model = model(1 | HIP_MASK, Mat3::IDENTITY.rows, [[0.5; 3]; 3]);
    let bits = |p: Vec3| [p.x, p.y, p.z].map(f64::to_bits);
    assert_eq!(
        bits(model.predict(&inferred).unwrap()),
        bits(model.predict(&manual).unwrap())
    );
    assert!(
        before == format!("{ridge:?}"),
        "prediction must not mutate learned state"
    );
    ridge.slots.clear();
    assert!(
        ridge
            .estimated_frame(&sample, &refs, torso, &params)
            .is_none()
    );
}
