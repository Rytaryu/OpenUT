//! Adapts received dongle reports for the tracking runtime and display.

use super::rf_status::{RfStatusChanges, RfStatusLog};
use openut_core::display::MapView;
use openut_core::event::{Battery, Event, PoseStatus};
use openut_core::tracker::Serial;
use openut_dongle::decode::{Decoder, DeviceInfoField, DongleEvent, TrackerMessage};
use openut_dongle::record::{RawReport, TrackerLabel};

use openut_runtime::wake::ReceivedSlots;
use openut_runtime::{Config, Current, Input, Output, Runtime, Send, SendOutcome, Slot, Target};

mod pairing;

mod trial;

use trial::WifiObservation;

struct SlotObservation {
    label: TrackerLabel,
    early_wifi: Option<WifiObservation>,
    has_tracked: bool,
    map: MapView,
    battery_percent: Option<u8>,
    identity_address: Option<openut_dongle::decode::TrackerAddress>,
    serial: Option<Serial>,
    firmware: Option<String>,
    last_report_ms: Option<u64>,
    departed: bool,
    handoff_used: bool,

    address: Option<openut_dongle::decode::TrackerAddress>,
}

pub(crate) struct TrackerEvents {
    decoder: Decoder,
    // Decoder labels distinguish identities. Slot hints only address Runtime slots.
    slots: [Option<SlotObservation>; Slot::COUNT],
    runtime: Runtime<WifiObservation>,
    rf_status_changes: RfStatusChanges,
    rf_status_logs: Vec<RfStatusLog>,
    recorded_slots: Option<(u64, bool)>,
    handoff: crate::run::handoff::Candidates,
    handoff_logs: Vec<String>,

    pairing: Option<pairing::PairingTracking>,

    trial: bool,
    power_addresses: bool,

    rf_status: Option<ReceivedSlots>,
}

impl TrackerEvents {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_config(Config::default())
    }

    pub(crate) fn with_config(config: Config) -> Self {
        // An adapter which only reads never repeats start commands either.
        Self::with_runtime(Config {
            standby_restart_ms: 0,
            ..config
        })
    }

    fn with_runtime(config: Config) -> Self {
        Self {
            decoder: Decoder::default(),
            slots: std::array::from_fn(|_| None),
            runtime: Runtime::new(config),
            rf_status_changes: RfStatusChanges::default(),
            rf_status_logs: Vec::new(),
            recorded_slots: None,
            handoff: crate::run::handoff::Candidates::default(),
            handoff_logs: Vec::new(),

            pairing: None,

            trial: false,
            power_addresses: false,

            rf_status: None,
        }
    }

    pub(crate) fn install_handoff(&mut self, candidates: crate::run::handoff::Candidates) {
        self.handoff = candidates;
    }

    pub(in crate::run) fn take_handoff_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.handoff_logs)
    }

    pub(in crate::run) fn prepare_handoff(
        &self,
        at_ms: u64,
        names: &crate::tracker_names::TrackerNames,
    ) -> crate::run::handoff::Prepared {
        let view = self.runtime.snapshot();
        let current = self.runtime.current();
        crate::run::handoff::Prepared::collect(
            at_ms,
            names,
            self.slots
                .iter()
                .enumerate()
                .filter_map(|(index, observation)| {
                    let observation = observation.as_ref()?;
                    current.connections[index]?;
                    let slot = Slot::new(u8::try_from(index).ok()?)?;
                    Some(crate::run::handoff::Observation {
                        slot,
                        last_report_ms: observation.last_report_ms,
                        departed: observation.departed,
                        serial: observation.serial.clone(),
                        address: observation.identity_address,
                        firmware: observation.firmware.clone(),
                        host: (view.host == Some(slot) && view.host_wifi_available)
                            || view.inherited_host == Some(slot),
                        wifi_connected: self.runtime.handoff_wifi_connected(slot),
                    })
                }),
        )
    }

    pub(in crate::run) fn inherited_host(&self) -> Option<Slot> {
        self.runtime.snapshot().inherited_host
    }

    pub(crate) fn start(&mut self, at_ms: u64) -> Vec<Output> {
        let mut output = self.runtime.start(at_ms);
        if !output.is_empty() {
            self.handoff.start(at_ms);
            self.decoder = Decoder::default();
            self.slots.fill_with(|| None);
            self.rf_status_changes = RfStatusChanges::default();
            self.rf_status_logs.clear();
            self.recorded_slots = None;
            output.extend(self.runtime.apply(at_ms, Input::DongleAdded));
        }
        output
    }

    pub(crate) fn report(&mut self, raw: &RawReport) -> Vec<Output> {
        self.report_observing(raw, |_| ()).0
    }

    fn report_observing<T>(
        &mut self,
        raw: &RawReport,
        observe: impl FnOnce(&DongleEvent) -> T,
    ) -> (Vec<Output>, T) {
        let at_ms = raw.mono_us / 1_000;
        let mut output = self.advance_tracking_to(at_ms);
        let (event, wifi) = self.decode(raw);
        let observation = observe(&event);
        let previous_host = self.runtime.snapshot().host;
        let mut report_output = self.apply_report(raw.mono_us, event, wifi);
        self.complete_pairing_identification(&mut report_output);
        self.clear_tracking_on_host_change(previous_host);
        self.observe_output(at_ms, &mut report_output);
        self.suppress_passive_wifi_timeout(&mut report_output);
        output.extend(report_output);

        output.extend(self.advance_pairing_to(at_ms));
        (output, observation)
    }

    fn clear_tracking_on_host_change(&mut self, previous_host: Option<Slot>) {
        if previous_host.is_some() && self.runtime.snapshot().host != previous_host {
            // Poses from the previous host's session do not establish startup success.
            for observation in self.slots.iter_mut().flatten() {
                observation.has_tracked = false;
            }
        }
    }

    pub(crate) fn advance_to(&mut self, at_ms: u64) -> Vec<Output> {
        let mut output = self.advance_tracking_to(at_ms);
        output.extend(self.advance_pairing_to(at_ms));
        output
    }

    fn advance_tracking_to(&mut self, at_ms: u64) -> Vec<Output> {
        if let Some(summary) = self.handoff.expire(at_ms) {
            self.handoff_logs.push(summary.message());
        }
        let mut output = Vec::new();
        // While a WH is cached, see the assignment before running the new host's
        // Wi-Fi timeout. Deadline equality still leaves room for an input.
        while self
            .slots
            .iter()
            .flatten()
            .any(|slot| slot.early_wifi.is_some())
            && let Some(deadline) = self.runtime.next_deadline_ms()
            && deadline < at_ms
        {
            self.advance_runtime(deadline + 1, &mut output);
        }
        self.advance_runtime(at_ms, &mut output);
        output
    }

    fn advance_runtime(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let mut batch = self.runtime.advance_to(at_ms);

        self.complete_pairing_identification(&mut batch);
        self.observe_output(at_ms, &mut batch);
        self.suppress_passive_wifi_timeout(&mut batch);
        output.extend(batch);
    }

    pub(in crate::run) fn take_rf_status(&mut self) -> Option<ReceivedSlots> {
        self.rf_status.take()
    }

    pub(in crate::run) fn check_standby_restart(
        &self,
        send: &Send,
    ) -> Result<(), openut_runtime::DropReason> {
        self.runtime.check_standby_restart(send)
    }

    pub(in crate::run) fn set_losses_excluded(&mut self, excluded: bool) {
        self.runtime.set_losses_excluded(excluded);
    }

    #[cfg(any(windows, test))]
    pub(in crate::run) fn finish_standby_restarts(
        &mut self,
        at_ms: u64,
        end: openut_runtime::StandbyRestartEnd,
    ) -> Vec<Output> {
        self.runtime.finish_standby_restarts(at_ms, end)
    }

    pub(crate) fn current(&self) -> Current {
        self.runtime.current()
    }

    pub(in crate::run) fn connection_advice_state(&self) -> (bool, bool) {
        let view = self.runtime.snapshot();
        (
            self.current().connections.iter().any(Option::is_some),
            view.host.is_none()
                && view
                    .slots
                    .contains(&openut_runtime::SlotPhase::WaitingForWifi),
        )
    }

    pub(in crate::run) fn connection_runtime_view(&self) -> openut_runtime::RuntimeView {
        let mut view = self.runtime.snapshot();
        view.recorded_slots = self.recorded_slots.map(|(_, recorded)| recorded);
        view
    }

    pub(in crate::run) fn observe_received_slots(&mut self, received: ReceivedSlots) {
        self.observe_recorded_slots(received.received_at_us, &received.slots);
    }

    fn observe_recorded_slots(
        &mut self,
        received_at_us: u64,
        slots: &[openut_dongle::decode::SlotStatus; Slot::COUNT],
    ) {
        if self
            .recorded_slots
            .is_none_or(|(at, _)| received_at_us >= at)
        {
            self.recorded_slots =
                Some((received_at_us, slots.iter().any(|slot| slot.flags & 2 != 0)));
        }
    }

    pub(in crate::run) fn take_rf_status_logs(&mut self) -> Vec<RfStatusLog> {
        std::mem::take(&mut self.rf_status_logs)
    }

    fn observe_rf_status(
        &mut self,
        received_at_us: u64,
        slots: [openut_dongle::decode::SlotStatus; Slot::COUNT],
    ) {
        self.observe_recorded_slots(received_at_us, &slots);
        self.rf_status_logs.extend(
            self.rf_status_changes
                .observe(received_at_us / 1_000, slots),
        );
    }

    pub(crate) fn has_attached(&self) -> bool {
        self.runtime.has_attached() || self.runtime.has_inherited_connections()
    }

    pub(in crate::run) fn host_map(&self) -> MapView {
        self.runtime
            .snapshot()
            .host
            .and_then(|slot| self.slots[slot.index()].as_ref())
            .map_or(MapView::Unknown, |observation| observation.map)
    }

    pub(in crate::run) fn batteries(&self) -> [Option<Battery>; Slot::COUNT] {
        let connections = self.runtime.current().connections;
        std::array::from_fn(|index| {
            connections[index]?;
            // Replacement display events wait for the previous connection's
            // unpair receipt. Its row must not display the new occupant's battery.

            if self
                .pairing
                .as_ref()
                .is_some_and(|pairing| pairing.defers_slot(index))
            {
                return None;
            }
            Some(Battery {
                percent: self.slots[index].as_ref()?.battery_percent?,
                charging: None,
            })
        })
    }

    /// The anonymous name of a slot's current occupant, as used in the app log.
    pub(in crate::run) fn log_label(&self, slot: Slot) -> Option<TrackerLabel> {
        self.slots[slot.index()]
            .as_ref()
            .map(|observation| observation.label)
    }

    pub(crate) fn outcome(&mut self, at_ms: u64, send: &Send, outcome: SendOutcome) -> Vec<Output> {
        if let openut_runtime::SendKind::Pairing(intent) = send.kind {
            return self.pairing_input(
                at_ms,
                openut_runtime::pairing::PairingInput::SendOutcome {
                    send: intent,
                    outcome,
                },
            );
        }
        let mut output = self.runtime.outcome(at_ms, send, outcome);
        self.defer_pairing_replacement_events(&mut output);
        output
    }

    fn decode(&mut self, raw: &RawReport) -> (DongleEvent, Option<WifiObservation>) {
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
        received_at_us: u64,
        event: DongleEvent,
        wifi: Option<WifiObservation>,
    ) -> Vec<Output> {
        let at_ms = received_at_us / 1_000;
        if let DongleEvent::RfStatus { slots } = &event {
            self.observe_rf_status(received_at_us, *slots);
        }

        if let DongleEvent::RfStatus { slots } = event {
            self.rf_status = Some(ReceivedSlots {
                received_at_us,
                slots,
            });
            return self.pairing_input(at_ms, openut_runtime::pairing::PairingInput::Slots(slots));
        }
        let tracker = match &event {
            DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. }
            | DongleEvent::Pose { tracker, .. }
            | DongleEvent::OtherTrackerData { tracker, .. } => *tracker,
            _ => return Vec::new(),
        };
        // Route by the endpoint slot estimate and bound identity. The pose report's
        // payload counter cycles independently of either.
        let Some(slot) = self.decoder.slot_hint(tracker).and_then(Slot::new) else {
            return Vec::new();
        };
        let target = Target {
            slot,
            label: tracker,
        };
        let bound = self.slots[slot.index()]
            .as_ref()
            .map(|observation| observation.label);
        if let DongleEvent::Pair { unpaired, .. } = event {
            self.handoff.notice(slot);

            if self.pairing.is_some() {
                return self.pairing_report(at_ms, target, bound, unpaired);
            }
            return if !unpaired {
                self.connect(at_ms, target)
            } else if bound == Some(tracker) {
                self.slots[slot.index()] = None;
                self.runtime.apply(at_ms, Input::Disconnected(slot))
            } else {
                Vec::new()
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

        if self.ignore_pairing_departure(target) {
            return Vec::new();
        }
        let can_attach = matches!(&event, DongleEvent::Text { .. } | DongleEvent::Pose { .. });
        let mut output = match bound {
            Some(label) if label == tracker => Vec::new(),
            None if !departure_notice && can_attach => self.bind(at_ms, target, true),
            _ => return Vec::new(),
        };

        if let Some(observation) = &mut self.slots[slot.index()] {
            observation.last_report_ms = Some(at_ms);
            observation.identity_address = self.decoder.tracker_address(slot.number());
            observation.departed |= departure_notice;
        }
        if departure_notice {
            self.runtime.clear_inherited_host(slot);
        }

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
            DongleEvent::Text { message, .. } => {
                let identity_field = matches!(&message, TrackerMessage::DeviceInfo { .. });
                if let Some(map) = map_status(&message)
                    && let Some(observation) = &mut self.slots[slot.index()]
                {
                    observation.map = map;
                }
                let input = text_input(slot, message);
                // Typed identity inputs count their own field in the runtime.
                if identity_field
                    && !matches!(&input, Some(Input::Serial { .. } | Input::Firmware { .. }))
                {
                    output.extend(self.runtime.apply(at_ms, Input::IdentityField(slot)));
                }
                input
            }
            DongleEvent::Pose { sample, .. } => {
                output.extend(self.observe_pairing_pose(at_ms, slot));
                let status = pose_status(sample.tracking_status);
                if let Some(observation) = &mut self.slots[slot.index()] {
                    if status == PoseStatus::Ok {
                        observation.has_tracked = true;
                    }
                    if let Some(percent) = sample.battery_percent() {
                        observation.battery_percent = Some(percent);
                    }
                }
                Some(Input::Pose { slot, status })
            }
            _ => None,
        };
        if let Some(input) = input {
            if let Some(observation) = &mut self.slots[slot.index()] {
                match &input {
                    Input::Serial { serial, .. } => observation.serial = Some(serial.clone()),
                    Input::Firmware { firmware, .. } => {
                        observation.firmware = Some(firmware.clone())
                    }
                    _ => {}
                }
            }

            output.extend(self.observe_pairing_identity(at_ms, &input));
            output.extend(self.runtime.apply(at_ms, input));
        }

        if departure_notice {
            output.extend(self.observe_pairing_departure(at_ms, target));
        }
        output
    }

    fn connect(&mut self, at_ms: u64, target: Target) -> Vec<Output> {
        self.bind(at_ms, target, false)
    }

    fn bind(&mut self, at_ms: u64, target: Target, attached: bool) -> Vec<Output> {
        let index = target.slot.index();
        let previous = self.runtime.current().connections[index];
        let input = if attached {
            Input::Attached(target)
        } else {
            Input::Connected(target)
        };
        let mut output = self.runtime.apply(at_ms, input);
        if self.slots[index]
            .as_ref()
            .is_none_or(|observation| observation.label != target.label)
            || previous != self.runtime.current().connections[index]
        {
            self.slots[index] = Some(SlotObservation {
                label: target.label,
                early_wifi: None,
                has_tracked: false,
                map: MapView::Unknown,
                battery_percent: None,
                identity_address: None,
                serial: None,
                firmware: None,
                last_report_ms: None,
                departed: false,
                handoff_used: false,

                address: None,
            });
        }

        self.observe_address(target.slot, false);
        if attached {
            let address = self.decoder.tracker_address(target.slot.number());
            if let Some(identity) = self.handoff.take(at_ms, target.slot, address) {
                if let Some(observation) = &mut self.slots[index] {
                    observation.handoff_used = true;
                    observation.serial = Some(identity.serial.clone());
                    observation.firmware = identity.firmware.clone();
                }
                output.extend(self.runtime.apply(
                    at_ms,
                    Input::Serial {
                        slot: target.slot,
                        serial: identity.serial.clone(),
                    },
                ));
                if let Some(firmware) = identity.firmware {
                    output.extend(self.runtime.apply(
                        at_ms,
                        Input::Firmware {
                            slot: target.slot,
                            firmware,
                        },
                    ));
                }
                if let Some(conn) = self.runtime.current().connections[index] {
                    output.extend(self.pairing_input(
                        at_ms,
                        openut_runtime::pairing::PairingInput::Pose {
                            slot: target.slot,
                            conn,
                        },
                    ));

                    output.extend(self.pairing_input(
                        at_ms,
                        openut_runtime::pairing::PairingInput::Serial {
                            slot: target.slot,
                            conn,
                            serial: identity.serial,
                        },
                    ));
                    output.extend(self.runtime.inherit_connection(
                        at_ms,
                        target.slot,
                        conn,
                        identity.host,
                        identity.wifi_connected,
                    ));
                }
            }
        }

        if attached {
            output.extend(self.observe_pairing_attachment(at_ms, target.slot));
        }
        output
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

        self.defer_pairing_replacement_events(output);
    }

    fn suppress_passive_wifi_timeout(&self, output: &mut Vec<Output>) {
        if self.trial {
            return;
        }

        let view = self.runtime.snapshot();
        if view.host.is_some() && view.host == view.inherited_host {
            // Tracking evidence predates the restart. It does not establish
            // that a reconnecting client can obtain the host's Wi-Fi data.
            return;
        }

        // Keep positive tracking evidence through temporary loss within the
        // same host session, including frames before the first host selection.
        output.retain(|item| {
            let Output::Event(Event::HostWifiTimedOut { host }) = item else {
                return true;
            };
            let started_tracking = u8::try_from(host.0)
                .ok()
                .and_then(Slot::new)
                .and_then(|slot| self.slots[slot.index()].as_ref())
                .is_some_and(|observation| observation.has_tracked);
            !started_tracking
        });
    }
}

fn pose_status(value: i8) -> PoseStatus {
    match value {
        2 => PoseStatus::Ok,
        3 => PoseStatus::Lost,
        4 => PoseStatus::RecentlyLost,
        value => PoseStatus::Other(i64::from(value)),
    }
}

fn tracker_map_status(message: &TrackerMessage) -> Option<i64> {
    match *message {
        TrackerMessage::MapStatus { b, .. } => Some(i64::from(b)),
        TrackerMessage::SlamStatus { key: 5, value } => Some(value),
        _ => None,
    }
}

fn map_status(message: &TrackerMessage) -> Option<MapView> {
    // The same tracker can return after a reset without unpairing first.
    if matches!(message, TrackerMessage::Reset) {
        return Some(MapView::Unknown);
    }
    let status = tracker_map_status(message)?;
    Some(match status {
        1 | 4 | 6 => MapView::Ready,
        2 | 5 | 7 | 8 => MapView::Needed,
        _ => MapView::Unknown,
    })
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
        TrackerMessage::Reset => Some(Input::Reset(slot)),
        TrackerMessage::TrackerStatus { subject, code } => Some(Input::TrackerStatus {
            slot,
            own: subject == openut_dongle::decode::TrackerStatusSubject::ThisTracker,
            code,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openut_core::tracker::TrackerKey;

    use super::super::TrackingDisplay;
    use super::*;

    mod battery;
    mod connection;
    mod handoff;
    mod identification;
    mod standby;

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

    pub(super) fn pose(at_ms: u64, slot: u8, identity: u8, sequence: u8, status: u8) -> RawReport {
        let mut payload = [0; 37];
        payload[0] = sequence;
        payload[36] = status;
        data(at_ms, slot, identity, 0x10, &payload)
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

    fn assert_pose_only_attachment(mut adapter: TrackerEvents) {
        let mut display = TrackingDisplay::new();
        let mut trace = adapter.start(0);
        display.apply(0, trace.iter().cloned());
        for at_ms in [1, 2_001, 3_001, 10_001, 11_000, 30_001] {
            for index in 0..3 {
                let output = adapter.report(&pose(at_ms, index, index + 1, 1, 2));
                display.apply(at_ms, output.iter().cloned());
                trace.extend(output);
            }
        }
        assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));
        assert!(!trace.iter().any(|output| matches!(
            output,
            Output::Event(Event::HostAssigned { .. })
                | Output::Log(openut_runtime::RuntimeLog {
                    kind: openut_runtime::LogKind::IdentifyCompleted { .. }
                        | openut_runtime::LogKind::IdentifyStalled { .. },
                    ..
                })
        )));
        assert_eq!(adapter.runtime.next_deadline_ms(), None);
        assert_eq!(
            adapter.runtime.snapshot().slots[..3],
            [openut_runtime::SlotPhase::Attached; 3]
        );
        let model = display.model();
        assert_eq!(model.devices.len(), 3);
        assert!(
            model
                .devices
                .iter()
                .all(|row| !row.host && row.connection == openut_core::state::Connection::Dongle)
        );
        assert!(display.lines().iter().all(|line| !line.contains('★')));
        assert_eq!(
            trace
                .iter()
                .filter(|output| matches!(output,
                    Output::Log(log) if log.kind == openut_runtime::LogKind::Attached
                ))
                .count(),
            3
        );
    }

    #[test]
    fn passive_pose_only_startup_has_three_connected_rows_and_no_shadow_commands() {
        assert_pose_only_attachment(TrackerEvents::new());
    }

    #[test]
    fn trial_pose_only_startup_has_three_connected_rows_and_no_commands() {
        assert_pose_only_attachment(TrackerEvents::trial());
    }

    #[test]
    fn attached_raw_reports_require_a_new_connection_before_initialization() {
        let mut adapter = TrackerEvents::new();
        adapter.start(0);
        for index in 0..3 {
            adapter.report(&pose(1, index, index + 1, 1, 2));
        }
        adapter.report(&text(2, 0, 1, b"NADSsynthetic-serial"));
        adapter.report(&text(3, 0, 1, b"NAV11.2.3"));
        adapter.report(&text(4, 0, 1, b"NAZZ"));
        adapter.report(&text(5, 0, 1, b"WHsynthetic-network,synthetic-key,5975"));
        assert!(adapter.advance_to(11_000).is_empty());
        assert_eq!(adapter.runtime.snapshot().host, None);
        let waiting = adapter.report(&text(11_001, 1, 2, b"WS"));
        assert!(
            !waiting
                .iter()
                .any(|output| matches!(output, Output::Send(_)))
        );
        let previous = adapter.current().connections[0];
        adapter.report(&pair(11_010, 0, 1, false));
        assert_ne!(adapter.current().connections[0], previous);
        let initialized = adapter.report(&text(11_020, 0, 1, b"NAZZ"));
        assert!(adapter.advance_to(12_021).is_empty());
        let commands: Vec<_> = initialized
            .iter()
            .filter_map(|output| match output {
                Output::Send(send) => Some(send),
                _ => None,
            })
            .collect();
        assert_eq!(commands.len(), 8);
        assert!(commands.iter().all(|send| send.target.slot.number() == 0));
        assert!(
            commands
                .iter()
                .any(|send| send.kind == openut_runtime::SendKind::StartClient)
        );
        assert_eq!(adapter.runtime.snapshot().host, None);
        assert!(
            !initialized
                .iter()
                .any(|output| matches!(output, Output::Event(Event::HostWifiObtained { .. }))),
            "a fresh connection must not reuse the attached connection's cached WH"
        );
        let wifi = adapter.report(&text(
            12_030,
            0,
            1,
            b"WHsynthetic-network,synthetic-key,5975",
        ));
        let commands: Vec<_> = wifi
            .iter()
            .filter_map(|output| match output {
                Output::Send(send) => Some((send.target.slot.number(), send.kind)),
                _ => None,
            })
            .collect();
        assert!(commands.is_empty());
        assert_eq!(
            adapter.runtime.snapshot().slots[2],
            openut_runtime::SlotPhase::Attached
        );
    }

    #[test]
    fn unknown_tracker_data_does_not_adopt_a_slot_or_prevent_normal_host_selection() {
        let mut adapter = TrackerEvents::new();
        adapter.start(0);
        assert!(
            adapter
                .report(&data(1, 0, 1, 0x7f, b"synthetic"))
                .is_empty()
        );
        assert!(adapter.current().connections.iter().all(Option::is_none));
        assert!(!adapter.runtime.has_attached());
        adapter.report(&pair(2, 0, 1, false));
        adapter.report(&text(3, 0, 1, b"NAZZ"));
        let started = adapter.advance_to(1_004);
        assert!(started.iter().any(|output| matches!(output,
            Output::Send(send) if send.kind == openut_runtime::SendKind::StartHost
        )));
    }

    #[test]
    fn read_only_start_adds_a_tracker_midstream_and_rejects_stale_slot_messages() {
        let mut adapter = TrackerEvents::new();
        assert_eq!(
            events(&adapter.start(0)),
            [&Event::ServerStarted, &Event::DongleAdded]
        );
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
    fn pose_sequence_wrap_keeps_display_events_with_the_bound_tracker() {
        let mut adapter = TrackerEvents::new();
        adapter.start(0);
        let owner = TrackerKey(2);
        let other = TrackerKey(3);
        assert_eq!(
            events(&adapter.report(&pose(1, 2, 1, 254, 2))),
            [
                &Event::TrackerAdded {
                    tracker: owner,
                    usb: false,
                },
                &Event::Pose {
                    tracker: owner,
                    status: PoseStatus::Ok,
                },
            ]
        );
        adapter.report(&pair(2, 3, 2, false));

        for (at_ms, sequence) in [(3, 255), (6, 0), (9, 1)] {
            assert_eq!(
                events(&adapter.report(&pose(at_ms, 2, 1, sequence, 2))),
                [&Event::Pose {
                    tracker: owner,
                    status: PoseStatus::Ok,
                }]
            );
            assert_eq!(
                events(&adapter.report(&pose(at_ms + 1, 3, 2, sequence, 3))),
                [&Event::Pose {
                    tracker: other,
                    status: PoseStatus::Lost,
                }]
            );
            // An unrelated endpoint with the same slot hint cannot replace the owner.
            assert!(events(&adapter.report(&pose(at_ms + 2, 2, 3, sequence, 4))).is_empty());
        }
    }

    fn before_wifi_host_selection() -> TrackerEvents {
        let mut adapter = TrackerEvents::new();
        adapter.start(0);
        adapter.report(&pair(10, 1, 1, false));
        adapter.report(&text(20, 1, 1, b"NAZZ"));
        adapter.report(&pair(30, 2, 2, false));
        adapter.report(&text(40, 2, 2, b"NAZZ"));
        let early = adapter.report(&text(900, 2, 2, b"WHfixture-wifi,fixture-password,12"));
        assert!(early.is_empty());
        adapter
    }

    #[test]
    fn host_map_uses_the_bound_hosts_latest_recognized_report() {
        let mut adapter = before_wifi_host_selection();
        adapter.report(&text(901, 2, 2, b"MS0,1"));
        assert_eq!(adapter.host_map(), MapView::Unknown);
        adapter.advance_to(1_021);
        assert_eq!(adapter.host_map(), MapView::Ready);

        for (index, (report, expected)) in [
            (b"MS0,4".as_slice(), MapView::Ready),
            (b"MS0,6", MapView::Ready),
            (b"MS1,2", MapView::Needed),
            (b"MS0,5", MapView::Needed),
            (b"MS0,7", MapView::Needed),
            (b"MS0,8", MapView::Needed),
            (b"P61:5,4", MapView::Ready),
            (b"P61:6,2", MapView::Ready),
            (b"MS1,0", MapView::Unknown),
            (b"MS1,3", MapView::Unknown),
            (b"MS1,9", MapView::Unknown),
            (b"MS1,10", MapView::Unknown),
            (b"MS1,-1", MapView::Unknown),
        ]
        .into_iter()
        .enumerate()
        {
            adapter.report(&text(1_022 + index as u64, 2, 2, report));
            assert_eq!(adapter.host_map(), expected, "{report:?}");
        }
    }

    #[test]
    fn map_evidence_follows_host_changes_and_resets_on_reconnection() {
        let mut adapter = before_wifi_host_selection();
        adapter.advance_to(1_021);
        adapter.report(&text(1_022, 2, 2, b"MS0,1"));
        adapter.report(&text(1_023, 1, 1, b"MS0,2"));
        adapter.report(&text(1_024, 2, 3, b"MS0,5"));
        assert_eq!(adapter.host_map(), MapView::Ready);

        adapter.report(&pair(1_025, 2, 2, true));
        assert_eq!(adapter.host_map(), MapView::Needed);
        adapter.report(&pair(1_026, 1, 1, true));
        assert_eq!(adapter.host_map(), MapView::Unknown);

        adapter.report(&pair(1_027, 1, 1, false));
        adapter.report(&text(1_028, 1, 1, b"NAZZ"));
        adapter.advance_to(2_029);
        assert_eq!(adapter.host_map(), MapView::Unknown);
        adapter.report(&text(2_030, 1, 1, b"P61:5,6"));
        assert_eq!(adapter.host_map(), MapView::Ready);
    }

    #[test]
    fn host_reset_hands_over_and_a_returning_clients_map_does_not_replace_the_host_map() {
        let mut adapter = before_wifi_host_selection();
        adapter.advance_to(1_021);
        adapter.report(&text(1_022, 2, 2, b"MS0,6"));
        assert_eq!(adapter.host_map(), MapView::Ready);

        adapter.report(&text(1_023, 2, 3, b"APR"));
        assert_eq!(adapter.host_map(), MapView::Ready);

        adapter.report(&text(1_024, 2, 2, b"APR"));
        assert_eq!(adapter.host_map(), MapView::Unknown);
        adapter.report(&pair(1_025, 2, 2, false));
        adapter.report(&text(1_026, 2, 2, b"NAZZ"));
        assert_eq!(adapter.runtime.snapshot().host, Slot::new(1));
        assert_eq!(adapter.host_map(), MapView::Unknown);

        adapter.report(&text(1_027, 2, 2, b"MS0,6"));
        assert_eq!(adapter.host_map(), MapView::Unknown);
        adapter.report(&text(1_028, 1, 1, b"MS0,6"));
        assert_eq!(adapter.host_map(), MapView::Ready);
    }

    #[test]
    fn coarse_clock_and_raw_input_apply_early_wifi_before_the_host_timeout() {
        let coarse = before_wifi_host_selection().advance_to(7_100);
        let mut fine = before_wifi_host_selection();
        let precise: Vec<_> = (1_000..=7_100)
            .step_by(100)
            .flat_map(|at_ms| fine.advance_to(at_ms))
            .collect();
        let next_report = before_wifi_host_selection().report(&fixture_report(7_100, vec![0xff]));
        assert_eq!(coarse, precise);
        assert_eq!(coarse, next_report);
        assert_eq!(
            events(&coarse),
            [
                &Event::HostAssigned {
                    tracker: TrackerKey(2)
                },
                &Event::HostWifiObtained {
                    host: Some(TrackerKey(2))
                },
            ]
        );
    }

    #[test]
    fn cached_wifi_respects_disconnect_at_the_inclusive_host_selection_deadline() {
        let mut at_deadline = before_wifi_host_selection();
        at_deadline.report(&pair(1_020, 2, 2, true));
        let selected = at_deadline.advance_to(1_021);
        assert_eq!(
            events(&selected),
            [&Event::HostAssigned {
                tracker: TrackerKey(1)
            }]
        );

        let mut after_deadline = before_wifi_host_selection();
        let detached = after_deadline.report(&pair(1_021, 2, 2, true));
        assert_eq!(
            events(&detached),
            [
                &Event::HostAssigned {
                    tracker: TrackerKey(2)
                },
                &Event::HostWifiObtained {
                    host: Some(TrackerKey(2))
                },
                &Event::TrackerRemoved {
                    tracker: TrackerKey(2),
                    usb: false
                },
                &Event::HostAssigned {
                    tracker: TrackerKey(1)
                },
            ]
        );
    }

    #[test]
    fn wifi_seen_before_host_selection_confirms_only_the_selected_connection() {
        let mut adapter = before_wifi_host_selection();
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
        let waiting_client = adapter.advance_to(8_000);
        let sends: Vec<_> = waiting_client
            .iter()
            .filter_map(|output| match output {
                Output::Send(send) => Some((send.target.slot.number(), send.kind, send.reason)),
                _ => None,
            })
            .collect();
        assert_eq!(
            sends,
            [
                (
                    1,
                    openut_runtime::SendKind::Fw2,
                    openut_runtime::SendReason::ClientRelinked
                ),
                (
                    1,
                    openut_runtime::SendKind::StartClient,
                    openut_runtime::SendReason::ClientRelinked
                ),
                (
                    1,
                    openut_runtime::SendKind::DisableAutoSleep,
                    openut_runtime::SendReason::ClientRelinked
                ),
            ]
        );
        assert!(events(&waiting_client).is_empty());
        assert!(waiting_client.iter().any(|output| matches!(output,
            Output::Log(log) if log.kind == openut_runtime::LogKind::ClientRelinked { attempt: 1 }
        )));
        assert!(!waiting_client.iter().any(|output| matches!(output,
            Output::Log(log) if log.kind == openut_runtime::LogKind::HostRestarted
        )));

        adapter.report(&text(8_001, 1, 1, b"WS"));
        assert_eq!(
            events(&adapter.report(&text(8_002, 1, 1, b"WC1"))),
            [&Event::ClientLink {
                tracker: TrackerKey(1),
                connected: true
            },]
        );
        for (sequence, value, status) in [
            (254, 2, PoseStatus::Ok),
            (255, 3, PoseStatus::Lost),
            (0, 4, PoseStatus::RecentlyLost),
        ] {
            assert_eq!(
                events(&adapter.report(&pose(8_003, 1, 1, sequence, value))),
                [&Event::Pose {
                    tracker: TrackerKey(1),
                    status
                },]
            );
        }
        assert!(adapter.advance_to(20_000).is_empty());
    }

    #[test]
    fn brief_tracking_loss_during_passive_attach_does_not_raise_r1() {
        let mut adapter = TrackerEvents::new();
        let mut display = TrackingDisplay::new();
        display.apply(0, adapter.start(0));
        assert!(
            display
                .apply(0, adapter.report(&pose(0, 1, 1, 253, 2)))
                .is_empty()
        );
        assert_eq!(display.lines(), ["VIVE Ultimate Tracker 接続済み"]);

        // Attached trackers have no identity or Wi-Fi deadline and no host star.
        for at_ms in [3_001, 6_001] {
            assert!(display.apply(at_ms, adapter.advance_to(at_ms)).is_empty());
        }
        for (at_ms, sequence, status, expected) in [
            (8_900, 254, 2, "VIVE Ultimate Tracker 接続済み"),
            (9_000, 255, 3, "VIVE Ultimate Tracker 同期中"),
            (9_100, 0, 4, "VIVE Ultimate Tracker 同期中"),
            (9_200, 1, 3, "VIVE Ultimate Tracker 同期中"),
            (9_300, 2, 2, "VIVE Ultimate Tracker 接続済み"),
        ] {
            let output = adapter.report(&pose(at_ms, 1, 1, sequence, status));
            assert!(
                !events(&output)
                    .iter()
                    .any(|event| matches!(event, Event::HostWifiTimedOut { .. }))
            );
            assert!(display.apply(at_ms, output).is_empty());
            assert_eq!(display.lines(), [expected]);
        }
    }

    #[test]
    fn only_positive_tracking_by_the_host_connection_masks_a_timeout() {
        for (pose_slot, status, expect_timeout) in [(1, 2, false), (1, 3, true), (2, 2, true)] {
            let mut adapter = TrackerEvents::new();
            adapter.start(0);
            adapter.report(&pair(100, 1, 1, false));
            adapter.report(&text(200, 1, 1, b"NAZZ"));
            adapter.advance_to(1_201);
            adapter.report(&pose(2_000, pose_slot, pose_slot, 72, status));

            let timeout = Event::HostWifiTimedOut {
                host: TrackerKey(1),
            };
            assert_eq!(
                events(&adapter.advance_to(12_201)).contains(&&timeout),
                expect_timeout
            );
        }
    }

    #[test]
    fn a_trial_wifi_timeout_is_kept_even_after_a_healthy_pose() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(100, 1, 1, false));
        adapter.report(&text(200, 1, 1, b"NAZZ"));
        adapter.report(&pose(2_000, 1, 1, 255, 2));
        assert!(
            events(&adapter.advance_to(12_201)).contains(&&Event::HostWifiTimedOut {
                host: TrackerKey(1),
            })
        );
    }

    #[test]
    fn disconnect_and_slot_replacement_clear_tracking_evidence() {
        let timeout = Event::HostWifiTimedOut {
            host: TrackerKey(1),
        };
        for reconnect_same_identity in [false, true] {
            let mut adapter = TrackerEvents::new();
            adapter.start(0);
            adapter.report(&pose(0, 1, 1, 149, 2));
            let identity = if reconnect_same_identity {
                let outputs = adapter.report(&pair(9_001, 1, 1, true));
                assert!(!events(&outputs).contains(&&timeout));
                1
            } else {
                2
            };
            let outputs = adapter.report(&pair(9_002, 1, identity, false));
            assert!(!events(&outputs).contains(&&timeout));
            adapter.report(&text(9_020, 1, identity, b"NAZZ"));

            assert!(!events(&adapter.advance_to(21_020)).contains(&&timeout));
            assert!(events(&adapter.advance_to(21_021)).contains(&&timeout));
        }
    }

    #[test]
    fn promoted_host_needs_its_own_tracking_evidence_to_suppress_r1() {
        for tracks_as_host in [false, true] {
            let mut adapter = TrackerEvents::new();
            let mut display = TrackingDisplay::new();
            display.apply(0, adapter.start(0));
            for raw in [
                pair(10, 1, 1, false),
                text(20, 1, 1, b"NAZZ"),
                text(1_050, 1, 1, b"WHfixture-wifi,fixture-password,12"),
                pair(1_070, 2, 2, false),
                text(1_075, 2, 2, b"NADSsynthetic-client-1002"),
                text(1_080, 2, 2, b"NAZZ"),
                text(1_100, 2, 2, b"WS"),
                text(1_200, 2, 2, b"WC1"),
                pose(1_250, 2, 2, 84, 2),
            ] {
                assert!(
                    display
                        .apply(raw.mono_us / 1_000, adapter.report(&raw))
                        .is_empty()
                );
            }
            assert!(
                display
                    .lines()
                    .iter()
                    .any(|row| row == "VIVE Ultimate Tracker（…1002） 接続済み")
            );

            let promoted = adapter.report(&pair(2_000, 1, 1, true));
            let new_host = TrackerKey(2);
            assert!(events(&promoted).contains(&&Event::HostAssigned { tracker: new_host }));
            assert!(display.apply(2_000, promoted).is_empty());
            assert!(display.apply(5_001, adapter.advance_to(5_001)).is_empty());
            if tracks_as_host {
                let tracked = adapter.report(&pose(12_900, 2, 2, 201, 2));
                assert!(display.apply(12_900, tracked).is_empty());
            }
            assert!(display.apply(13_000, adapter.advance_to(13_000)).is_empty());

            let final_wait = adapter.advance_to(13_001);
            let notices = display.apply(13_001, final_wait);
            if tracks_as_host {
                assert!(notices.is_empty());
                assert_eq!(
                    display.lines(),
                    ["★ VIVE Ultimate Tracker（…1002） 接続済み"]
                );
            } else {
                assert_eq!(
                    notices,
                    [
                        "トラッキングが始まりません。トラッカー（…1002）の電源だけを入れ直してください。"
                    ],
                );
                assert_eq!(display.lines(), ["★ VIVE Ultimate Tracker（…1002） 異常"]);
            }
            assert!(display.apply(13_002, adapter.advance_to(13_002)).is_empty());
        }
    }
}
