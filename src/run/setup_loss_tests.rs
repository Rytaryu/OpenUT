//! Replays whole setups through the real flow to check when losses count again.

use std::{collections::VecDeque, num::NonZeroU32};

use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::{Serial, TrackerKey};
use openut_dongle::{
    decode::{DongleEvent, PoseSample},
    record::TrackerLabel,
};
use openut_runtime::setup::scan::{ProgressMode, ScanConfig, ScanSettings};
use openut_runtime::setup::{
    Failure, MapReport, Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput,
    Stage,
};
use openut_runtime::{ConnId, DropReason, Output, SendOutcome, Slot, Target};
use openut_space::{AxisMap, BodyRotation, Quat};

use super::display::TrackingDisplay;
use super::long_loss::{EndReason, Record, RecordKind};
use super::pipeline::Pipeline;

const HOST: char = 'A';
const CLIENT: char = 'B';
const CLIENT_SERIAL: &str = "SYNTHETIC_CLIENT_0002";
const TRACKED: i8 = 2;
const LOST: i8 = 3;
const LEVEL: Quat = Quat::new(
    std::f64::consts::FRAC_1_SQRT_2,
    -std::f64::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
);

fn connection(label: char, slot: u8) -> SetupConnection {
    SetupConnection {
        target: Target {
            slot: Slot::new(slot).unwrap(),
            label: TrackerLabel(label),
        },
        conn: ConnId(1),
    }
}

fn key(label: char) -> TrackerKey {
    TrackerKey(u16::from(label == CLIENT))
}

fn status(raw: i8) -> PoseStatus {
    if raw == TRACKED {
        PoseStatus::Ok
    } else {
        PoseStatus::Lost
    }
}

struct Session {
    setup: Setup,
    outcome: SendOutcome,
    pipeline: Pipeline,
    display: TrackingDisplay,
    now_ms: u64,
    held: Vec<(u64, bool)>,
    records: Vec<Record>,
}

impl Session {
    /// Both trackers have tracked on the previous map, and setup awaits a press.
    fn new() -> Self {
        let scan = ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Button,
            ..ScanSettings::default()
        })
        .unwrap();
        let mut session = Self {
            setup: Setup::new(SetupConfig {
                scan,
                ..SetupConfig::default()
            }),
            outcome: SendOutcome::Sent,
            pipeline: Pipeline::new(
                NonZeroU32::new(17).unwrap(),
                0,
                AxisMap::IDENTITY,
                BodyRotation::IDENTITY,
            ),
            display: TrackingDisplay::new(),
            now_ms: 0,
            held: Vec::new(),
            records: Vec::new(),
        };
        session.events([
            Event::ServerStarted,
            Event::TrackerAdded {
                tracker: key(HOST),
                usb: false,
            },
            Event::TrackerAdded {
                tracker: key(CLIENT),
                usb: false,
            },
            Event::SerialKnown {
                tracker: key(CLIENT),
                serial: Serial(CLIENT_SERIAL.to_owned()),
                hub_number: None,
                firmware: None,
            },
            Event::HostAssigned { tracker: key(HOST) },
        ]);
        session.feed(SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        }));
        session.feed(SetupInput::Connected(connection(HOST, 0)));
        session.feed(SetupInput::Connected(connection(CLIENT, 1)));
        session.seconds(1, TRACKED, TRACKED);
        session.feed(SetupInput::Start);
        assert_eq!(session.setup.view().stage, Stage::Identify);
        assert!(session.held.is_empty());
        session
    }

    fn events(&mut self, events: impl IntoIterator<Item = Event>) {
        self.display
            .apply(self.now_ms, events.into_iter().map(Output::Event));
    }

    /// Acknowledges sends without a device and routes effects like the run loop.
    fn feed(&mut self, input: SetupInput) {
        let mut inputs = VecDeque::from([input]);
        while let Some(input) = inputs.pop_front() {
            for output in self.setup.apply(self.now_ms, input) {
                match output {
                    SetupOutput::Send(send) => inputs.push_back(SetupInput::SendResult {
                        seq: send.seq,
                        outcome: self.outcome,
                    }),
                    SetupOutput::SuppressSync(on) => {
                        self.held.push((self.now_ms, on));
                        super::suppress_setup_sync(
                            &mut self.pipeline,
                            &mut self.display,
                            self.now_ms,
                            on,
                        );
                    }
                    _ => {}
                }
            }
        }
        self.records.extend(self.pipeline.take_long_loss_logs());
    }

    fn pose(&mut self, label: char, raw: i8) {
        self.pipeline.apply_event(
            self.now_ms * 1_000,
            self.now_ms * 1_000,
            &DongleEvent::Pose {
                tracker: TrackerLabel(label),
                sample: PoseSample {
                    sequence: 0,
                    buttons_raw: 0,
                    position_m: [1.0, 2.0, 3.0],
                    rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                    velocity_m_s: [0.0; 3],
                    angular_velocity_rad_s: [0.0; 3],
                    unknown_34_35: [0; 2],
                    tracking_status: raw,
                    tracking_flags: 0,
                    extra: Vec::new(),
                },
            },
        );
        self.events([Event::Pose {
            tracker: key(label),
            status: status(raw),
        }]);
        self.feed(SetupInput::Pose {
            connection: connection(label, u8::from(label == CLIENT)),
            status: status(raw),
            orientation: Some(LEVEL),
        });
    }

    fn seconds(&mut self, count: u64, host: i8, client: i8) {
        for _ in 0..count {
            self.now_ms += 1_000;
            self.feed(SetupInput::Tick);
            self.pose(HOST, host);
            self.pose(CLIENT, client);
        }
    }

    fn button(&mut self) {
        self.feed(SetupInput::Button(connection(HOST, 0)));
    }

    fn map(&mut self, report: MapReport) {
        self.feed(SetupInput::Map {
            connection: connection(HOST, 0),
            report,
        });
    }

    /// The client loses its map as soon as the host starts creating another one.
    fn reach_scan(&mut self) {
        self.button();
        assert_eq!(self.held, [(self.now_ms, true)]);
        self.map(MapReport::Status(2));
        self.seconds(1, TRACKED, LOST);
        assert_eq!(self.setup.view().stage, Stage::Center);
        self.feed(SetupInput::MapQuality {
            connection: connection(HOST, 0),
            values: [70; 8],
        });
        self.button();
        self.seconds(5, TRACKED, LOST);
        assert_eq!(self.setup.view().stage, Stage::LowScan);
    }

    fn finish_setup(&mut self) {
        self.reach_scan();
        for area in 0..8 {
            assert_eq!(self.setup.view().area.unwrap().index, area);
            self.button();
            self.seconds(10, TRACKED, LOST);
        }
        assert_eq!(self.setup.view().stage, Stage::Saving);
        self.map(MapReport::Status(1));
        assert_eq!(self.setup.view().stage, Stage::Done);
    }

    fn hint(&self) -> Option<u64> {
        self.display
            .model()
            .devices
            .into_iter()
            .find(|row| {
                row.serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == CLIENT_SERIAL)
            })
            .unwrap()
            .tracking_loss_ms
    }

    /// The client's first loss report after the release starts both clocks.
    fn assert_counts_from(&mut self, since_ms: u64) {
        assert!(matches!(self.held.last(), Some((at_ms, false)) if *at_ms <= since_ms));
        assert!(self.records.is_empty());
        assert_eq!(self.hint(), None);
        while self.now_ms < since_ms + 59_000 {
            self.seconds(1, LOST, LOST);
            assert!(self.records.iter().all(|record| record.tracker.0 == HOST));
            assert_eq!(self.hint(), None);
        }
        self.seconds(1, LOST, LOST);
        let starts: Vec<_> = self
            .records
            .iter()
            .filter(|record| record.tracker.0 == CLIENT)
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].kind, RecordKind::Started);
        assert_eq!(starts[0].at_ms, since_ms + 60_000);
        assert_eq!(starts[0].elapsed_ms, 60_000);
        assert_eq!(self.hint(), Some(60_000));
    }
}

#[test]
fn a_client_that_joins_the_new_map_within_the_grace_period_leaves_no_trace() {
    let mut session = Session::new();
    session.finish_setup();
    assert!(session.now_ms > 60_000, "setup alone outlasts a long loss");
    session.seconds(66, TRACKED, LOST);
    assert!(session.records.is_empty());
    assert_eq!(session.hint(), None);
    session.seconds(200, TRACKED, TRACKED);
    assert_eq!(session.held.len(), 2);
    assert!(session.records.is_empty());
    assert_eq!(session.hint(), None);
}

#[test]
fn a_client_that_never_joins_the_new_map_is_reported_after_the_grace_period() {
    let mut session = Session::new();
    session.finish_setup();
    let done_ms = session.now_ms;
    session.seconds(179, TRACKED, LOST);
    assert_eq!(session.held.len(), 1);
    assert!(session.records.is_empty());
    assert_eq!(session.hint(), None);
    // The release itself is due on the next tick, ahead of that second's poses.
    session.now_ms += 1_000;
    session.feed(SetupInput::Tick);
    assert_eq!(session.held.last(), Some(&(done_ms + 180_000, false)));
    session.assert_counts_from(session.now_ms + 1_000);
    session.records.clear();
    session.seconds(1, LOST, TRACKED);
    let end = session
        .records
        .iter()
        .find(|record| record.tracker.0 == CLIENT)
        .unwrap();
    assert_eq!(end.kind, RecordKind::Ended(EndReason::Recovered));
    assert_eq!(end.distance_m, None);
}

#[test]
fn cancelling_setup_restores_the_loss_timers_immediately() {
    let mut session = Session::new();
    session.reach_scan();
    session.seconds(100, TRACKED, LOST);
    session.feed(SetupInput::Cancel);
    assert!(session.setup.view().cancelled);
    assert_eq!(session.held.last(), Some(&(session.now_ms, false)));
    session.assert_counts_from(session.now_ms + 1_000);
}

#[test]
fn a_failed_setup_restores_the_loss_timers_immediately() {
    // The host stays lost during the scan.
    let mut session = Session::new();
    session.reach_scan();
    while session.setup.view().failure.is_none() {
        assert!(session.now_ms < 60_000, "setup never failed");
        session.seconds(1, LOST, LOST);
    }
    assert_eq!(
        session.setup.view().failure,
        Some(Failure::TrackingNotRecovered)
    );
    assert_eq!(session.held.last(), Some(&(session.now_ms, false)));
    // Setup failed before the client's report in the same second arrived.
    session.assert_counts_from(session.now_ms);

    // No start command leaves the computer, so the previous map is unaffected.
    let mut session = Session::new();
    session.outcome = SendOutcome::Dropped(DropReason::Stopped);
    session.button();
    assert!(session.setup.view().failure.is_some());
    assert_eq!(
        session.held,
        [(session.now_ms, true), (session.now_ms, false)]
    );
    session.assert_counts_from(session.now_ms + 1_000);
}

#[test]
fn starting_setup_closes_the_loss_that_was_already_being_reported() {
    let mut session = Session::new();
    session.seconds(70, TRACKED, LOST);
    assert_eq!(session.records.len(), 1);
    assert_eq!(session.records[0].kind, RecordKind::Started);
    assert_eq!(session.hint(), Some(69_000));
    session.button();
    assert_eq!(session.records.len(), 2);
    assert_eq!(session.records[1].kind, RecordKind::Ended(EndReason::Setup));
    assert_eq!(session.records[1].tracker.0, CLIENT);
    assert_eq!(session.hint(), None);
}
