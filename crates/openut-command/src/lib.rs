//! Metadata and offline assembly for documented OpenUT commands.

mod report;
mod table;

#[cfg(feature = "unverified-commands")]
mod unverified;

pub use report::{Report, TrackerAddress};
pub use table::{COMMANDS, CommandId, CommandSpec, Confidence, OwnerConfirmation, Risk};

#[cfg(feature = "unverified-commands")]
pub use unverified::{
    AssemblyError, CameraRate, EmptyPairingSlots, FwStage, PairingSlot, SetupCommand,
    TRIAL_BUILD_MARKER, TrackerCommand, TrackingRole, WifiSecret, close_pairing, open_pairing,
    query_pairing_slots, unpair_slot,
};

/// A builder selected from the command catalog. Building is available only in trial builds.
#[derive(Clone, Copy, Debug)]
pub struct TrackerBuilder(CommandId);

impl TrackerBuilder {
    pub const fn id(self) -> CommandId {
        self.0
    }
}

/// Finds a documented tracking or setup command builder compiled for trial use.
pub fn tracker_builder(id: CommandId) -> Option<TrackerBuilder> {
    #[cfg(feature = "unverified-commands")]
    {
        unverified::lookup(id)
    }
    #[cfg(not(feature = "unverified-commands"))]
    {
        let _ = id;
        None
    }
}
