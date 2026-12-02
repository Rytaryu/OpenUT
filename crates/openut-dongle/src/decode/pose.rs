use std::fmt;

use crate::half;

pub(crate) const POSE_SIZE: usize = 37;

#[derive(Clone, PartialEq)]
pub struct PoseSample {
    /// Raw leading pose byte, observed to behave like an 8-bit sequence counter.
    pub sequence: u8,
    pub buttons_raw: u8,
    pub position_m: [f32; 3],
    pub rotation_wxyz: [f32; 4],
    pub velocity_m_s: [f32; 3],
    pub angular_velocity_rad_s: [f32; 3],
    /// Undocumented bytes at offsets 34 and 35, kept without interpreting them as a float.
    pub unknown_34_35: [u8; 2],
    pub tracking_status: i8,
    /// Unidentified high bits from the raw tracking status byte.
    pub tracking_flags: u8,
    /// Undocumented bytes following the documented pose fields.
    pub extra: Vec<u8>,
}

impl fmt::Debug for PoseSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoseSample")
            .field("sequence", &self.sequence)
            .field("buttons_raw", &self.buttons_raw)
            .field("position_m", &self.position_m)
            .field("rotation_wxyz", &self.rotation_wxyz)
            .field("velocity_m_s", &self.velocity_m_s)
            .field("angular_velocity_rad_s", &self.angular_velocity_rad_s)
            .field("unknown_34_35", &self.unknown_34_35)
            .field("tracking_status", &self.tracking_status)
            .field("tracking_flags", &self.tracking_flags)
            .field("extra_len", &self.extra.len())
            .finish()
    }
}

impl PoseSample {
    /// Returns the reported power-button state when byte 1 contains a button report.
    pub fn power_button_pressed(&self) -> Option<bool> {
        (self.buttons_raw & 0x80 != 0).then_some(self.buttons_raw & 0x01 != 0)
    }

    /// Returns the reported battery percentage when byte 1 contains a valid battery report.
    pub fn battery_percent(&self) -> Option<u8> {
        match self.buttons_raw {
            raw @ 0..=50 => Some(raw * 2),
            _ => None,
        }
    }
}

pub(super) fn decode(bytes: &[u8]) -> Result<PoseSample, &'static str> {
    let (pose, extra) = bytes
        .split_first_chunk::<POSE_SIZE>()
        .ok_or("short pose payload")?;

    let [x, y, z, w] = read_halves(pose, 14);
    let raw_tracking_status = pose[36];
    let (tracking_status, tracking_flags) = if raw_tracking_status == u8::MAX {
        (-1, 0)
    } else {
        (
            (raw_tracking_status & 0x0f) as i8,
            raw_tracking_status & 0xf0,
        )
    };
    Ok(PoseSample {
        sequence: pose[0],
        buttons_raw: pose[1],
        position_m: std::array::from_fn(|i| {
            let at = 2 + i * 4;
            f32::from_le_bytes([pose[at], pose[at + 1], pose[at + 2], pose[at + 3]])
        }),
        rotation_wxyz: [w, x, y, z],
        velocity_m_s: read_halves(pose, 22),
        angular_velocity_rad_s: read_halves(pose, 28),
        unknown_34_35: [pose[34], pose[35]],
        tracking_status,
        tracking_flags,
        extra: extra.to_vec(),
    })
}

fn read_halves<const N: usize>(pose: &[u8; POSE_SIZE], start: usize) -> [f32; N] {
    std::array::from_fn(|i| {
        let at = start + i * 2;
        half::to_f32(u16::from_le_bytes([pose[at], pose[at + 1]]))
    })
}

#[cfg(test)]
mod tests {
    use super::{POSE_SIZE, decode};

    #[test]
    fn accepts_only_valid_battery_report_range() {
        for (raw, expected) in [
            (0x00, Some(0)),
            (0x32, Some(100)),
            (0x33, None),
            (0x7f, None),
            (0x80, None),
        ] {
            let mut bytes = [0_u8; POSE_SIZE];
            bytes[1] = raw;

            let sample = decode(&bytes).expect("complete pose payload");

            assert_eq!(sample.buttons_raw, raw);
            assert_eq!(sample.battery_percent(), expected);
        }
    }
}
