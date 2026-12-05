//! Command metadata from sections 3–5 of the protocol design.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Risk {
    DependsOnPayload,
    ProhibitedDamage,
    ProhibitedRestart,
    ProhibitedEraseOrWrite,
    StateChanging,
    /// Includes creating a log bundle and then querying it.
    StateChangingAndQuery,
    /// Includes settings that may write device state.
    StateChangingWithPossibleWrite,
    Query,
    UserActionOnly,
    Unknown,
    /// Includes a subcommand treated as a prohibited restart.
    UnknownWithProhibitedRestart,
}

impl Risk {
    /// Only these documented categories may carry an owner's confirmation.
    pub const fn can_be_confirmed(self) -> bool {
        matches!(
            self,
            Self::StateChanging | Self::Query | Self::UserActionOnly
        )
    }

    /// Identifies explicit prohibitions, including a prohibited subcommand in a group.
    pub const fn is_prohibited(self) -> bool {
        matches!(
            self,
            Self::ProhibitedDamage
                | Self::ProhibitedRestart
                | Self::ProhibitedEraseOrWrite
                | Self::UnknownWithProhibitedRestart
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Confidence {
    Unverified,
    Analysis,
    DeviceAnalysis,
    /// Analysis covers only some meanings of the command group.
    PartialAnalysis,
    /// Device evidence exists, with some modes or field meanings still unverified.
    PartialDeviceAnalysis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnerConfirmation {
    /// The date recorded in the protocol design, in YYYY-MM-DD format.
    pub date: &'static str,
    pub issue_or_pr: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandSpec {
    pub id: CommandId,
    pub risk: Risk,
    pub confidence: Confidence,
    pub owner_confirmation: Option<OwnerConfirmation>,
}

macro_rules! catalog {
    (@owner) => { None };
    (@owner $confirmation:expr) => { $confirmation };
    ($($id:ident => ($name:literal, $risk:ident, $confidence:ident $(, $confirmation:expr)?),)+) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum CommandId { $($id,)+ }

        impl CommandId {
            /// Returns the identifier used in the protocol design and in logs.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$id => $name,)+ }
            }

            /// Looks up the metadata for this command.
            pub const fn spec(self) -> &'static CommandSpec {
                &COMMANDS[self as usize]
            }
        }

        pub const COMMANDS: &[CommandSpec] = &[
            $(CommandSpec {
                id: CommandId::$id,
                risk: Risk::$risk,
                confidence: Confidence::$confidence,
                owner_confirmation: catalog!(@owner $($confirmation)?),
            },)+
        ];
    };
}

catalog! {
    Dc01 => ("DC-01", DependsOnPayload, DeviceAnalysis),
    Dc02 => ("DC-02", ProhibitedRestart, Analysis),
    Dc03a => ("DC-03a", UserActionOnly, DeviceAnalysis),
    Dc03b => ("DC-03b", StateChanging, DeviceAnalysis),
    Dc03c => ("DC-03c", UserActionOnly, DeviceAnalysis),
    Dc03w => ("DC-03w", StateChanging, DeviceAnalysis),
    Dc03p => ("DC-03p", StateChanging, DeviceAnalysis),
    Dc03d => ("DC-03d", ProhibitedEraseOrWrite, Analysis),
    Dc03e => ("DC-03e", UserActionOnly, Analysis),
    Dc04 => ("DC-04", UserActionOnly, DeviceAnalysis),
    Dc04w => ("DC-04w", Query, DeviceAnalysis),
    Dc05 => ("DC-05", ProhibitedDamage, Analysis),
    Dc06 => ("DC-06", Unknown, Unverified),
    Dc07 => ("DC-07", Unknown, Unverified),
    Dc08 => ("DC-08", UnknownWithProhibitedRestart, Unverified),
    Dc09 => ("DC-09", ProhibitedEraseOrWrite, Analysis),
    Dc10 => ("DC-10", Unknown, Unverified),
    Dc11 => ("DC-11", ProhibitedRestart, Unverified),
    Dc12 => ("DC-12", ProhibitedRestart, Analysis),
    Dc13 => ("DC-13", ProhibitedEraseOrWrite, Analysis),
    Dc14 => ("DC-14", Query, Analysis),
    Dc15 => ("DC-15", Unknown, Unverified),
    Dc16 => ("DC-16", Unknown, Unverified),
    Dc17 => ("DC-17", Query, Analysis),

    Tc01 => ("TC-01", StateChanging, Analysis),
    Tc02 => ("TC-02", StateChanging, PartialDeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc02m => ("TC-02m", UserActionOnly, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc02x => ("TC-02x", ProhibitedEraseOrWrite, Unverified),
    Tc03 => ("TC-03", StateChanging, Analysis),
    Tc04 => ("TC-04", StateChanging, Analysis),
    Tc05 => ("TC-05", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc06 => ("TC-06", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc07 => ("TC-07", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc08 => ("TC-08", StateChanging, PartialDeviceAnalysis),
    Tc09 => ("TC-09", StateChanging, PartialDeviceAnalysis),
    Tc10 => ("TC-10", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc11 => ("TC-11", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc12 => ("TC-12", StateChanging, PartialDeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc13 => ("TC-13", StateChanging, Analysis),
    Tc14 => ("TC-14", StateChanging, PartialDeviceAnalysis),
    Tc20 => ("TC-20", Query, Analysis),
    Tc21 => ("TC-21", Query, Unverified),
    Tc22 => ("TC-22", Query, DeviceAnalysis),
    Tc30 => ("TC-30", StateChanging, Unverified),
    Tc31 => ("TC-31", ProhibitedEraseOrWrite, Analysis),
    Tc32 => ("TC-32", ProhibitedEraseOrWrite, Analysis),
    Tc33 => ("TC-33", UserActionOnly, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc34 => ("TC-34", UserActionOnly, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc35 => ("TC-35", StateChanging, Analysis),
    Tc36 => ("TC-36", Unknown, Unverified),
    Tc40 => ("TC-40", StateChanging, DeviceAnalysis),
    Tc41 => ("TC-41", UserActionOnly, Analysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc42 => ("TC-42", ProhibitedRestart, Analysis),
    Tc43 => ("TC-43", ProhibitedEraseOrWrite, Analysis),
    Tc44 => ("TC-44", ProhibitedEraseOrWrite, Analysis),
    Tc45 => ("TC-45", StateChanging, Unverified),
    Tc50 => ("TC-50", StateChanging, DeviceAnalysis, Some(OwnerConfirmation {
        date: "2026-12-05",
        issue_or_pr: 629,
    })),
    Tc51 => ("TC-51", Unknown, Unverified),
    Tc52 => ("TC-52", Unknown, Unverified),

    Uc01 => ("UC-01", Query, Unverified),
    Uc02 => ("UC-02", StateChangingAndQuery, Analysis),
    Uc03 => ("UC-03", ProhibitedEraseOrWrite, Analysis),
    Uc04 => ("UC-04", ProhibitedRestart, Analysis),
    Uc05 => ("UC-05", ProhibitedEraseOrWrite, Analysis),
    Uc06 => ("UC-06", ProhibitedEraseOrWrite, Analysis),
    Uc07 => ("UC-07", ProhibitedEraseOrWrite, Analysis),
    Uc08 => ("UC-08", StateChangingWithPossibleWrite, PartialAnalysis),
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
