//! Coarse relative distances. Raw coordinates never enter the output type.

use std::fmt;

/// A position supplied by the caller, without a persistent device identity.
#[derive(Clone, Copy)]
pub struct DistancePose {
    pub position: [f64; 3],
    pub valid: bool,
}

impl DistancePose {
    fn usable(self) -> bool {
        self.valid && self.position.into_iter().all(f64::is_finite)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distances {
    pub distance_m: f64,
    pub horizontal_m: f64,
    /// Tracker height minus HMD height, in the raw Y-up space.
    pub height_m: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackerDistance {
    /// OpenVR's transient index, valid only during the current SteamVR session.
    pub device: u32,
    pub distances: Option<Distances>,
}

impl fmt::Display for TrackerDistance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "tracker={} valid={}",
            self.device,
            self.distances.is_some()
        )?;
        if let Some(value) = self.distances {
            write!(
                f,
                " distance_m={:.2} horizontal_m={:.2} height_m={:.2}",
                value.distance_m,
                value.horizontal_m,
                rounded_zero(value.height_m),
            )?;
        }
        Ok(())
    }
}

fn rounded_zero(value: f64) -> f64 {
    if value.abs() < 0.005 { 0.0 } else { value }
}

/// The caller selects GenericTracker slots. An invalid HMD suppresses the batch.
pub fn measure(
    hmd: DistancePose,
    trackers: impl IntoIterator<Item = (u32, DistancePose)>,
) -> Vec<TrackerDistance> {
    if !hmd.usable() {
        return Vec::new();
    }
    trackers
        .into_iter()
        .map(|(device, tracker)| {
            let distances = tracker.usable().then(|| {
                let delta: [f64; 3] =
                    std::array::from_fn(|axis| tracker.position[axis] - hmd.position[axis]);
                let horizontal_m = delta[0].hypot(delta[2]);
                Distances {
                    distance_m: horizontal_m.hypot(delta[1]),
                    horizontal_m,
                    height_m: delta[1],
                }
            });
            let distances = distances.filter(|value| {
                [value.distance_m, value.horizontal_m, value.height_m]
                    .into_iter()
                    .all(f64::is_finite)
            });
            TrackerDistance { device, distances }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(position: [f64; 3]) -> DistancePose {
        DistancePose {
            position,
            valid: true,
        }
    }

    #[test]
    fn measures_coarse_distances_with_signed_y_up_height_without_raw_coordinates() {
        let hmd = pose([1.234567, 2.345678, -3.456789]);
        let tracker = pose([1.534567, 1.145678, -3.056789]);
        let rows = measure(hmd, [(7, tracker)]);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].to_string(),
            "tracker=7 valid=true distance_m=1.30 horizontal_m=0.50 height_m=-1.20"
        );
        let text = rows[0].to_string();
        for raw in [
            "1.234567",
            "2.345678",
            "-3.456789",
            "1.534567",
            "1.145678",
            "-3.056789",
        ] {
            assert!(!text.contains(raw));
        }
        let above = measure(pose([0.0; 3]), [(8, pose([0.0, 0.006, 0.0]))]);
        assert!(above[0].to_string().ends_with("height_m=0.01"));
    }

    #[test]
    fn invalid_hmd_suppresses_all_rows_but_invalid_tracker_has_no_distances() {
        let valid = pose([0.0; 3]);
        let invalid = DistancePose {
            valid: false,
            ..valid
        };
        for hmd in [invalid, pose([f64::NAN, 0.0, 0.0])] {
            assert!(measure(hmd, [(1, valid), (2, invalid)]).is_empty());
        }
        for tracker in [invalid, pose([f64::INFINITY, 0.0, 0.0])] {
            let rows = measure(valid, [(2, tracker)]);
            assert_eq!(rows[0].to_string(), "tracker=2 valid=false");
        }
        let rows = measure(pose([-1e308, 0.0, 0.0]), [(3, pose([1e308, 0.0, 0.0]))]);
        assert_eq!(rows[0].to_string(), "tracker=3 valid=false");
    }
}
