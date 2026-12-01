mod dongle;
mod tracker;

use std::fmt;

use crate::{CommandId, TrackerBuilder};

pub use dongle::{
    EmptyPairingSlots, PairingSlot, close_pairing, open_pairing, query_pairing_slots, unpair_slot,
};
pub use tracker::{CameraRate, FwStage, SetupCommand, TrackerCommand, TrackingRole, WifiSecret};

/// Identifies binaries that opt in to unverified commands. The trial launcher uses it in its banner.
pub const TRIAL_BUILD_MARKER: &str = "OPENUT-UNVERIFIED-COMMANDS-BUILD";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssemblyError {
    CommandMismatch,
    TextTooLong,
    NonPrintableAscii,
    SlotOutOfRange,
    InvalidCountry,
    InvalidWifiAuxiliary,
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::CommandMismatch => "命令の種類が一致しません",
            Self::TextTooLong => "命令の文字列は接頭辞を含めて 15 文字までです",
            Self::NonPrintableAscii => "命令の文字列には表示できる ASCII 文字を使ってください",
            Self::SlotOutOfRange => "トラッカーの枠は 0 から 4 までです",
            Self::InvalidCountry => "Wi-Fi の国は英字 2 文字で指定してください",
            Self::InvalidWifiAuxiliary => "Wi-Fi の Wt の値は数字 2 桁で指定してください",
        };
        f.write_str(message)
    }
}

impl std::error::Error for AssemblyError {}

pub(crate) fn lookup(id: CommandId) -> Option<TrackerBuilder> {
    if id.spec().risk.is_prohibited() {
        return None;
    }
    use CommandId::*;
    match id {
        Tc02 | Tc05 | Tc06 | Tc07 | Tc08 | Tc09 | Tc10 | Tc11 | Tc12 | Tc02m | Tc33 | Tc34
        | Tc50 => Some(TrackerBuilder(id)),
        _ => None,
    }
}
