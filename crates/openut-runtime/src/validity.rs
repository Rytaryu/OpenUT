//! Shared, secret-free validity checks for command scheduling and transport.

use openut_dongle::record::TrackerLabel;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Slot(u8);

impl Slot {
    pub const COUNT: usize = 5;
    pub(crate) const FIRST: Self = Self(0);

    pub const fn new(number: u8) -> Option<Self> {
        if (number as usize) < Self::COUNT {
            Some(Self(number))
        } else {
            None
        }
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn number(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    pub slot: Slot,
    /// Anonymous decoder label used for diagnostics, separate from the transport address.
    pub label: TrackerLabel,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ConnId(pub u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostGen(pub u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WifiGen(pub u64);

/// Revision of the pairing record used when a user selected a slot.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SlotRev(pub u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Current {
    pub connections: [Option<ConnId>; Slot::COUNT],
    /// Latest generation remains after a cut, so an older departure cannot cross a reconnect.
    pub latest_connections: [Option<ConnId>; Slot::COUNT],
    /// A departing connection still occupies its slot, but accepts no tracker commands.
    pub departing: [bool; Slot::COUNT],
    pub host: HostGen,
    pub wifi: WifiGen,
    pub slot_revisions: [SlotRev; Slot::COUNT],
}

impl Current {
    pub fn with_slot_revisions(mut self, revisions: [SlotRev; Slot::COUNT]) -> Self {
        self.slot_revisions = revisions;
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Validity {
    Dongle,
    /// The noticed departing generation, including its vacant slot after its cut.
    DepartureSlot {
        conn: ConnId,
    },
    Connection {
        conn: ConnId,
        host: Option<HostGen>,
        wifi: Option<WifiGen>,
    },
    Slot(SlotRev),
    Slots([Option<SlotRev>; Slot::COUNT]),
    /// A dongle wake may affect only slots without an existing connection.
    VacantSlots([bool; Slot::COUNT]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropReason {
    CommandNotAllowed,
    Stopped,
    Disconnected,
    Departing,
    HostChanged,
    WifiChanged,
    WifiNotSent,
    GateBroken,
    SlotChanged,
    SlotConnected,
    /// The tracker is no longer in the loss which the command was meant for.
    LossEnded,
}

impl Validity {
    pub fn check(&self, target: Target, now: &Current) -> Result<(), DropReason> {
        self.check_slot(target.slot, now)
    }

    pub fn check_slot(&self, slot: Slot, now: &Current) -> Result<(), DropReason> {
        let index = slot.index();
        let (conn, host, wifi) =
            match *self {
                Self::Dongle => return Ok(()),
                Self::DepartureSlot { conn } => {
                    return if now.latest_connections[index] != Some(conn) {
                        Err(DropReason::Disconnected)
                    } else if now.connections[index].is_none()
                        || (now.connections[index] == Some(conn) && now.departing[index])
                    {
                        Ok(())
                    } else {
                        Err(DropReason::Departing)
                    };
                }
                Self::Connection { conn, host, wifi } => (conn, host, wifi),
                Self::Slot(revision) if now.slot_revisions[index] == revision => return Ok(()),
                Self::Slot(_) => return Err(DropReason::SlotChanged),
                Self::VacantSlots(selected) => {
                    return if selected.into_iter().enumerate().any(|(index, selected)| {
                        selected && (now.connections[index].is_some() || now.departing[index])
                    }) {
                        Err(DropReason::SlotConnected)
                    } else {
                        Ok(())
                    };
                }
                Self::Slots(revisions) => {
                    return if revisions.into_iter().zip(now.slot_revisions).all(
                        |(expected, actual)| expected.is_none_or(|expected| expected == actual),
                    ) {
                        Ok(())
                    } else {
                        Err(DropReason::SlotChanged)
                    };
                }
            };

        if now.connections[index] != Some(conn) {
            return Err(DropReason::Disconnected);
        }
        if now.departing[index] {
            return Err(DropReason::Departing);
        }
        if host.is_some_and(|host| host != now.host) {
            return Err(DropReason::HostChanged);
        }
        if wifi.is_some_and(|wifi| wifi != now.wifi) {
            return Err(DropReason::WifiChanged);
        }
        Ok(())
    }

    pub fn holds(&self, target: Target, now: &Current) -> bool {
        self.check(target, now).is_ok()
    }
}
