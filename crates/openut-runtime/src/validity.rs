//! Shared, secret-free validity checks for command scheduling and transport.

use openut_dongle::record::TrackerLabel;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Slot(u8);

impl Slot {
    pub const COUNT: usize = 5;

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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Current {
    pub connections: [Option<ConnId>; Slot::COUNT],
    pub host: HostGen,
    pub wifi: WifiGen,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Validity {
    pub conn: ConnId,
    pub host: Option<HostGen>,
    pub wifi: Option<WifiGen>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropReason {
    Stopped,
    Disconnected,
    HostChanged,
    WifiChanged,
    WifiNotSent,
    GateBroken,
}

impl Validity {
    pub fn check(&self, target: Target, now: &Current) -> Result<(), DropReason> {
        if now.connections[target.slot.index()] != Some(self.conn) {
            return Err(DropReason::Disconnected);
        }
        if self.host.is_some_and(|host| host != now.host) {
            return Err(DropReason::HostChanged);
        }
        if self.wifi.is_some_and(|wifi| wifi != now.wifi) {
            return Err(DropReason::WifiChanged);
        }
        Ok(())
    }

    pub fn holds(&self, target: Target, now: &Current) -> bool {
        self.check(target, now).is_ok()
    }
}
