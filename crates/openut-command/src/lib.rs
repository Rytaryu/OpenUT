//! Metadata and offline assembly for documented OpenUT commands.

mod report;
mod table;

#[cfg(feature = "unverified-commands")]
mod unverified;

pub use report::{AssemblyError, Report, TrackerAddress};
pub use table::{COMMANDS, CommandId, CommandSpec, Confidence, OwnerConfirmation, Risk};

#[cfg(feature = "unverified-commands")]
pub use unverified::{
    CameraRate, EmptyPairingSlots, FwStage, PairingSlot, SetupCommand, TRIAL_BUILD_MARKER,
    TrackerCommand, TrackingRole, WifiSecret, close_pairing, open_pairing, query_pairing_slots,
    unpair_slot,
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

/// Selects the offline setup report builder compiled for trial use.
pub fn setup_report_builder() -> Option<SetupReportBuilder> {
    #[cfg(feature = "unverified-commands")]
    {
        Some(unverified::build_setup_intent)
    }
    #[cfg(not(feature = "unverified-commands"))]
    {
        None
    }
}
