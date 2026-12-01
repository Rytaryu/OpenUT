//! Typed command intents emitted by tracker map setup.

pub use openut_command::SetupIntent as SetupSendKind;
use openut_command::{AssemblyError, CommandId, Report, TrackerAddress, setup_report_builder};

use super::SetupConnection;
use crate::SendSeq;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetupSend {
    pub seq: SendSeq,
    pub connection: SetupConnection,
    pub kind: SetupSendKind,
    pub at_ms: u64,
}

impl SetupSend {
    pub const fn id(self) -> CommandId {
        self.kind.id()
    }

    /// Assembles reports offline. Returns `None` in a default build.
    /// The transport must verify the current connection and permission before sending.
    pub fn build(
        self,
        address: TrackerAddress,
        country: [u8; 2],
    ) -> Option<Result<Vec<Report>, AssemblyError>> {
        setup_report_builder().map(|build| build(self.kind, address, country))
    }
}
