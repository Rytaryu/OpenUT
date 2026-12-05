mod dongle;
mod tracker;

use crate::{AssemblyError, CommandId, TrackerBuilder};

pub use dongle::{
    EmptyPairingSlots, PairingSlot, RecordedPairingSlots, close_pairing, open_pairing,
    query_pairing_slots, query_wake_slots, unpair_slot, wake_departing_slot, wake_recorded_slots,
};
pub(crate) use tracker::build_setup_intent;
pub use tracker::{CameraRate, FwStage, SetupCommand, TrackerCommand, TrackingRole, WifiSecret};

/// Identifies binaries that opt in to unverified commands. The trial launcher uses it in its banner.
pub const TRIAL_BUILD_MARKER: &str = "OPENUT-UNVERIFIED-COMMANDS-BUILD";

pub(crate) fn lookup(id: CommandId) -> Option<TrackerBuilder> {
    if id.spec().risk.is_prohibited() {
        return None;
    }
    use CommandId::*;
    match id {
        Tc02 | Tc05 | Tc06 | Tc07 | Tc08 | Tc09 | Tc10 | Tc11 | Tc12 | Tc14 | Tc02m | Tc33
        | Tc34 | Tc41 | Tc50 => Some(TrackerBuilder(id)),
        _ => None,
    }
}
