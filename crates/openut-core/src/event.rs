//! Source-independent input to tracker state, detection rules, and summaries.

use crate::time::{LogTime, UtcOffset};
use crate::tracker::{HubNumber, Serial, TrackerKey};

/// An event and the UTC instant and local offset at which it occurred.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Timed {
    pub at: LogTime,
    pub offset: UtcOffset,
    pub event: Event,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    ServerStarted,
    ServerStopped,
    DongleAdded,
    /// Disconnects the dongle's trackers. Direct USB connections are separate.
    DongleRemoved,
    /// Reports the dongle's state without changing tracker connections.
    DongleReport {
        connected: bool,
        /// Map status from this report, when present and readable.
        scan: Option<i64>,
        /// Space calibration status from this report, when present and readable.
        cali: Option<i64>,
    },
    TrackerAdded {
        tracker: TrackerKey,
        usb: bool,
    },
    TrackerRemoved {
        tracker: TrackerKey,
        usb: bool,
    },
    SerialKnown {
        tracker: TrackerKey,
        serial: Serial,
        hub_number: Option<HubNumber>,
        firmware: Option<String>,
    },
    HostAssigned {
        tracker: TrackerKey,
    },
    HostWifiQueried {
        host: TrackerKey,
    },
    HostWifiObtained {
        host: Option<TrackerKey>,
    },
    /// The host's final wait for Wi-Fi information expired after a retry.
    HostWifiTimedOut {
        host: TrackerKey,
    },
    WifiRequestUnanswered {
        tracker: Option<TrackerKey>,
    },
    WifiAssigned {
        tracker: TrackerKey,
    },
    ClientLink {
        tracker: TrackerKey,
        connected: bool,
    },
    /// Runtime-only advice; does not participate in M1 detection rules.
    ClientWifiFailed {
        tracker: TrackerKey,
    },
    /// Runtime-only preparation guidance; never enters M1 detection rules.
    IdentifyStalled {
        tracker: TrackerKey,
    },
    /// A tracker entered standby after prolonged tracking loss.
    Standby {
        tracker: TrackerKey,
    },
    /// A report of the current state. The source may omit the connection path.
    Status {
        tracker: TrackerKey,
        connected: bool,
        host: bool,
        map_ready: bool,
        usb: Option<bool>,
        /// The map presence reported by the source, if available.
        has_map: Option<bool>,
        battery: Option<Battery>,
    },
    Pose {
        tracker: TrackerKey,
        status: PoseStatus,
    },
    Oet {
        tracker: TrackerKey,
        kind: OetKind,
    },
    PowerOffNotice {
        tracker: TrackerKey,
    },
    /// Marks exactly the connection ending at this event's content time as user-powered off.
    /// The source order time determines whether it arrived before the R4 decision deadline.
    UserPowerOff {
        tracker: TrackerKey,
    },
    /// A PC command. An absent tracker denotes a command for all trackers.
    PcCommand {
        tracker: Option<TrackerKey>,
        kind: String,
    },
    /// The creation time reported for the current map, if set and readable.
    MapCreationTime {
        at: Option<LogTime>,
    },
    MapCreation {
        kind: MapCreationKind,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapCreationKind {
    Start,
    End,
    Cancel,
}

/// The last reported percentage and charging state of a connected tracker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoseStatus {
    Ok,
    Lost,
    RecentlyLost,
    Other(i64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OetKind {
    LostTracking,
    RelocBack,
    Overspeed,
}
