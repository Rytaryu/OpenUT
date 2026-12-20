//! Parse individual lines without retaining unrecognized values.

use serde_json::Value;

use super::{FORMAT, GapReason, GapSource, Row, SteamVrEvent, VERSION};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseError {
    Malformed,
    UnsupportedVersion,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedLine {
    pub row: Option<Row>,
    pub unknown_fields: u64,
}

/// Parse directly into the declared floating-point types; the inspection value
/// is used only for field names, never to rewrite numeric values.
pub fn parse_line(line: &[u8]) -> Result<ParsedLine, ParseError> {
    let value: Value = serde_json::from_slice(line).map_err(|_| ParseError::Malformed)?;
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or(ParseError::Malformed)?;
    let Some(fields) = fields(kind) else {
        return Ok(ParsedLine {
            row: None,
            unknown_fields: 0,
        });
    };
    if kind == "header" {
        let version = value
            .get("version")
            .and_then(Value::as_u64)
            .ok_or(ParseError::Malformed)?;
        if version != u64::from(VERSION) {
            return Err(ParseError::UnsupportedVersion);
        }
    }
    let row: Row = serde_json::from_slice(line).map_err(|_| ParseError::Malformed)?;
    if !valid(&row) || !required_nullable_fields(&value, kind) {
        return Err(ParseError::Malformed);
    }
    let mut unknown_fields = extras(&value, fields);
    match kind {
        "header" => unknown_fields += extras(&value["settings"], SETTINGS),
        "pose" => unknown_fields += extras(&value["out"], &["s", "p", "q"]),
        "vr" => {
            if let Some(devices) = value["dev"].as_array() {
                unknown_fields += devices
                    .iter()
                    .map(|device| extras(device, VR_DEVICE))
                    .sum::<u64>();
            }
        }
        "space" => {
            unknown_fields += extras(&value["calibration"], &["yaw_rad", "translation", "scale"])
        }
        "footer" => unknown_fields += extras(&value["lines"], KINDS),
        _ => {}
    }
    Ok(ParsedLine {
        row: Some(row),
        unknown_fields,
    })
}

const KINDS: &[&str] = &[
    "header", "pose", "vr", "est", "setting", "space", "steamvr", "gap", "clock", "footer",
];
const SETTINGS: &[&str] = &[
    "send_velocity",
    "angular_velocity",
    "extra_prediction_ms",
    "stop_horizon_ms",
    "estimate_mode",
    "estimate_report",
    "estimate_runaway",
];
const VR_DEVICE: &[&str] = &["i", "c", "hand", "on", "ok", "r", "p", "q", "worn"];

fn fields(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "header" => &[
            "type",
            "format",
            "version",
            "tool",
            "session",
            "started_wall_ms",
            "dongle_session",
            "vr_rate_hz",
            "settings",
        ],
        "pose" => &[
            "type", "t", "slot", "dev", "seq", "st", "fl", "p", "q", "v", "w", "tt", "out",
        ],
        "vr" => &["type", "t", "dev"],
        "setting" => &["type", "t", "estimate_mode"],
        "est" => &[
            "type",
            "t",
            "dev",
            "event",
            "ref",
            "score_mm",
            "offset_mm",
            "reason",
        ],
        "space" => &[
            "type",
            "t",
            "cause",
            "axis_map",
            "calibration",
            "body_rotation",
            "body_origin",
            "origin_offset",
        ],
        "steamvr" => &["type", "t", "event", "cause"],
        "gap" => &["type", "t", "items", "reason", "src", "space_lost"],
        "clock" => &["type", "t", "wall_ms"],
        "footer" => &["type", "t", "reason", "lines", "gap_items"],
        _ => return None,
    })
}

fn extras(value: &Value, known: &[&str]) -> u64 {
    value.as_object().map_or(0, |object| {
        object
            .keys()
            .filter(|field| !known.contains(&field.as_str()))
            .count() as u64
    })
}

fn required_nullable_fields(value: &Value, kind: &str) -> bool {
    let fields: &[&str] = match kind {
        "header" => &["dongle_session"],
        "pose" => &["dev", "p", "q", "v", "w", "out"],
        "space" => &["calibration"],
        "est" => &["ref", "score_mm", "reason"],
        _ => &[],
    };
    fields.iter().all(|field| value.get(*field).is_some())
        && (kind != "pose"
            || value["out"].is_null()
            || ["p", "q"]
                .iter()
                .all(|field| value["out"].get(*field).is_some()))
}

fn valid(row: &Row) -> bool {
    match row {
        Row::Header(header) => header.format == FORMAT && header.version == VERSION,
        Row::Pose(pose) => {
            pose.slot.is_ascii_uppercase()
                && (-1..=15).contains(&pose.st)
                && pose.fl & 15 == 0
                && finite(pose.p)
                && finite(pose.q)
                && finite(pose.v)
                && finite(pose.w)
                && pose
                    .out
                    .as_ref()
                    .is_none_or(|out| out.s <= 2 && finite(out.p) && finite(out.q))
        }
        Row::Vr(vr) => vr.dev.iter().all(|device| {
            (device.on || (device.p.is_none() && device.q.is_none()))
                && device.p.is_some() == device.q.is_some()
                && finite(device.p)
                && finite(device.q)
        }),
        Row::Est(est) => {
            [
                "start", "hold", "switch", "resume", "recover", "tracked", "runaway", "reset",
            ]
            .contains(&est.event.as_str())
                && est.reason.as_deref().is_none_or(|reason| {
                    [
                        "calibration",
                        "space_change",
                        "reconnect",
                        "state3",
                        "outlier",
                        "ref_lost",
                        "no_model",
                        "not_ready",
                        "still",
                        "ood",
                    ]
                    .contains(&reason)
                })
        }
        Row::Space(space) => {
            space.axis_map.parse::<openut_space::AxisMap>().is_ok()
                && space
                    .body_rotation
                    .parse::<openut_space::BodyRotation>()
                    .is_ok()
        }
        Row::SteamVr(event) => event.cause.is_none() || event.event == SteamVrEvent::SpaceChanged,
        Row::Gap(gap) => matches!(
            (gap.reason, gap.src, gap.space_lost),
            (GapReason::Queue, Some(GapSource::Main), Some(_))
                | (GapReason::Queue, Some(GapSource::Client), None)
                | (GapReason::Limit, None, None)
        ),
        Row::Setting(_) | Row::Clock(_) | Row::Footer(_) => true,
    }
}

fn finite<const N: usize>(values: Option<[f32; N]>) -> bool {
    values.is_none_or(|values| values.into_iter().all(f32::is_finite))
}

#[cfg(test)]
mod setting_tests {
    use super::*;
    use crate::config::EstimateMode;

    #[test]
    fn setting_is_typed_and_does_not_retain_unknown_source_or_coordinate_values() {
        let parsed = parse_line(br#"{"type":"setting","t":12,"estimate_mode":"hold","source_path":"synthetic-private-path","position":[123.456,0,0]}"#).unwrap();
        assert_eq!(parsed.unknown_fields, 2);
        let row = parsed.row.unwrap();
        assert!(
            matches!(&row, Row::Setting(setting) if setting.t == 12 && setting.estimate_mode == EstimateMode::Hold)
        );
        assert_eq!(
            serde_json::to_string(&row).unwrap(),
            r#"{"type":"setting","t":12,"estimate_mode":"hold"}"#
        );
        for line in [
            br#"{"type":"setting","t":12,"estimate_mode":"invalid"}"#.as_slice(),
            br#"{"type":"setting","t":12}"#.as_slice(),
        ] {
            assert_eq!(parse_line(line), Err(ParseError::Malformed));
        }
    }

    #[test]
    fn historical_header_settings_still_default_to_hold() {
        let settings: crate::motion_record::Settings = serde_json::from_str(r#"{"send_velocity":false,"angular_velocity":"off","extra_prediction_ms":0,"stop_horizon_ms":0}"#).unwrap();
        assert_eq!(settings.estimate_mode, EstimateMode::Hold);
        assert_eq!(
            crate::config::EstimateSettings::default().mode,
            EstimateMode::Estimate
        );
    }
}
