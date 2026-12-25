use crate::{Pose, Quat, Vec3};

/// Validity and pose to send to SteamVR after applying OpenUT's tracking policy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeldPose {
    Tracked(Pose),
    RotationOnly(Pose),
    Invalid,
}

impl HeldPose {
    /// The version 1 bridge state code.
    pub const fn state(self) -> u8 {
        match self {
            Self::Tracked(_) => 0,
            Self::RotationOnly(_) => 1,
            Self::Invalid => 2,
        }
    }
}

/// Orientation angles of one loss that passed through tracking state 3, for the
/// app log. State 3 can use another basis than the map: walkthrough §1.6.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationOnlyLoss {
    /// Time spent in state 3, summed over the whole loss.
    pub total_us: u64,
    /// Between the last orientation passed on and the first one received in state 3.
    pub start_rad: f64,
    /// Largest angle between neighbouring state-3 reports. `None` without a pair.
    pub max_step_rad: Option<f64>,
    /// `None` when the loss ended without a return to tracking.
    pub returned: Option<RotationReturn>,
}

/// Angles from the first tracked orientation to the report just before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationReturn {
    /// To the orientation that was passed on.
    pub linked_rad: f64,
    /// To the orientation that was received.
    pub received_rad: f64,
}

#[derive(Clone, Copy, Debug)]
struct LastRotation {
    passed_on: Quat,
    received: Quat,
}

/// Holds the last tracked position of one tracker, and keeps its orientation
/// continuous while a loss passes through tracking state 3.
#[derive(Default, Debug)]
pub struct PoseHold {
    last_tracked_position: Option<Vec3>,
    last_rotation: Option<LastRotation>,
    /// Status of the last report that had a usable orientation, or of a report
    /// outside 2 to 4.
    last_status: Option<i8>,
    /// Q in walkthrough §1.6. `None` until a loss passes through state 3, so
    /// that all other orientations keep every received bit.
    correction: Option<Quat>,
    last_report_us: u64,
    open_loss: Option<RotationOnlyLoss>,
    returned_loss: Option<RotationOnlyLoss>,
}

impl PoseHold {
    /// Notes the time and status of every report, before `apply` gets its pose.
    /// A status outside 2 to 4 has no pose but still ends a run of state 3.
    pub fn observe_report(&mut self, at_us: u64, tracking_status: i8) {
        if self.last_status == Some(3)
            && let Some(loss) = &mut self.open_loss
        {
            loss.total_us = loss
                .total_us
                .saturating_add(at_us.saturating_sub(self.last_report_us));
        }
        self.last_report_us = self.last_report_us.max(at_us);
        let status = base_tracking_status(tracking_status);
        if !matches!(status, 2..=4) {
            self.last_status = Some(status);
        }
    }

    /// Converts a raw dongle tracking status according to walkthrough §1.6.
    /// Only the order of the reports matters, not their time. An orientation
    /// that cannot be normalized changes nothing.
    pub fn apply(&mut self, tracking_status: i8, pose: Pose) -> HeldPose {
        let Some(received) = pose.rotation.normalized() else {
            return HeldPose::Invalid;
        };
        let status = base_tracking_status(tracking_status);
        let previous = self.last_status.replace(status);
        match (status, self.last_tracked_position) {
            (2, _) => {
                self.finish_loss(received);
                self.correction = None;
                self.last_tracked_position = Some(pose.position);
                self.last_rotation = Some(LastRotation {
                    passed_on: received,
                    received,
                });
                HeldPose::Tracked(pose)
            }
            (3 | 4, Some(position)) => {
                let changed = previous != Some(status);
                self.observe_loss(status, changed, received);
                // A later state 4 can be in either basis, so it is linked anew.
                if changed && (status == 3 || self.correction.is_some()) {
                    self.correction = self
                        .last_rotation
                        .and_then(|last| (last.passed_on * received.conjugate()).normalized());
                }
                let linked = self.correction.and_then(|q| (q * received).normalized());
                self.last_rotation = Some(LastRotation {
                    passed_on: linked.unwrap_or(received),
                    received,
                });
                HeldPose::RotationOnly(Pose {
                    position,
                    rotation: linked.unwrap_or(pose.rotation),
                })
            }
            _ => HeldPose::Invalid,
        }
    }

    /// Whether this connection has passed on a tracked pose.
    pub fn has_tracked(&self) -> bool {
        self.last_tracked_position.is_some()
    }

    /// Returns a loss through state 3 once, after tracking has returned.
    pub fn take_returned_loss(&mut self) -> Option<RotationOnlyLoss> {
        self.returned_loss.take()
    }

    /// Ends the record of a loss through state 3 that has not returned to
    /// tracking. The orientation stays linked for reports that still follow.
    pub fn take_open_loss(&mut self) -> Option<RotationOnlyLoss> {
        self.open_loss.take()
    }

    fn observe_loss(&mut self, status: i8, changed: bool, received: Quat) {
        let Some(last) = self.last_rotation.filter(|_| status == 3) else {
            return;
        };
        if !changed {
            if let Some(loss) = &mut self.open_loss {
                let step = angle(last.received, received);
                loss.max_step_rad = Some(loss.max_step_rad.map_or(step, |max| max.max(step)));
            }
        } else if self.correction.is_none() {
            // Only the first run of state 3 in a loss opens its record.
            self.open_loss = Some(RotationOnlyLoss {
                total_us: 0,
                start_rad: angle(last.passed_on, received),
                max_step_rad: None,
                returned: None,
            });
        }
    }

    fn finish_loss(&mut self, received: Quat) {
        self.returned_loss = self
            .open_loss
            .take()
            .zip(self.last_rotation)
            .map(|(loss, last)| RotationOnlyLoss {
                returned: Some(RotationReturn {
                    linked_rad: angle(last.passed_on, received),
                    received_rad: angle(last.received, received),
                }),
                ..loss
            });
    }
}

/// Angle between two unit orientations, from 0 to half a turn.
fn angle(first: Quat, second: Quat) -> f64 {
    let turn = second * first.conjugate();
    2.0 * Vec3::new(turn.x, turn.y, turn.z).norm().atan2(turn.w.abs())
}

fn base_tracking_status(raw: i8) -> i8 {
    if raw == -1 {
        raw
    } else {
        (raw as u8 & 0x0f) as i8
    }
}
