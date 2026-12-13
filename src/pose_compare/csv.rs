//! Local-only numeric capture format. No driver strings or serials enter this module.

use std::collections::BTreeSet;
use std::io::{self, BufRead, Write};

use openut_space::{Quat, Vec3};

use super::sample::{Capture, Device, DevicePose, Driver, Row};

pub const HEADER: &str = "t_us,frame,h_ms,device,driver,name_number,connected,valid,result,p0_x,p0_y,p0_z,q0_w,q0_x,q0_y,q0_z,ph_x,ph_y,ph_z,qh_w,qh_x,qh_y,qh_z,v_x,v_y,v_z,w_x,w_y,w_z";

pub fn write_csv(rows: &[Row], writer: &mut impl Write) -> io::Result<()> {
    writeln!(writer, "{HEADER}")?;
    for row in rows {
        let now = row.now;
        let mut fields = vec![
            row.t_us.to_string(),
            row.frame
                .map_or_else(String::new, |value| value.to_string()),
            row.h_s
                .map_or_else(String::new, |value| number(value * 1_000.0)),
            row.device.index.to_string(),
            match row.device.driver {
                Driver::OpenUt => "openut",
                Driver::Other => "other",
            }
            .to_owned(),
            row.device
                .name_number
                .filter(|_| row.device.driver == Driver::OpenUt)
                .map_or_else(String::new, |value| value.to_string()),
            u8::from(now.connected).to_string(),
            u8::from(now.valid && finite_pose(now)).to_string(),
            now.result.to_string(),
        ];
        push_pose(&mut fields, Some(now));
        push_pose(
            &mut fields,
            row.predicted.filter(|pose| {
                pose.valid && pose.connected && pose.result == 200 && finite_pose(*pose)
            }),
        );
        fields.extend(
            [
                now.velocity.x,
                now.velocity.y,
                now.velocity.z,
                now.angular_velocity.x,
                now.angular_velocity.y,
                now.angular_velocity.z,
            ]
            .map(number),
        );
        writeln!(writer, "{}", fields.join(","))?;
    }
    Ok(())
}

fn number(value: f64) -> String {
    if value.is_finite() {
        value.to_string()
    } else {
        "0".to_owned()
    }
}

fn finite_pose(pose: DevicePose) -> bool {
    [pose.position, pose.velocity, pose.angular_velocity]
        .into_iter()
        .all(|value| [value.x, value.y, value.z].into_iter().all(f64::is_finite))
        && pose.rotation.normalized().is_some()
}

fn push_pose(fields: &mut Vec<String>, pose: Option<DevicePose>) {
    if let Some(pose) = pose {
        fields.extend(
            [
                pose.position.x,
                pose.position.y,
                pose.position.z,
                pose.rotation.w,
                pose.rotation.x,
                pose.rotation.y,
                pose.rotation.z,
            ]
            .map(number),
        );
    } else {
        fields.extend(std::iter::repeat_n(String::new(), 7));
    }
}

/// Replays a saved numeric capture; malformed input returns a fixed error.
pub fn read_csv(reader: impl BufRead) -> io::Result<Vec<Row>> {
    let mut lines = reader.lines();
    if lines.next().transpose()?.as_deref() != Some(HEADER) {
        return Err(invalid());
    }
    lines.map(|line| parse_row(&line?)).collect()
}

/// Restores only CSV-derived sampling groups. Original display timing and
/// reads without tracker rows are unavailable and must not be reported as measured.
pub fn capture_from_rows(rows: Vec<Row>) -> io::Result<Capture> {
    let mut previous = None;
    let mut group = BTreeSet::new();
    let mut frame = None;
    let mut horizon = None;
    let mut reads = 0_u64;
    let mut long_gaps = 0_u64;
    let mut horizons_s = Vec::new();
    for row in &rows {
        if previous.is_some_and(|previous| row.t_us < previous)
            || row
                .h_s
                .is_some_and(|h| !h.is_finite() || !(0.0..=0.2).contains(&h))
        {
            return Err(invalid());
        }
        if previous != Some(row.t_us) {
            if previous.is_some_and(|previous| row.t_us - previous > 10_000) {
                long_gaps += 1;
            }
            reads += 1;
            group.clear();
            frame = row.frame;
            horizon = row.h_s;
            if let Some(h) = horizon {
                horizons_s.push(h);
            }
        } else if frame != row.frame || horizon != row.h_s {
            return Err(invalid());
        }
        if !group.insert(row.device.index) {
            return Err(invalid());
        }
        previous = Some(row.t_us);
    }
    let seconds =
        u32::try_from(previous.unwrap_or(0).div_ceil(1_000_000)).map_err(|_| invalid())?;
    Ok(Capture {
        seconds,
        reads,
        long_gaps,
        display: None,
        horizons_s,
        rows,
    })
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid pose comparison capture",
    )
}

fn parse_row(line: &str) -> io::Result<Row> {
    let fields: Vec<_> = line.split(',').collect();
    if fields.len() != 29 {
        return Err(invalid());
    }
    fn integer<T: std::str::FromStr>(value: &str) -> io::Result<T> {
        value.parse().map_err(|_| invalid())
    }
    fn float(value: &str) -> io::Result<f64> {
        let value: f64 = integer(value)?;
        value.is_finite().then_some(value).ok_or_else(invalid)
    }
    fn optional<T>(
        value: &str,
        parse: impl FnOnce(&str) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        if value.is_empty() {
            Ok(None)
        } else {
            parse(value).map(Some)
        }
    }
    fn flag(value: &str) -> io::Result<bool> {
        match value {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(invalid()),
        }
    }
    let device = integer(fields[3])?;
    let driver = match fields[4] {
        "openut" => Driver::OpenUt,
        "other" => Driver::Other,
        _ => return Err(invalid()),
    };
    let name_number = optional(fields[5], integer)?;
    if driver == Driver::Other && name_number.is_some() {
        return Err(invalid());
    }
    let mut now = DevicePose {
        device,
        connected: flag(fields[6])?,
        valid: flag(fields[7])?,
        result: integer(fields[8])?,
        position: Vec3::new(float(fields[9])?, float(fields[10])?, float(fields[11])?),
        rotation: Quat::new(
            float(fields[12])?,
            float(fields[13])?,
            float(fields[14])?,
            float(fields[15])?,
        ),
        velocity: Vec3::new(float(fields[23])?, float(fields[24])?, float(fields[25])?),
        angular_velocity: Vec3::new(float(fields[26])?, float(fields[27])?, float(fields[28])?),
    };
    now.valid &= finite_pose(now);
    let predicted = if fields[16..23].iter().all(|value| value.is_empty()) {
        None
    } else {
        Some(DevicePose {
            position: Vec3::new(float(fields[16])?, float(fields[17])?, float(fields[18])?),
            rotation: Quat::new(
                float(fields[19])?,
                float(fields[20])?,
                float(fields[21])?,
                float(fields[22])?,
            ),
            ..now
        })
    };
    let h_s = optional(fields[2], float)?.map(|value| value / 1_000.0);
    if h_s.is_some_and(|h| !(0.0..=0.2).contains(&h)) {
        return Err(invalid());
    }
    Ok(Row {
        t_us: integer(fields[0])?,
        frame: optional(fields[1], integer)?,
        h_s,
        device: Device {
            index: device,
            driver,
            name_number,
        },
        now,
        predicted,
    })
}
