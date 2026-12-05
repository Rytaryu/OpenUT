//! Metadata and offline assembly for documented OpenUT commands.

mod features;
mod report;
mod table;
mod unverified;

pub use features::{FeatureSet, Operation};
pub use report::{AssemblyError, Report, TrackerAddress};
pub use table::{COMMANDS, CommandId, CommandSpec, Confidence, OwnerConfirmation, Risk};

pub use unverified::{
    CameraRate, EmptyPairingSlots, FwStage, PairingSlot, RecordedPairingSlots, SetupCommand,
    TrackerCommand, TrackingRole, WifiSecret, close_pairing, open_pairing, query_pairing_slots,
    query_wake_slots, unpair_slot, wake_departing_slot, wake_recorded_slots,
};

/// A builder selected from the command catalog. Transport applies feature permissions separately.
#[derive(Clone, Copy, Debug)]
pub struct TrackerBuilder(CommandId);

impl TrackerBuilder {
    pub const fn id(self) -> CommandId {
        self.0
    }
}

/// Finds a documented tracking or setup command builder without authorizing transport.
pub fn tracker_builder(id: CommandId) -> Option<TrackerBuilder> {
    unverified::lookup(id)
}

/// A typed command intent from tracker map setup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupIntent {
    Identify,
    Fw2,
    WifiCountry,
    StartMapping,
    SetCenter,
    StartLowScan,
    StartHighScan,
    EndScan,
    SaveMap,
}

impl SetupIntent {
    pub const fn id(self) -> CommandId {
        match self {
            Self::Identify => CommandId::Tc50,
            Self::Fw2 => CommandId::Tc09,
            Self::WifiCountry => CommandId::Tc11,
            Self::StartMapping => CommandId::Tc02m,
            Self::SetCenter | Self::StartLowScan | Self::StartHighScan | Self::EndScan => {
                CommandId::Tc34
            }
            Self::SaveMap => CommandId::Tc33,
        }
    }
}

pub type SetupReportBuilder =
    fn(SetupIntent, TrackerAddress, [u8; 2]) -> Result<Vec<Report>, AssemblyError>;

/// Selects the offline setup report builder without authorizing transport.
pub fn setup_report_builder() -> Option<SetupReportBuilder> {
    Some(unverified::build_setup_intent)
}
