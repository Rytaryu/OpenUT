//! Synthetic wire values only: these fixtures contain no recorded room data.

use std::collections::BTreeMap;

use openut::motion_record::*;
use openut_bridge::{Pose as BridgePose, TrackingState};
use openut_dongle::{decode::PoseSample, record::TrackerLabel};

fn header() -> Header {
    Header::new(
        "0.2.0",
        "20261216-120000".to_owned(),
        1_765_886_400_000,
        Some("20261216-120000-2".to_owned()),
        Settings {
            send_velocity: true,
            angular_velocity: AngularVelocity::Local,
            extra_prediction_ms: 0,
            stop_horizon_ms: 0,
            estimate_mode: openut::config::EstimateMode::Hold,
            estimate_report: openut::config::EstimateReport::RotationOnly,
            estimate_runaway: false,
            estimate_method: openut::config::EstimateMethod::Joint,
            estimate_gate: openut::config::EstimateGate::Score,
            estimate_turn_torso_deg: 10,
            estimate_turn_foot_deg: 10,
            estimate_turn_undecided_deg: 10,
        },
    )
}

fn sample() -> PoseSample {
    PoseSample {
        sequence: 255,
        buttons_raw: 99,
        position_m: [0.1, -0.0, f32::MIN_POSITIVE],
        rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
        velocity_m_s: [openut_dongle::half::to_f32(0x3555), -2.0, 0.0],
        angular_velocity_rad_s: [0.0, 0.0, 1.0],
        unknown_34_35: [0x34, 0x12],
        tracking_status: 2,
        tracking_flags: 240,
        extra: vec![42, 43, 44],
    }
}

fn bridge() -> BridgePose {
    BridgePose {
        device: 0,
        state: TrackingState::Tracked,
        age_us: 123,
        position: [0.1, -0.0, 1.0],
        rotation: [1.0, 0.0, 0.0, 0.0],
        velocity: [10.0; 3],
        angular_velocity: [20.0; 3],
    }
}

fn space() -> Space {
    Space {
        t: 1,
        cause: SpaceCause::Start,
        axis_map: "+x+y+z".to_owned(),
        calibration: Some(Calibration {
            yaw_rad: 0.1,
            translation: [1.23456789012345, -0.0, f64::MIN_POSITIVE],
            scale: 1.000000000000002,
        }),
        body_rotation: "+x-y-z".to_owned(),
        body_origin: BodyOrigin::ViveHub,
        origin_offset: [0.0, -0.031, 0.022],
    }
}

fn parsed(row: &Row) -> Row {
    let bytes = serde_json::to_vec(row).unwrap();
    let parsed = parse_line(&bytes).unwrap();
    assert_eq!(parsed.unknown_fields, 0);
    parsed.row.unwrap()
}

#[test]
fn ridge_transitions_round_trip_without_losing_the_new_reasons() {
    use openut_space::estimate::{Event, EventKind, Reason, ReferenceId};

    for (reason, name) in [(Reason::Still, "still"), (Reason::Ood, "ood")] {
        let row = Row::Est(
            Event {
                at_us: 100_000,
                dev: 1,
                kind: EventKind::Hold,
                reference: Some(ReferenceId::Ridge),
                score_mm: Some(12),
                offset_mm: 34,
                reason: Some(reason),
            }
            .into(),
        );
        let Row::Est(restored) = parsed(&row) else {
            panic!("estimator transition was not preserved");
        };
        assert_eq!(restored.reason.as_deref(), Some(name));
        assert_eq!(restored.reference.as_deref(), Some("ridge"));
        assert_eq!(Row::Est(restored), row);
    }
}

/// The counts for actual losses come from the existing columns alone.
#[test]
fn model_swaps_counted_from_reread_est_rows_match_the_original_events() {
    use openut_space::estimate::{Event, EventKind, ModelSwapCounter, ModelSwaps, ReferenceId};

    const KINDS: [EventKind; 8] = [
        EventKind::Start,
        EventKind::Hold,
        EventKind::Switch,
        EventKind::Resume,
        EventKind::Recover,
        EventKind::Tracked,
        EventKind::Runaway,
        EventKind::Reset,
    ];
    const IDS: [ReferenceId; 6] = [
        ReferenceId::Hmd,
        ReferenceId::Left,
        ReferenceId::Right,
        ReferenceId::Tracker(2),
        ReferenceId::Vr(3),
        ReferenceId::Ridge,
    ];
    let event = |dev, kind, reference, offset_mm| Event {
        at_us: 0,
        dev,
        kind,
        reference,
        score_mm: None,
        offset_mm,
        reason: None,
    };
    let hmd = Some(ReferenceId::Hmd);
    let ridge = Some(ReferenceId::Ridge);
    // Tracker 1 has the loss given in the acceptance criteria. Tracker 5 has a
    // runaway stop, a change of reference and one change of model kind.
    let events = [
        event(1, EventKind::Start, hmd, 900),
        event(5, EventKind::Runaway, Some(ReferenceId::Right), 3_000),
        event(1, EventKind::Switch, ridge, 120),
        event(5, EventKind::Start, Some(ReferenceId::Right), 10),
        event(1, EventKind::Switch, hmd, 350),
        event(5, EventKind::Switch, Some(ReferenceId::Tracker(2)), 800),
        event(1, EventKind::Hold, None, 0),
        event(5, EventKind::Reset, Some(ReferenceId::Vr(3)), 0),
        event(1, EventKind::Resume, ridge, 80),
        event(5, EventKind::Switch, ridge, 60),
        event(1, EventKind::Switch, ridge, 700),
    ];
    let mut original = ModelSwapCounter::default();
    let mut reread = ModelSwapCounter::default();
    for expected in events {
        original.observe(&expected);
        let line = serde_json::to_string(&Row::Est(expected.into())).unwrap();
        // The recorded row keeps its existing shape.
        for key in [
            "t",
            "dev",
            "event",
            "ref",
            "score_mm",
            "offset_mm",
            "reason",
        ] {
            assert_eq!(line.matches(&format!("\"{key}\":")).count(), 1, "{line}");
        }
        assert!(!line.contains("swap"), "{line}");
        let Some(Row::Est(row)) = parse_line(line.as_bytes()).unwrap().row else {
            panic!("estimator transition was not preserved");
        };
        // Rebuild the input from `event`, `ref` and `offset_mm` alone.
        let kind = KINDS
            .into_iter()
            .find(|&kind| Est::from(event(row.dev, kind, None, 0)).event == row.event)
            .unwrap();
        let reference = row
            .reference
            .map(|name| IDS.into_iter().find(|id| id.name() == name).unwrap());
        reread.observe(&event(row.dev, kind, reference, row.offset_mm));
    }
    for counter in [&original, &reread] {
        assert_eq!(
            counter.loss(1),
            ModelSwaps {
                switches: 3,
                model_swaps: 3,
                swap_mm: Some(350),
            }
        );
        assert_eq!(
            counter.loss(5),
            ModelSwaps {
                switches: 2,
                model_swaps: 1,
                swap_mm: Some(60),
            }
        );
        assert_eq!(counter.total(), 4);
    }
}

#[test]
fn motion_wire_round_trips_every_row_and_nullable_variant() {
    let raw = sample();
    let sent = bridge();
    let mut rows = vec![
        Row::Header(header()),
        Row::Pose(Pose::from_sample(
            2,
            TrackerLabel('A'),
            Some(0),
            &raw,
            Some(&sent),
        )),
        Row::Pose(Pose::from_sample(3, TrackerLabel('B'), None, &raw, None)),
        Row::Vr(Vr {
            t: 4,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.1; 3], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(
                    1,
                    DeviceClass::Controller,
                    Some(Hand::Left),
                    true,
                    false,
                    300,
                )
                .with_pose([0.2; 3], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(
                    2,
                    DeviceClass::Controller,
                    Some(Hand::Right),
                    false,
                    false,
                    1,
                ),
                VrDevice::new(3, DeviceClass::Tracker, None, true, true, 200),
            ],
        }),
        Row::Vr(Vr { t: 5, dev: vec![] }),
        Row::Space(space()),
        Row::Space(Space {
            calibration: None,
            body_origin: BodyOrigin::Dongle,
            ..space()
        }),
        Row::Gap(Gap::main_queue(6, 1, false)),
        Row::Gap(Gap::main_queue(7, 2, true)),
        Row::Gap(Gap::client_queue(8, 3)),
        Row::Gap(Gap::limit(9, 4)),
        Row::Clock(Clock {
            t: 10,
            wall_ms: 1_765_886_460_000,
        }),
    ];
    for event in [
        SteamVrEvent::Connected,
        SteamVrEvent::Disconnected,
        SteamVrEvent::SpaceChanged,
    ] {
        rows.push(Row::SteamVr(SteamVr {
            t: 11,
            event,
            cause: None,
        }));
    }
    for cause in [
        SteamVrCause::Connection,
        SteamVrCause::ChaperoneUniverseHasChanged,
        SteamVrCause::ChaperoneRoomSetupCommitted,
        SteamVrCause::StandingZeroPoseReset,
        SteamVrCause::UnknownEvent,
    ] {
        rows.push(Row::SteamVr(SteamVr {
            t: 12,
            event: SteamVrEvent::SpaceChanged,
            cause: Some(cause),
        }));
    }
    for reason in [
        FooterReason::Complete,
        FooterReason::Duration,
        FooterReason::Stopped,
        FooterReason::Limit,
    ] {
        rows.push(Row::Footer(Footer {
            t: 13,
            reason,
            lines: BTreeMap::from([("pose".to_owned(), 2), ("vr".to_owned(), 2)]),
            gap_items: 10,
        }));
    }
    for row in rows {
        assert_eq!(parsed(&row), row);
    }
    let encoded = serde_json::to_string(&Row::SteamVr(SteamVr {
        t: 0,
        event: SteamVrEvent::Connected,
        cause: None,
    }))
    .unwrap();
    assert!(encoded.contains("\"type\":\"steamvr\""));
}

#[test]
fn motion_historical_headers_keep_rotation_only_and_explicit_tracked_round_trips() {
    let mut tracked_header = header();
    tracked_header.settings.estimate_report = openut::config::EstimateReport::Tracked;
    let tracked = Row::Header(tracked_header);
    assert_eq!(parsed(&tracked), tracked);

    for omitted in [
        &["estimate_report"][..],
        &["estimate_mode", "estimate_report", "estimate_runaway"][..],
    ] {
        let mut historical = serde_json::to_value(&tracked).unwrap();
        let settings = historical["settings"].as_object_mut().unwrap();
        for field in omitted {
            assert!(settings.remove(*field).is_some());
        }
        let bytes = serde_json::to_vec(&historical).unwrap();
        let restored = parse_line(&bytes).unwrap();
        assert_eq!(restored.unknown_fields, 0);
        assert_eq!(restored.row, Some(Row::Header(header())));
    }
}

#[test]
fn motion_f32_serialization_preserves_original_type_and_all_finite_half_bits() {
    let mut raw = sample();
    for bits in 0..=u16::MAX {
        let half = openut_dongle::half::to_f32(bits);
        if !half.is_finite() {
            continue;
        }
        raw.position_m = [0.1, -0.0, half];
        let row = Row::Pose(Pose::from_sample(
            0,
            TrackerLabel('A'),
            Some(0),
            &raw,
            Some(&bridge()),
        ));
        let bytes = serde_json::to_vec(&row).unwrap();
        let Row::Pose(restored) = parse_line(&bytes).unwrap().row.unwrap() else {
            panic!("pose row");
        };
        assert_eq!(
            restored.p.unwrap().map(f32::to_bits),
            raw.position_m.map(f32::to_bits)
        );
        assert_eq!(
            restored.v.unwrap().map(f32::to_bits),
            raw.velocity_m_s.map(f32::to_bits)
        );
        assert_eq!(
            restored.out.unwrap().p.unwrap()[0].to_bits(),
            0.1_f32.to_bits()
        );
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("\"p\":[0.1,-0.0,")
        );
    }
}

#[test]
fn motion_transform_f64_bits_are_retained_and_nonfinite_transforms_rejected() {
    let row = Row::Space(space());
    let Row::Space(restored) = parsed(&row) else {
        panic!("space row");
    };
    let expected = space();
    let calibration = restored.calibration.unwrap();
    let expected_calibration = expected.calibration.unwrap();
    assert_eq!(
        calibration.yaw_rad.to_bits(),
        expected_calibration.yaw_rad.to_bits()
    );
    assert_eq!(
        calibration.translation.map(f64::to_bits),
        expected_calibration.translation.map(f64::to_bits)
    );
    assert_eq!(
        calibration.scale.to_bits(),
        expected_calibration.scale.to_bits()
    );
    assert_eq!(
        restored.origin_offset.map(f64::to_bits),
        expected.origin_offset.map(f64::to_bits)
    );
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut invalid = space();
        invalid.origin_offset[0] = bad;
        assert!(serde_json::to_vec(&Row::Space(invalid)).is_err());
        let mut invalid = space();
        invalid.calibration.as_mut().unwrap().scale = bad;
        assert!(serde_json::to_vec(&Row::Space(invalid)).is_err());
    }
}

#[test]
fn motion_pose_nonfinite_array_becomes_null_without_dropping_other_arrays() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut raw = sample();
        raw.position_m[1] = bad;
        raw.rotation_wxyz[2] = bad;
        let mut row = Pose::from_sample(0, TrackerLabel('A'), None, &raw, None);
        assert_eq!(row.p, None);
        assert_eq!(row.q, None);
        assert_eq!(row.v, Some(raw.velocity_m_s));
        // Public wire values also retain the policy when constructed directly.
        row.w = Some([bad, 0.0, 0.0]);
        let value = serde_json::to_value(Row::Pose(row)).unwrap();
        assert!(value["p"].is_null());
        assert!(value["q"].is_null());
        assert!(value["w"].is_null());
        assert!(value["v"].is_array());
    }
}

#[test]
fn motion_vr_coordinates_are_omitted_together_when_disconnected_or_nonfinite() {
    let valid = VrDevice::new(
        1,
        DeviceClass::Controller,
        Some(Hand::Left),
        true,
        false,
        300,
    )
    .with_pose([0.1; 3], [1.0, 0.0, 0.0, 0.0]);
    assert!(!valid.ok);
    let encoded = serde_json::to_value(valid).unwrap();
    assert!(encoded["p"].is_array());
    assert!(encoded["q"].is_array());
    let mut disconnected = valid;
    disconnected.on = false;
    let mut nan = valid;
    nan.p = Some([f32::NAN, 0.0, 0.0]);
    let mut infinity = valid;
    infinity.q = Some([f32::INFINITY, 0.0, 0.0, 0.0]);
    let repeated = valid.with_pose([0.0; 3], [f32::NAN, 0.0, 0.0, 0.0]);
    assert_eq!(repeated.p, None);
    assert_eq!(repeated.q, None);
    for device in [disconnected, nan, infinity, repeated] {
        let encoded = serde_json::to_value(device).unwrap();
        assert!(encoded.get("p").is_none());
        assert!(encoded.get("q").is_none());
    }
}

#[test]
fn motion_constructors_copy_only_whitelisted_pose_fields() {
    let row = Pose::from_sample(100, TrackerLabel('C'), Some(2), &sample(), Some(&bridge()));
    assert_eq!(row.tt, 0x1234);
    assert_eq!(row.seq, 255);
    assert_eq!(row.fl, 240);
    let encoded = serde_json::to_string(&Row::Pose(row)).unwrap();
    for omitted in [
        "buttons",
        "extra",
        "age_us",
        "velocity",
        "angular_velocity",
        "name",
        "serial",
        "bytes",
    ] {
        assert!(!encoded.contains(omitted));
    }
}

#[test]
fn motion_parser_counts_unknown_fields_at_each_defined_object() {
    let mut head = serde_json::to_value(Row::Header(header())).unwrap();
    head["future"] = serde_json::json!({"private": "discard"});
    head["settings"]["future"] = serde_json::json!(123);
    assert_eq!(
        parse_line(&serde_json::to_vec(&head).unwrap())
            .unwrap()
            .unknown_fields,
        2
    );
    let mut pose = serde_json::to_value(Row::Pose(Pose::from_sample(
        0,
        TrackerLabel('A'),
        None,
        &sample(),
        Some(&bridge()),
    )))
    .unwrap();
    pose["out"]["future"] = serde_json::json!(true);
    assert_eq!(
        parse_line(&serde_json::to_vec(&pose).unwrap())
            .unwrap()
            .unknown_fields,
        1
    );
    let mut transform = serde_json::to_value(Row::Space(space())).unwrap();
    transform["calibration"]["future"] = serde_json::json!(false);
    assert_eq!(
        parse_line(&serde_json::to_vec(&transform).unwrap())
            .unwrap()
            .unknown_fields,
        1
    );
    let future = parse_line(br#"{"type":"future","t":0,"private":"discard"}"#).unwrap();
    assert_eq!(future.row, None);
}

#[test]
fn motion_parser_rejects_bad_shapes_ranges_and_versions_without_echoing_data() {
    for bytes in [
        br#"{"type":"pose","t":0}"#.as_slice(),
        br#"{"type":"clock","t":-1,"wall_ms":0}"#,
        br#"{"type":"clock","t":0,"wall_ms":0"#,
        br#"{"type":"gap","t":0,"items":1,"reason":"queue","src":"main"}"#,
        br#"{"type":"gap","t":0,"items":1,"reason":"limit","src":"client"}"#,
        br#"{"type":"vr","t":0,"dev":[{"i":0,"c":"hmd","on":false,"ok":false,"r":0,"p":[0,0,0],"q":[1,0,0,0]}]}"#,
    ] { assert_eq!(parse_line(bytes), Err(ParseError::Malformed)); }
    for version in [0, 2, 999] {
        let mut value = serde_json::to_value(Row::Header(header())).unwrap();
        value["version"] = serde_json::json!(version);
        assert_eq!(
            parse_line(&serde_json::to_vec(&value).unwrap()),
            Err(ParseError::UnsupportedVersion)
        );
    }
}

#[test]
fn motion_parser_rejects_f32_overflow_and_control_tracker_labels() {
    let row = Row::Pose(Pose::from_sample(
        0,
        TrackerLabel('A'),
        None,
        &sample(),
        None,
    ));
    let encoded = serde_json::to_string(&row).unwrap();
    for bad in [
        encoded.replace("[0.1,-0.0,", "[1e300,-0.0,"),
        encoded.replace("\"slot\":\"A\"", "\"slot\":\"\\n\""),
    ] {
        assert_eq!(parse_line(bad.as_bytes()), Err(ParseError::Malformed));
    }
    let vr = br#"{"type":"vr","t":0,"dev":[{"i":0,"c":"hmd","on":true,"ok":true,"r":200,"p":[1e300,0,0],"q":[1,0,0,0]}]}"#;
    assert_eq!(parse_line(vr), Err(ParseError::Malformed));
}
