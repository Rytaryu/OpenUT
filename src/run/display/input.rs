//! Adapts received dongle reports for the tracking display's read-only runtime.

use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::Serial;
use openut_dongle::decode::{Decoder, DeviceInfoField, DongleEvent, TrackerMessage};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_runtime::{Config, Current, Input, Output, Runtime, Send, SendOutcome, Slot, Target};

#[cfg(feature = "unverified-commands")]
mod trial;
#[cfg(feature = "unverified-commands")]
use trial::WifiObservation;
#[cfg(not(feature = "unverified-commands"))]
type WifiObservation = ();

const HEALTHY_POSE_WINDOW_MS: u64 = 1_000;

struct SlotObservation {
    label: TrackerLabel,
    early_wifi: Option<WifiObservation>,
    tracked_at_ms: Option<u64>,
    #[cfg(feature = "unverified-commands")]
    address: Option<openut_dongle::decode::TrackerAddress>,
}

pub(crate) struct TrackerEvents {
    decoder: Decoder,
    // Decoder labels distinguish identities. Slot hints only address Runtime slots.
    slots: [Option<SlotObservation>; Slot::COUNT],
    runtime: Runtime<WifiObservation>,
    #[cfg(feature = "unverified-commands")]
    trial: bool,
}

impl TrackerEvents {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_config(Config::default())
    }

    pub(crate) fn with_config(config: Config) -> Self {
        Self {
            decoder: Decoder::default(),
            slots: std::array::from_fn(|_| None),
            runtime: Runtime::new(config),
            #[cfg(feature = "unverified-commands")]
            trial: false,
        }
    }

    pub(crate) fn start(&mut self, at_ms: u64) -> Vec<Output> {
        let mut output = self.runtime.start(at_ms);
        if !output.is_empty() {
            self.decoder = Decoder::default();
            self.slots.fill_with(|| None);
            output.extend(self.runtime.apply(at_ms, Input::DongleAdded));
        }
        output
    }

    pub(crate) fn report(&mut self, raw: &RawReport) -> Vec<Output> {
        let at_ms = raw.mono_us / 1_000;
        let (event, wifi) = self.decode(raw);
        let mut output = self.apply_report(at_ms, event, wifi);
        self.observe_output(at_ms, &mut output);
        output
    }

    pub(crate) fn advance_to(&mut self, at_ms: u64) -> Vec<Output> {
        let mut output = self.runtime.advance_to(at_ms);
        self.observe_output(at_ms, &mut output);
        output
    }

    pub(crate) fn current(&self) -> Current {
        self.runtime.current()
    }

    pub(crate) fn outcome(&mut self, at_ms: u64, send: &Send, outcome: SendOutcome) -> Vec<Output> {
        self.runtime.outcome(at_ms, send, outcome)
    }

    fn decode(&mut self, raw: &RawReport) -> (DongleEvent, Option<WifiObservation>) {
        #[cfg(feature = "unverified-commands")]
        if self.trial {
            let decoded = self.decoder.decode_with_secrets(&raw.bytes);
            return (decoded.event, decoded.wifi_secret.map(WifiObservation::new));
        }

        // Passive decoding reports WH presence without producing its private values.
        let event = self.decoder.decode(&raw.bytes);
        let wifi = matches!(
            &event,
            DongleEvent::Text {
                message: TrackerMessage::WifiHostInfo,
                ..
            }
        )
        .then(WifiObservation::default);
        (event, wifi)
    }

    fn apply_report(
        &mut self,
        at_ms: u64,
        event: DongleEvent,
        wifi: Option<WifiObservation>,
    ) -> Vec<Output> {
        let tracker = match &event {
            DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. }
            | DongleEvent::Pose { tracker, .. }
            | DongleEvent::OtherTrackerData { tracker, .. } => *tracker,
            _ => return self.runtime.advance_to(at_ms),
        };
        let Some(slot) = self.decoder.slot_hint(tracker).and_then(Slot::new) else {
            return self.runtime.advance_to(at_ms);
        };
        if matches!(&event, DongleEvent::Pose { sample, .. } if sample.slot != slot.number()) {
            return self.runtime.advance_to(at_ms);
        }
        let target = Target {
            slot,
            label: tracker,
        };
        let bound = self.slots[slot.index()]
            .as_ref()
            .map(|observation| observation.label);
        if let DongleEvent::Pair { unpaired, .. } = event {
            return if !unpaired {
                self.connect(at_ms, target)
            } else if bound == Some(tracker) {
                self.slots[slot.index()] = None;
                self.runtime.apply(at_ms, Input::Disconnected(slot))
            } else {
                self.runtime.advance_to(at_ms)
            };
        }

        // Opening a read-only stream can miss its original pairing notification.
        // Only fill an empty slot from data; a pairing notice is needed to replace its occupant.
        let departure_notice = matches!(
            event,
            DongleEvent::Text {
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
                ..
            }
        );
        let mut output = match bound {
            Some(label) if label == tracker => Vec::new(),
            None if !departure_notice => self.connect(at_ms, target),
            _ => return self.runtime.advance_to(at_ms),
        };

        #[cfg(feature = "unverified-commands")]
        self.observe_address(slot, departure_notice);

        let input = match event {
            DongleEvent::Text {
                message: TrackerMessage::WifiHostInfo,
                ..
            } => {
                if self.runtime.snapshot().host.is_none() {
                    if let Some(wifi) = wifi
                        && let Some(observation) = &mut self.slots[slot.index()]
                    {
                        observation.early_wifi = Some(wifi);
                    }
                    Some(Input::HostClaim { slot, host: true })
                } else {
                    wifi.map(|wifi| Input::HostWifi(slot, wifi))
                }
            }
            DongleEvent::Text { message, .. } => text_input(slot, message),
            DongleEvent::Pose { sample, .. } => {
                let status = match sample.tracking_status {
                    2 => PoseStatus::Ok,
                    3 => PoseStatus::Lost,
                    4 => PoseStatus::RecentlyLost,
                    value => PoseStatus::Other(i64::from(value)),
                };
                if let Some(observation) = &mut self.slots[slot.index()] {
                    observation.tracked_at_ms = (status == PoseStatus::Ok).then_some(at_ms);
                }
                Some(Input::Pose { slot, status })
            }
            _ => None,
        };
        match input {
            Some(input) => output.extend(self.runtime.apply(at_ms, input)),
            None => output.extend(self.runtime.advance_to(at_ms)),
        }
        output
    }

    fn connect(&mut self, at_ms: u64, target: Target) -> Vec<Output> {
        let index = target.slot.index();
        if self.slots[index]
            .as_ref()
            .is_none_or(|observation| observation.label != target.label)
        {
            self.slots[index] = Some(SlotObservation {
                label: target.label,
                early_wifi: None,
                tracked_at_ms: None,
                #[cfg(feature = "unverified-commands")]
                address: None,
            });
        }
        #[cfg(feature = "unverified-commands")]
        self.observe_address(target.slot, false);
        self.runtime.apply(at_ms, Input::Connected(target))
    }

    fn observe_output(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        if output
            .iter()
            .any(|item| matches!(item, Output::Event(Event::HostAssigned { .. })))
        {
            if let Some(host) = self.runtime.snapshot().host
                && let Some(wifi) = self.slots[host.index()]
                    .as_mut()
                    .and_then(|observation| observation.early_wifi.take())
            {
                output.extend(self.runtime.apply(at_ms, Input::HostWifi(host, wifi)));
            }
            for observation in self.slots.iter_mut().flatten() {
                observation.early_wifi = None;
            }
        }

        #[cfg(feature = "unverified-commands")]
        if self.trial {
            return;
        }

        // A healthy stream can already be tracking when passive reading begins.
        // An earlier WH simply isn't visible in that case.
        output.retain(|item| {
            let Output::Event(Event::HostWifiTimedOut { host }) = item else {
                return true;
            };
            let recent = u8::try_from(host.0)
                .ok()
                .and_then(Slot::new)
                .and_then(|slot| self.slots[slot.index()].as_ref())
                .and_then(|observation| observation.tracked_at_ms)
                .and_then(|seen| at_ms.checked_sub(seen))
                .is_some_and(|age| age <= HEALTHY_POSE_WINDOW_MS);
            !recent
        });
    }
}

fn text_input(slot: Slot, message: TrackerMessage) -> Option<Input<WifiObservation>> {
    match message {
        TrackerMessage::DeviceInfo {
            field: DeviceInfoField::Nads,
            value,
        } if !value.expose().is_empty() => Some(Input::Serial {
            slot,
            serial: Serial(value.expose().to_owned()),
        }),
        TrackerMessage::DeviceInfo {
            field: DeviceInfoField::Nav1,
            value,
        } => {
            let version = value.expose();
            (version.len() <= 32
                && version.bytes().any(|byte| byte.is_ascii_digit())
                && version
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.'))
            .then(|| Input::Firmware {
                slot,
                firmware: version.to_owned(),
            })
        }
        TrackerMessage::Nazz => Some(Input::IdentityComplete(slot)),
        // The documented MS value 6 is successful map reuse. The equivalent raw
        // P61 mapping and other ways to finish map sync are still being measured.
        TrackerMessage::MapStatus { b: 6, .. } => Some(Input::MapReady { slot, ready: true }),
        TrackerMessage::WifiInfoRequest => Some(Input::WifiRequest(slot)),
        TrackerMessage::WifiConnected { ok } => Some(Input::WifiConnected {
            slot,
            connected: ok,
        }),
        TrackerMessage::PowerOff => Some(Input::PowerOff(slot)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openut_core::tracker::TrackerKey;

    use super::*;

    fn fixture_report(at_ms: u64, bytes: Vec<u8>) -> RawReport {
        RawReport {
            mono_us: 1_000 * at_ms,
            wall_ms: 0,
            bytes,
        }
    }

    pub(super) fn pair(at_ms: u64, slot: u8, identity: u8, unpaired: bool) -> RawReport {
        fixture_report(
            at_ms,
            vec![
                0x18,
                12,
                0,
                0,
                0,
                u8::from(unpaired),
                0,
                0xa0 | slot,
                0,
                0,
                0,
                identity,
            ],
        )
    }

    fn data(at_ms: u64, slot: u8, identity: u8, kind: u8, payload: &[u8]) -> RawReport {
        let len = u8::try_from(payload.len()).expect("short synthetic payload");
        let mut bytes = vec![
            0x28,
            0,
            0,
            0,
            0xa0 | slot,
            0,
            0,
            0,
            identity,
            kind,
            0x01,
            len,
        ];
        bytes.extend_from_slice(payload);
        fixture_report(at_ms, bytes)
    }

    pub(super) fn text(at_ms: u64, slot: u8, identity: u8, payload: &[u8]) -> RawReport {
        data(at_ms, slot, identity, 0x01, payload)
    }

    fn events(outputs: &[Output]) -> Vec<&Event> {
        outputs
            .iter()
            .filter_map(|output| match output {
                Output::Event(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn read_only_start_adds_a_tracker_midstream_and_rejects_stale_slot_messages() {
        let mut adapter = TrackerEvents::new();
        assert_eq!(
            events(&adapter.start(0)),
            [&Event::ServerStarted, &Event::DongleAdded]
        );
        let mut mismatched_pose = [0; 37];
        mismatched_pose[0] = 3;
        mismatched_pose[36] = 2;
        assert!(events(&adapter.report(&data(99, 2, 1, 0x10, &mismatched_pose))).is_empty());
        let tracker = TrackerKey(2);
        let first = adapter.report(&text(100, 2, 1, b"NADSfixture-serial"));
        assert_eq!(
            events(&first),
            [
                &Event::TrackerAdded {
                    tracker,
                    usb: false
                },
                &Event::SerialKnown {
                    tracker,
                    serial: Serial("fixture-serial".to_owned()),
                    hub_number: None,
                    firmware: None
                },
            ]
        );
        assert!(events(&adapter.report(&text(101, 5, 2, b"NADSunused"))).is_empty());
        assert!(events(&adapter.report(&text(102, 2, 2, b"NADSbound-elsewhere"))).is_empty());
        assert!(events(&adapter.report(&pair(103, 2, 2, true))).is_empty());

        let firmware = adapter.report(&text(104, 2, 1, b"NAV11.2.3"));
        assert!(
            matches!(events(&firmware).as_slice(), [Event::SerialKnown { firmware: Some(version), .. }] if version == "1.2.3")
        );
        assert!(events(&adapter.report(&text(105, 2, 1, b"NAV1fixture-invalid"))).is_empty());

        let replacement = adapter.report(&pair(106, 2, 2, false));
        assert_eq!(
            events(&replacement),
            [
                &Event::TrackerRemoved {
                    tracker,
                    usb: false
                },
                &Event::TrackerAdded {
                    tracker,
                    usb: false
                }
            ]
        );
        assert!(events(&adapter.report(&pair(107, 2, 1, true))).is_empty());
        assert!(events(&adapter.report(&text(108, 2, 1, b"APF"))).is_empty());
        assert_eq!(
            events(&adapter.report(&text(109, 2, 2, b"APF"))),
            [&Event::PowerOffNotice { tracker }]
        );
        assert_eq!(
            events(&adapter.report(&pair(110, 2, 2, true))),
            [&Event::TrackerRemoved {
                tracker,
                usb: false
            }]
        );
    }

    #[test]
    fn wifi_seen_before_host_selection_confirms_only_the_selected_connection() {
        let mut adapter = TrackerEvents::new();
        adapter.start(0);
        adapter.report(&pair(10, 1, 1, false));
        adapter.report(&text(20, 1, 1, b"NAZZ"));
        adapter.report(&pair(30, 2, 2, false));
        adapter.report(&text(40, 2, 2, b"NAZZ"));
        let early = adapter.report(&text(900, 2, 2, b"WHfixture-wifi,fixture-password,12"));
        assert!(early.is_empty());
        assert!(adapter.advance_to(1_020).is_empty());

        let assigned = adapter.advance_to(1_021);
        assert_eq!(
            events(&assigned),
            [
                &Event::HostAssigned {
                    tracker: TrackerKey(2)
                },
                &Event::HostWifiObtained {
                    host: Some(TrackerKey(2))
                },
            ]
        );
        assert!(adapter.advance_to(8_000).is_empty());

        adapter.report(&text(8_001, 1, 1, b"WS"));
        assert_eq!(
            events(&adapter.report(&text(8_002, 1, 1, b"WC1"))),
            [&Event::ClientLink {
                tracker: TrackerKey(1),
                connected: true
            },]
        );
        let mut pose = [0; 37];
        pose[0] = 1;
        for (value, status) in [
            (2, PoseStatus::Ok),
            (3, PoseStatus::Lost),
            (4, PoseStatus::RecentlyLost),
        ] {
            pose[36] = value;
            assert_eq!(
                events(&adapter.report(&data(8_003, 1, 1, 0x10, &pose))),
                [&Event::Pose {
                    tracker: TrackerKey(1),
                    status
                },]
            );
        }
    }

    #[test]
    fn only_recent_healthy_poses_from_the_host_mask_a_passive_attach_timeout() {
        for (pose_slot, pose_at, final_status, expect_timeout) in [
            (1, 7_000, 2, false),
            (1, 7_000, 3, true),
            (1, 6_000, 2, true),
            (2, 7_000, 2, true),
        ] {
            let mut adapter = TrackerEvents::new();
            adapter.start(0);
            let mut pose = [0; 37];
            pose[0] = 1;
            pose[36] = 2;
            adapter.report(&data(100, 1, 1, 0x10, &pose));
            adapter.report(&text(200, 1, 1, b"NAZZ"));
            adapter.advance_to(1_201);
            adapter.advance_to(4_201);
            adapter.report(&data(5_000, 1, 1, 0x10, &pose));
            pose[0] = pose_slot;
            pose[36] = final_status;
            adapter.report(&data(pose_at, pose_slot, pose_slot, 0x10, &pose));

            let timeout = Event::HostWifiTimedOut {
                host: TrackerKey(1),
            };
            assert_eq!(
                events(&adapter.advance_to(7_201)).contains(&&timeout),
                expect_timeout
            );
        }
    }
}
