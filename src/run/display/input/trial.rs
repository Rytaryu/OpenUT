use std::cell::RefCell;

use openut_command::{
    AssemblyError, CameraRate, FwStage, Report, TrackerAddress, TrackerCommand, TrackingRole,
    WifiSecret as CommandWifi, tracker_builder,
};
use openut_core::event::PoseStatus;
use openut_dongle::decode::{DongleEvent, TrackerMessage, WifiSecret};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_runtime::setup::{MapReport, SetupConnection, SetupInput};
use openut_runtime::{Config, Output, Send, SendKind, Slot};
use openut_space::Quat;

use super::{TrackerEvents, pose_status, tracker_map_status};

/// The runtime keeps the observation while the trial path can discard its private fields.
#[derive(Default)]
pub(super) struct WifiObservation(RefCell<Option<WifiSecret>>);

impl WifiObservation {
    pub(super) fn new(secret: WifiSecret) -> Self {
        Self(RefCell::new(Some(secret)))
    }

    fn forget(&self) {
        *self.0.borrow_mut() = None;
    }
}

impl TrackerEvents {
    /// Keep manual power addressing independent of tracking's private Wi-Fi data.
    #[cfg(any(windows, test))]
    pub(crate) fn with_features(mut config: Config, features: openut_command::FeatureSet) -> Self {
        config.host_query_available = features.contains(openut_command::Operation::Tracking)
            && features.contains(openut_command::Operation::HostWifiQuery);
        let mut adapter = if features.contains(openut_command::Operation::Tracking) {
            Self::trial_with_config(config)
        } else {
            Self::with_config(config)
        };
        adapter.power_addresses = features.contains(openut_command::Operation::Power);
        adapter
    }

    #[cfg(test)]
    pub(crate) fn trial() -> Self {
        Self::trial_with_config(Config::default())
    }

    pub(crate) fn trial_with_config(config: Config) -> Self {
        let mut adapter = Self::with_runtime(config);
        adapter.trial = true;
        adapter
    }

    pub(crate) fn downgrade(&mut self) {
        self.trial = false;
        self.power_addresses = false;
        self.runtime.set_host_query_available(false);
        self.runtime.disable_standby_restart();
        if let Some(wifi) = self.runtime.host_wifi() {
            wifi.forget();
        }
        for observation in self.slots.iter_mut().flatten() {
            observation.address = None;
            if let Some(wifi) = &observation.early_wifi {
                wifi.forget();
            }
        }
    }

    pub(super) fn observe_address(&mut self, slot: Slot, departure_notice: bool) {
        if (self.trial || self.power_addresses)
            && let Some(observation) = &mut self.slots[slot.index()]
        {
            // Called only for a report accepted for this connection. The decoder's
            // latest address by slot alone can belong to another anonymous label.
            observation.address = if departure_notice {
                None
            } else {
                self.decoder.tracker_address(slot.number())
            };
        }
    }

    /// Decode once and associate the setup measurement with the accepted connection.
    pub(crate) fn report_with_setup(
        &mut self,
        raw: &RawReport,
    ) -> (Vec<Output>, Option<SetupInput>, Option<SetupInput>) {
        let (outputs, observation) = self.report_observing(raw, setup_observation);
        let mut button_input = None;
        let setup_input = observation.and_then(|(tracker, measurement)| {
            let slot = self.decoder.slot_hint(tracker).and_then(Slot::new)?;
            let connection = self.runtime.setup_connection(slot)?;
            (connection.target.label == tracker).then(|| match measurement {
                SetupObservation::Pose(status, orientation, button) => {
                    button_input = button.map(|pressed| SetupInput::ButtonState {
                        connection,
                        pressed,
                    });
                    SetupInput::Pose {
                        connection,
                        status,
                        orientation,
                    }
                }
                SetupObservation::Map(report) => SetupInput::Map { connection, report },
                SetupObservation::MapQuality(values) => {
                    SetupInput::MapQuality { connection, values }
                }
                SetupObservation::UnknownNotice { kind, digits } => SetupInput::UnknownNotice {
                    connection,
                    kind,
                    digits,
                },
                SetupObservation::TrackerStatus { own, code } => SetupInput::TrackerStatus {
                    connection,
                    own,
                    code,
                },
            })
        });
        (outputs, setup_input, button_input)
    }

    pub(crate) fn setup_connections(&self) -> [Option<SetupConnection>; Slot::COUNT] {
        std::array::from_fn(|index| {
            let slot = Slot::new(u8::try_from(index).ok()?)?;
            self.runtime.setup_connection(slot)
        })
    }

    pub(crate) fn setup_current_host(&self) -> Option<SetupConnection> {
        self.runtime.setup_connection(self.runtime.snapshot().host?)
    }

    pub(crate) fn power_identified(&self, connection: SetupConnection) -> bool {
        self.runtime.setup_connection(connection.target.slot) == Some(connection)
            && self.runtime.is_identified(connection.target.slot)
    }

    /// Only resolve an address for the same connection while sending is authorized.
    pub(crate) fn setup_address(&self, connection: SetupConnection) -> Option<TrackerAddress> {
        if !self.trial {
            return None;
        }
        self.connection_address(connection)
    }

    pub(crate) fn power_address(&self, connection: SetupConnection) -> Option<TrackerAddress> {
        if !self.trial && !self.power_addresses {
            return None;
        }
        self.connection_address(connection)
    }

    fn connection_address(&self, connection: SetupConnection) -> Option<TrackerAddress> {
        let slot = connection.target.slot;
        if self.runtime.setup_connection(slot) != Some(connection) {
            return None;
        }
        let observation = self.slots[slot.index()].as_ref()?;
        Some(TrackerAddress::from_bytes(*observation.address?.as_bytes()))
    }

    pub(crate) fn setup_select_host(
        &mut self,
        at_ms: u64,
        connection: SetupConnection,
    ) -> Vec<Output> {
        if !self.trial || self.runtime.setup_connection(connection.target.slot) != Some(connection)
        {
            return Vec::new();
        }
        let previous_host = self.runtime.snapshot().host;
        let mut outputs = self.runtime.select_setup_host(at_ms, connection);
        self.clear_tracking_on_host_change(previous_host);
        self.observe_output(at_ms, &mut outputs);
        outputs
    }

    pub(crate) fn setup_prepare_host(
        &mut self,
        at_ms: u64,
        connection: SetupConnection,
    ) -> Vec<Output> {
        if self.trial {
            self.runtime.prepare_setup_host(at_ms, connection);
        }
        Vec::new()
    }

    pub(crate) fn setup_control(
        &mut self,
        at_ms: u64,
        connection: Option<SetupConnection>,
    ) -> Vec<Output> {
        if !self.trial {
            return Vec::new();
        }
        let mut outputs = self.runtime.set_setup_control(at_ms, connection);
        self.observe_output(at_ms, &mut outputs);
        self.suppress_passive_wifi_timeout(&mut outputs);
        outputs
    }

    pub(crate) fn setup_release_host(&mut self, at_ms: u64) -> Vec<Output> {
        let previous_host = self.runtime.snapshot().host;
        let mut outputs = self.runtime.release_setup_host(at_ms);
        self.clear_tracking_on_host_change(previous_host);
        self.observe_output(at_ms, &mut outputs);
        self.suppress_passive_wifi_timeout(&mut outputs);
        outputs
    }

    /// Builds reports just before handing them to the guarded sender.
    pub(crate) fn assemble(
        &self,
        send: Send,
        unix_s: u64,
        camera_rate: CameraRate,
        wifi_country: [u8; 2],
    ) -> Result<Vec<Report>, AssemblyError> {
        if let SendKind::Pairing(intent) = send.kind {
            return (self.pairing_send_allowed() && self.runtime.pairing().is_current(&intent))
                .then(|| intent.build())
                .flatten()
                .map(|report| vec![report])
                .ok_or(AssemblyError::Unavailable);
        }
        if !self.trial || !self.runtime.is_current(&send) {
            return Err(AssemblyError::Unavailable);
        }
        let target = send.target;
        let observation = self.slots[target.slot.index()]
            .as_ref()
            .ok_or(AssemblyError::Unavailable)?;
        if observation.label != target.label {
            return Err(AssemblyError::Unavailable);
        }
        let target_address = TrackerAddress::from_bytes(
            *observation
                .address
                .ok_or(AssemblyError::Unavailable)?
                .as_bytes(),
        );
        let builder = tracker_builder(send.id()).ok_or(AssemblyError::Unavailable)?;
        let command = match send.kind {
            SendKind::Pairing(_) => return Err(AssemblyError::Unavailable),
            SendKind::AssignNumber => TrackerCommand::AssignNumber(target.slot.number()),
            SendKind::Atw => TrackerCommand::Atw,
            SendKind::CameraRate => TrackerCommand::CameraRate(camera_rate),
            SendKind::SyncClock => TrackerCommand::SyncClock(unix_s),
            SendKind::WifiCountry => TrackerCommand::WifiCountry(wifi_country),
            SendKind::Fw2 => TrackerCommand::FwStage(FwStage::BeforeTracking),
            SendKind::StartHost => TrackerCommand::TrackingMode(TrackingRole::Host),
            SendKind::StartClient => TrackerCommand::TrackingMode(TrackingRole::Client),
            SendKind::DisableAutoSleep => TrackerCommand::DisableAutoSleep,
            SendKind::Fw1 => TrackerCommand::FwStage(FwStage::AfterWifi),
            SendKind::WifiHandover => TrackerCommand::WifiHandover,
            SendKind::QueryHostWifi => TrackerCommand::HostWifiQuery,
            SendKind::ShareWifi => {
                let source = self
                    .runtime
                    .host_wifi()
                    .ok_or(AssemblyError::Unavailable)?
                    .0
                    .borrow();
                let wifi =
                    explicit_wifi_fields(source.as_ref().ok_or(AssemblyError::Unavailable)?)?;
                return builder.build(target_address, TrackerCommand::Wifi(&wifi));
            }
            SendKind::Setup(_) | SendKind::Power(_) | SendKind::Wake(_) => {
                return Err(AssemblyError::Unavailable);
            }
        };
        builder.build(target_address, command)
    }
}

enum SetupObservation {
    Pose(PoseStatus, Option<Quat>, Option<bool>),
    Map(MapReport),
    MapQuality([u8; 8]),
    UnknownNotice { kind: u16, digits: u8 },
    TrackerStatus { own: bool, code: u16 },
}

fn setup_observation(event: &DongleEvent) -> Option<(TrackerLabel, SetupObservation)> {
    match event {
        DongleEvent::Pose { tracker, sample } => {
            let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
            Some((
                *tracker,
                SetupObservation::Pose(
                    pose_status(sample.tracking_status),
                    Quat::new(w, x, y, z).normalized(),
                    sample.power_button_pressed(),
                ),
            ))
        }
        DongleEvent::Text { tracker, message } => {
            if let TrackerMessage::MapQuality { values } = message {
                return Some((*tracker, SetupObservation::MapQuality(*values)));
            }
            if let TrackerMessage::TrackerStatus { subject, code } = message {
                return Some((
                    *tracker,
                    SetupObservation::TrackerStatus {
                        own: *subject == openut_dongle::decode::TrackerStatusSubject::ThisTracker,
                        code: *code,
                    },
                ));
            }
            if let TrackerMessage::Unknown { prefix } = message
                && (3..=4).contains(&prefix.len())
                && let Some(digits) = prefix.strip_prefix('p')
                && digits.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Some((
                    *tracker,
                    SetupObservation::UnknownNotice {
                        kind: digits.parse().ok()?,
                        digits: u8::try_from(digits.len()).ok()?,
                    },
                ));
            }
            let status = u8::try_from(tracker_map_status(message)?)
                .ok()
                .filter(|status| *status <= 10)?;
            Some((*tracker, SetupObservation::Map(MapReport::Status(status))))
        }
        _ => None,
    }
}

fn explicit_wifi_fields(source: &WifiSecret) -> Result<CommandWifi<'_>, AssemblyError> {
    let mut fields = source.fields();
    let network = fields.next().ok_or(AssemblyError::WifiFieldCount)?;
    let password = fields.next().ok_or(AssemblyError::WifiFieldCount)?;
    let frequency = fields.next().ok_or(AssemblyError::WifiFieldCount)?;
    if fields.next().is_some() {
        return Err(AssemblyError::WifiFieldCount);
    }
    if !network
        .bytes()
        .chain(password.bytes())
        .all(|byte| byte.is_ascii_graphic() || byte == b' ')
    {
        return Err(AssemblyError::WifiText);
    }
    if !(14..=26).contains(&network.len()) {
        return Err(AssemblyError::WifiNameLength);
    }
    if password.is_empty() || password.len() > 13 {
        return Err(AssemblyError::WifiPasswordLength);
    }
    if frequency.is_empty() || !frequency.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(AssemblyError::WifiFrequency);
    }
    let frequency = frequency
        .parse()
        .map_err(|_| AssemblyError::WifiFrequency)?;
    // D-155: trial-only provisional interpretation of U-23. ASCII validation
    // precedes the byte split; no raw field or its length enters diagnostics.
    let (prefix, suffix) = network.split_at(13);
    Ok(CommandWifi::new(frequency, prefix, suffix, password))
}

#[cfg(test)]
mod tests {
    use openut_core::event::Event;
    use openut_core::tracker::TrackerKey;
    use openut_runtime::Output;

    use super::super::tests::{pair, pose, text};
    use super::*;

    fn compile(input: &TrackerEvents, send: Send) -> Option<Vec<Report>> {
        input
            .assemble(send, 1_800_000_000, CameraRate::Hz60, *b"JP")
            .ok()
    }

    fn payload(report: &Report) -> &[u8] {
        let bytes = report.as_bytes_for_transport();
        &bytes[12..12 + usize::from(bytes[11])]
    }

    fn wifi_reports(body: &str) -> Result<Vec<Report>, AssemblyError> {
        let raw = text(0, 0, 1, format!("WH{body}").as_bytes());
        let secret = openut_dongle::decode::Decoder::default()
            .decode_with_secrets(&raw.bytes)
            .wifi_secret
            .expect("printable synthetic WH");
        let wifi = explicit_wifi_fields(&secret)?;
        tracker_builder(openut_command::CommandId::Tc12)
            .unwrap()
            .build(
                TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                TrackerCommand::Wifi(&wifi),
            )
    }

    #[test]
    fn three_field_wifi_splits_only_supported_name_lengths() {
        for length in [14, 15, 26] {
            let name = "N".repeat(length);
            let password = "P".repeat(13);
            let reports = wifi_reports(&format!("{name},{password},5975")).unwrap();
            assert_eq!(reports.len(), 4);
            assert_eq!(payload(&reports[0]), b"Wf5975");
            assert_eq!(
                payload(&reports[1]),
                format!("Ws{}", &name[..13]).as_bytes()
            );
            assert_eq!(
                payload(&reports[2]),
                format!("Wt{}", &name[13..]).as_bytes()
            );
            assert_eq!(payload(&reports[3]), format!("Wp{password}").as_bytes());
            assert!(
                reports
                    .iter()
                    .all(|report| format!("{report:?}") == "Report(<redacted>)")
            );
        }
    }

    #[test]
    fn rejected_wifi_shapes_have_static_reasons_without_values_or_lengths() {
        let name = "ABCDEFGHIJKLMNO";
        let cases = [
            (format!("{name},SECRET"), AssemblyError::WifiFieldCount),
            (
                format!("{name},SECRET,5975,07"),
                AssemblyError::WifiFieldCount,
            ),
            (
                format!("{},SECRET,5975", "N".repeat(13)),
                AssemblyError::WifiNameLength,
            ),
            (
                format!("{},SECRET,5975", "N".repeat(27)),
                AssemblyError::WifiNameLength,
            ),
            (
                format!("{name},{},5975", "P".repeat(14)),
                AssemblyError::WifiPasswordLength,
            ),
            (format!("{name},,5975"), AssemblyError::WifiPasswordLength),
            (format!("{name},SECRET,"), AssemblyError::WifiFrequency),
            (format!("{name},SECRET,59x5"), AssemblyError::WifiFrequency),
            (format!("{name},SECRET,65536"), AssemblyError::WifiFrequency),
        ];
        for (body, expected) in cases {
            let error = wifi_reports(&body).unwrap_err();
            assert_eq!(error, expected);
            let diagnostic = format!("{error:?}: {error}");
            assert!(!diagnostic.bytes().any(|byte| byte.is_ascii_digit()));
            for field in body.split(',').filter(|field| !field.is_empty()) {
                assert!(!diagnostic.contains(field));
            }
        }
    }

    #[test]
    fn non_ascii_or_control_wifi_never_reaches_the_byte_split() {
        for body in [
            "WHABCDEFGHIJKLéNO,SECRET,5975",
            "WHABCDEFGHIJKLMNO,SEC\nRET,5975",
            "WHABCDEFGHIJKLMNO,SECRET,5975\0",
        ] {
            let raw = text(0, 0, 1, body.as_bytes());
            assert!(
                openut_dongle::decode::Decoder::default()
                    .decode_with_secrets(&raw.bytes)
                    .wifi_secret
                    .is_none()
            );
        }
    }

    fn sends(outputs: Vec<Output>) -> impl Iterator<Item = Send> {
        outputs.into_iter().filter_map(|output| match output {
            Output::Send(send) => Some(send),
            _ => None,
        })
    }

    fn inherited_for_query(features: openut_command::FeatureSet) -> TrackerEvents {
        let mut adapter = TrackerEvents::with_features(
            Config {
                // Startup feature selection must override a caller-provided grant.
                host_query_available: true,
                ..Config::default()
            },
            features,
        );
        adapter.start(0);
        for slot in 0..2 {
            adapter.report(&pose(100, slot, slot + 1, 1, 2));
            let slot = Slot::new(slot).unwrap();
            let conn = adapter.current().connections[slot.index()].unwrap();
            assert!(
                adapter
                    .runtime
                    .inherit_connection(100, slot, conn, slot.number() == 0, true)
                    .is_empty()
            );
        }
        adapter
    }

    #[test]
    fn host_query_requires_both_tracking_and_the_dedicated_feature() {
        use openut_command::{FeatureSet, Operation};
        for operations in [
            &[][..],
            &[Operation::Tracking][..],
            &[Operation::HostWifiQuery][..],
        ] {
            let mut adapter = inherited_for_query(FeatureSet::all().restricted_to(operations));
            let output = adapter.report(&text(500, 1, 2, b"WS"));
            assert!(
                output
                    .iter()
                    .all(|output| !matches!(output, Output::Send(_)))
            );
            assert!(output.iter().any(|output| matches!(
                output,
                Output::Event(Event::HostWifiTimedOut {
                    host: TrackerKey(0)
                })
            )));
        }
        let mut adapter = inherited_for_query(FeatureSet::all());
        let query: Vec<_> = sends(adapter.report(&text(500, 1, 2, b"WS"))).collect();
        assert_eq!(query.len(), 2);
        let commands: Vec<_> = query
            .into_iter()
            .map(|send| payload(&compile(&adapter, send).unwrap()[0]).to_vec())
            .collect();
        assert_eq!(commands, [b"FW2".to_vec(), b"WH".to_vec()]);
    }

    #[test]
    fn passive_tracking_evidence_does_not_hide_inherited_host_query_failure() {
        let mut adapter = inherited_for_query(openut_command::FeatureSet::none());
        assert!(!adapter.trial);
        assert!(adapter.slots[0].as_ref().unwrap().has_tracked);
        let output = adapter.report(&text(500, 1, 2, b"WS"));
        assert!(output.iter().any(|output| matches!(
            output,
            Output::Event(Event::HostWifiTimedOut {
                host: TrackerKey(0)
            })
        )));
    }

    #[test]
    fn downgrading_before_a_query_revokes_the_runtime_feature_grant() {
        let mut adapter = inherited_for_query(openut_command::FeatureSet::all());
        adapter.downgrade();
        let output = adapter.report(&text(500, 1, 2, b"WS"));
        assert!(
            output
                .iter()
                .all(|output| !matches!(output, Output::Send(_)))
        );
        assert!(output.iter().any(|output| matches!(
            output,
            Output::Event(Event::HostWifiTimedOut {
                host: TrackerKey(0)
            })
        )));
    }

    #[test]
    fn power_only_addresses_do_not_enable_tracking_setup_or_private_wifi() {
        let features =
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Power]);
        let mut adapter = TrackerEvents::with_features(Config::default(), features);
        let mut outputs = adapter.start(0);
        outputs.extend(adapter.report(&pair(1, 2, 1, false)));
        outputs.extend(adapter.report(&text(1, 2, 1, b"2NAZZ")));
        let first = adapter.setup_connections()[2].unwrap();
        assert!(adapter.power_address(first).is_some());
        assert!(adapter.setup_address(first).is_none());
        assert!(adapter.setup_select_host(1, first).is_empty());
        assert!(adapter.setup_prepare_host(1, first).is_empty());
        adapter.enable_pairing();
        assert!(!adapter.pairing_send_allowed());
        outputs.extend(adapter.advance_tracking_to(1_002));
        let automatic: Vec<_> = sends(outputs).collect();
        assert!(!automatic.is_empty());
        assert!(
            automatic
                .into_iter()
                .all(|send| compile(&adapter, send).is_none())
        );

        let (_, wifi) = adapter.decode(&text(1_003, 2, 1, b"WHsynthetic-name,synthetic-pass,5975"));
        assert!(wifi.expect("passive Wi-Fi presence").0.borrow().is_none());

        adapter.report(&pair(1_004, 2, 1, true));
        assert!(adapter.power_address(first).is_none());
        adapter.report(&pair(1_005, 2, 1, false));
        adapter.report(&text(1_006, 2, 1, b"2NAZZ"));
        let second = adapter.setup_connections()[2].unwrap();
        assert_ne!(second.conn, first.conn);
        assert!(adapter.power_address(first).is_none());
        assert!(adapter.power_address(second).is_some());
        assert!(adapter.setup_address(second).is_none());

        adapter.downgrade();
        assert!(adapter.power_address(second).is_none());
        adapter.report(&text(1_007, 2, 1, b"2NAZZ"));
        assert!(adapter.power_address(second).is_none());

        let mut passive =
            TrackerEvents::with_features(Config::default(), openut_command::FeatureSet::none());
        passive.start(0);
        passive.report(&pair(1, 2, 1, false));
        passive.report(&text(1, 2, 1, b"2NAZZ"));
        assert!(
            passive
                .power_address(passive.setup_connections()[2].unwrap())
                .is_none()
        );
    }

    #[test]
    fn setup_reads_only_known_reports_from_the_current_connection() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        let mut sample = pose(10, 2, 1, 14, 2);
        // Half-precision unit w in the raw pose quaternion.
        sample.bytes[32..34].copy_from_slice(&0x3c00_u16.to_le_bytes());
        let (_, observation, _) = adapter.report_with_setup(&sample);
        let first = adapter.setup_connections()[2].unwrap();
        assert_eq!(
            observation,
            Some(SetupInput::Pose {
                connection: first,
                status: PoseStatus::Ok,
                orientation: Some(Quat::IDENTITY),
            }),
        );
        assert!(adapter.setup_address(first).is_some());

        for unverified in [b"P61:6,1".as_slice(), b"LS0,1", b"MS0,11"] {
            assert_eq!(
                adapter.report_with_setup(&text(11, 2, 1, unverified)).1,
                None,
            );
        }
        assert_eq!(
            adapter.report_with_setup(&text(12, 2, 1, b"MS0,4")).1,
            Some(SetupInput::Map {
                connection: first,
                report: MapReport::Status(4),
            }),
        );
        assert_eq!(
            adapter.report_with_setup(&text(12, 2, 1, b"P61:5,2")).1,
            Some(SetupInput::Map {
                connection: first,
                report: MapReport::Status(2),
            }),
        );
        assert_eq!(adapter.report_with_setup(&pose(13, 2, 3, 15, 2)).1, None);

        adapter.report(&pair(14, 2, 1, true));
        assert!(adapter.setup_connections()[2].is_none());
        assert!(adapter.setup_address(first).is_none());
        adapter.report(&pair(15, 2, 1, false));
        let second = adapter.setup_connections()[2].unwrap();
        assert_eq!(second.target, first.target);
        assert_ne!(second.conn, first.conn);
        assert!(adapter.setup_prepare_host(16, first).is_empty());
        assert!(adapter.setup_select_host(16, first).is_empty());
        assert!(adapter.setup_address(first).is_none());
        assert!(adapter.setup_current_host().is_none());
        assert!(adapter.setup_address(second).is_some());
        adapter.downgrade();
        assert!(adapter.setup_address(second).is_none());
        assert!(adapter.setup_prepare_host(17, second).is_empty());
        assert!(adapter.setup_select_host(17, second).is_empty());
    }

    #[test]
    fn setup_unknown_notices_keep_only_the_kind_and_current_connection() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(1, 2, 1, false));
        let first = adapter.setup_connections()[2].unwrap();
        for (at_ms, payload, kind, digits) in [
            (2, b"p83:17,29".as_slice(), 83, 2),
            (3, b"2p94:synthetic-private-value".as_slice(), 94, 2),
            (4, b"p100:synthetic-private-value".as_slice(), 100, 3),
            (4, b"p083:synthetic-private-value".as_slice(), 83, 3),
            (4, b"p00:synthetic-private-value".as_slice(), 0, 2),
        ] {
            let (_, notice, button) = adapter.report_with_setup(&text(at_ms, 2, 1, payload));
            assert_eq!(
                notice,
                Some(SetupInput::UnknownNotice {
                    connection: first,
                    kind,
                    digits,
                })
            );
            assert_eq!(button, None);
            assert!(!format!("{notice:?}").contains("synthetic-private-value"));
        }
        for payload in [
            b"P83:synthetic-private-value".as_slice(),
            b"p8:synthetic-private-value",
            b"p1000:synthetic-private-value",
            b"p83synthetic-alias",
            b"p831",
        ] {
            assert_eq!(adapter.report_with_setup(&text(5, 2, 1, payload)).1, None);
        }
        // A report from another identity cannot borrow an occupied slot's connection.
        assert_eq!(
            adapter.report_with_setup(&text(6, 2, 3, b"p83:17,29")).1,
            None
        );
        adapter.report(&pair(7, 2, 1, true));
        adapter.report(&pair(8, 2, 3, false));
        let second = adapter.setup_connections()[2].unwrap();
        assert_ne!(second.conn, first.conn);
        assert_eq!(
            adapter.report_with_setup(&text(9, 2, 1, b"p94:17,29")).1,
            None
        );
        assert_eq!(
            adapter.report_with_setup(&text(10, 2, 3, b"p94:17,29")).1,
            Some(SetupInput::UnknownNotice {
                connection: second,
                kind: 94,
                digits: 2,
            }),
        );
    }

    #[test]
    fn map_quality_observations_are_bound_to_the_accepted_current_identity() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(1, 2, 1, false));
        let first = adapter.setup_connections()[2].unwrap();
        assert_eq!(
            adapter
                .report_with_setup(&text(2, 2, 1, b"p94:0:0:FFFFFFFF"))
                .1,
            Some(SetupInput::MapQuality {
                connection: first,
                values: [70; 8]
            })
        );
        assert_eq!(
            adapter
                .report_with_setup(&text(3, 2, 3, b"p94:0:0:FFFFFFFF"))
                .1,
            None
        );
        adapter.report(&pair(4, 2, 1, true));
        adapter.report(&pair(5, 2, 3, false));
        let second = adapter.setup_connections()[2].unwrap();
        assert_ne!(first.conn, second.conn);
        assert_eq!(
            adapter
                .report_with_setup(&text(6, 2, 1, b"p94:0:0:FFFFFFFF"))
                .1,
            None
        );
        assert_eq!(
            adapter
                .report_with_setup(&text(7, 2, 3, b"p94:0:0:FFFFFFFF"))
                .1,
            Some(SetupInput::MapQuality {
                connection: second,
                values: [70; 8]
            })
        );
    }

    #[test]
    fn setup_tracker_status_reports_keep_no_subject_identifier() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(1, 2, 1, false));
        let connection = adapter.setup_connections()[2].unwrap();
        for (payload, own, code) in [
            (b"p83:0:0".as_slice(), true, 0),
            (b"p83:0:8".as_slice(), true, 8),
            (b"p83:0:11".as_slice(), true, 11),
            (b"p83:777:11".as_slice(), false, 11),
            (b"p83:777:5".as_slice(), false, 5),
        ] {
            let (_, input, button) = adapter.report_with_setup(&text(2, 2, 1, payload));
            assert_eq!(
                input,
                Some(SetupInput::TrackerStatus {
                    connection,
                    own,
                    code
                })
            );
            assert_eq!(button, None);
            assert!(!format!("{input:?}").contains("777"));
        }
        // A different sender cannot reuse this occupied slot's connection.
        assert!(
            adapter
                .report_with_setup(&text(3, 2, 3, b"p83:0:11"))
                .1
                .is_none()
        );
    }

    #[test]
    fn setup_host_retires_old_role_intents_and_restarts_only_the_previous_host() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(1, 0, 1, false));
        adapter.report(&text(2, 0, 1, b"NAZZ"));
        adapter.report(&pair(3, 2, 2, false));
        adapter.report(&text(4, 2, 2, b"NAZZ"));
        let stale: Vec<_> = sends(adapter.advance_to(1_005)).collect();
        let previous = adapter.setup_current_host().unwrap();
        let selected = adapter.setup_connections()[2].unwrap();
        assert_eq!(previous.target.slot.number(), 0);

        assert!(adapter.setup_prepare_host(1_006, selected).is_empty());
        assert_eq!(adapter.setup_current_host(), Some(previous));
        assert!(adapter.setup_release_host(1_007).is_empty());
        assert_eq!(adapter.setup_current_host(), Some(previous));
        assert!(adapter.setup_select_host(1_008, selected).is_empty());
        assert!(adapter.setup_prepare_host(1_009, selected).is_empty());

        let outputs = adapter.setup_select_host(1_010, selected);
        assert_eq!(adapter.setup_current_host(), Some(selected));
        assert!(outputs.contains(&Output::Event(Event::HostAssigned {
            tracker: TrackerKey(2),
        })));
        let restarted: Vec<_> = sends(outputs).collect();
        assert_eq!(
            restarted.iter().map(|send| send.kind).collect::<Vec<_>>(),
            [
                SendKind::Fw2,
                SendKind::StartClient,
                SendKind::DisableAutoSleep
            ],
        );
        assert!(restarted.iter().all(|send| send.target == previous.target));
        for send in stale
            .iter()
            .filter(|send| matches!(send.kind, SendKind::StartHost | SendKind::StartClient))
        {
            assert!(!send.valid.holds(send.target, &adapter.current()));
            assert!(
                adapter
                    .outcome(
                        1_007,
                        send,
                        openut_runtime::SendOutcome::Dropped(
                            openut_runtime::DropReason::HostChanged
                        ),
                    )
                    .is_empty(),
            );
        }
        assert!(sends(adapter.advance_to(15_000)).next().is_none());
        assert!(adapter.setup_prepare_host(15_001, selected).is_empty());
        assert!(adapter.setup_select_host(15_002, selected).is_empty());
        assert!(sends(adapter.advance_to(30_000)).next().is_none());
    }

    #[test]
    fn a_pending_setup_delays_normal_host_selection_until_the_start_is_resolved() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(1, 2, 1, false));
        adapter.report(&text(2, 2, 1, b"NAZZ"));
        let connection = adapter.setup_connections()[2].unwrap();
        assert!(adapter.setup_prepare_host(3, connection).is_empty());
        assert!(adapter.advance_to(1_003).is_empty());
        assert!(adapter.setup_current_host().is_none());

        let normal = adapter.setup_release_host(1_003);
        assert_eq!(adapter.setup_current_host(), Some(connection));
        assert!(sends(normal).any(|send| send.kind == SendKind::StartHost));
    }

    #[test]
    fn dropping_setup_restores_the_selected_trackers_previous_role() {
        let mut adapter = TrackerEvents::trial();
        start_host(&mut adapter);
        let previous = adapter.setup_current_host().unwrap();
        adapter.report(&pair(1_030, 0, 2, false));
        let selected = adapter.setup_connections()[0].unwrap();

        assert!(adapter.setup_prepare_host(1_032, selected).is_empty());
        let identity = adapter.report(&text(1_033, 0, 2, b"NAZZ"));
        assert!(sends(identity).next().is_none());
        let client_start = sends(adapter.setup_release_host(1_034))
            .find(|send| send.kind == SendKind::StartClient)
            .unwrap();
        assert_eq!(client_start.target, selected.target);

        assert!(adapter.setup_prepare_host(1_035, selected).is_empty());
        assert!(
            adapter
                .outcome(
                    1_036,
                    &client_start,
                    openut_runtime::SendOutcome::Dropped(openut_runtime::DropReason::HostChanged),
                )
                .is_empty(),
        );
        assert_eq!(adapter.setup_current_host(), Some(previous));
        let resumed = sends(adapter.setup_release_host(1_037))
            .find(|send| send.kind == SendKind::StartClient)
            .unwrap();
        assert_eq!(resumed.target, selected.target);
        assert!(resumed.valid.holds(resumed.target, &adapter.current()));
    }

    fn start_host(adapter: &mut TrackerEvents) -> Vec<Send> {
        adapter.start(0);
        adapter.report(&pair(10, 2, 1, false));
        adapter.report(&text(20, 2, 1, b"NAZZ"));
        sends(adapter.advance_to(1_021)).collect()
    }

    #[test]
    fn assembly_uses_the_bound_identity_and_config_for_all_initial_reports() {
        let mut adapter = TrackerEvents::trial();
        let initial = start_host(&mut adapter);
        // A stray data report for another label cannot retarget the pending reports.
        adapter.report(&text(1_050, 2, 2, b"NAZZ"));
        let expected = [
            "ANI2",
            "ATW",
            "ACF60",
            "ATS1800000000",
            "WcJP",
            "FW2",
            "ATM21",
            "pAS_TS0",
        ];
        assert_eq!(initial.len(), expected.len());
        for (send, expected) in initial.iter().zip(expected) {
            let reports = compile(&adapter, *send).expect("valid synthetic target");
            assert_eq!(reports.len(), 1);
            assert_eq!(payload(&reports[0]), expected.as_bytes());
            assert_eq!(
                &reports[0].as_bytes_for_transport()[4..9],
                &[0xa2, 0, 0, 0, 1]
            );
        }
        adapter.report(&text(1_055, 2, 1, b"APF"));
        assert!(
            initial
                .iter()
                .all(|send| compile(&adapter, *send).is_none())
        );
        adapter.report(&pair(1_060, 2, 2, false));
        assert!(
            initial
                .iter()
                .all(|send| compile(&adapter, *send).is_none())
        );

        let mut passive = TrackerEvents::new();
        let passive_initial = start_host(&mut passive);
        assert!(
            passive_initial
                .iter()
                .all(|send| compile(&passive, *send).is_none())
        );
    }

    #[test]
    fn an_attached_wifi_waiter_assembles_wifi_on_its_original_connection() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        let client_slot = openut_runtime::Slot::new(1).unwrap();
        let mut before_host = adapter.report(&pose(1, 1, 1, 200, 2));
        // Keep one untouched attachment while the other becomes a current-run client.
        before_host.extend(adapter.report(&pose(1, 0, 3, 201, 2)));
        let client_conn = adapter.current().connections[1].unwrap();
        before_host.extend(adapter.report(&text(2, 1, 1, b"WS")));
        assert!(sends(before_host).next().is_none());
        assert_eq!(adapter.current().connections[1], Some(client_conn));
        assert!(!adapter.runtime.is_attached(client_slot));
        assert!(!adapter.runtime.has_connection_notice(client_slot));

        assert!(
            sends(adapter.report(&pair(3, 2, 2, false)))
                .next()
                .is_none()
        );
        assert!(
            sends(adapter.report(&text(4, 2, 2, b"WHABCDEFGHIJKLMNO,test-pass,5975")))
                .next()
                .is_none()
        );
        let started: Vec<_> = sends(adapter.report(&text(5, 2, 2, b"NAZZ"))).collect();
        assert!(started.iter().all(|send| send.target.slot.number() != 0));
        let wifi: Vec<_> = started
            .into_iter()
            .filter(|send| send.target.slot == client_slot)
            .collect();
        assert_eq!(
            wifi.iter().map(|send| send.kind).collect::<Vec<_>>(),
            [SendKind::ShareWifi, SendKind::Fw1]
        );
        let current = adapter.current();
        assert_eq!(current.connections[1], Some(client_conn));
        assert!(!adapter.runtime.has_connection_notice(client_slot));
        let mut reports = Vec::new();
        for send in wifi {
            assert_eq!(
                send.valid,
                openut_runtime::Validity::Connection {
                    conn: client_conn,
                    host: Some(current.host),
                    wifi: Some(current.wifi),
                }
            );
            assert!(send.valid.holds(send.target, &current));
            reports.extend(compile(&adapter, send).expect("current synthetic Wi-Fi intent"));
        }
        assert_eq!(
            reports.iter().map(payload).collect::<Vec<_>>(),
            [
                b"Wf5975".as_slice(),
                b"WsABCDEFGHIJKLM",
                b"WtNO",
                b"Wptest-pass",
                b"FW1",
            ]
        );
        assert!(
            reports
                .iter()
                .all(|report| { report.as_bytes_for_transport()[4..9] == [0xa1, 0, 0, 0, 1] })
        );
    }

    #[test]
    fn handover_replay_assembles_five_ordered_commands_with_redacted_wifi_values() {
        let mut adapter = TrackerEvents::trial();
        start_host(&mut adapter);
        adapter.report(&text(1_060, 2, 1, b"WHABCDEFGHIJKLMNO,old-test-key,5975"));
        for (at, slot, identity) in [(1_100, 1, 2), (1_200, 3, 3)] {
            adapter.report(&pair(at, slot, identity, false));
            adapter.report(&text(at + 10, slot, identity, b"NAZZ"));
            adapter.report(&text(at + 20, slot, identity, b"WC1"));
            adapter.report(&pose(at + 30, slot, identity, 1, 2));
        }
        let replacement = adapter.report(&pair(1_400, 2, 1, true));
        assert!(
            sends(replacement)
                .any(|send| { send.target.slot.number() == 1 && send.kind == SendKind::StartHost })
        );
        let output = adapter.report(&text(6_560, 1, 2, b"WHPQRSTUVWXYZabcd,new-test-key,5975"));
        let handover: Vec<_> = sends(output.clone()).collect();
        assert_eq!(
            handover.iter().map(|send| send.kind).collect::<Vec<_>>(),
            [
                SendKind::Fw2,
                SendKind::WifiHandover,
                SendKind::WifiCountry,
                SendKind::ShareWifi,
                SendKind::Fw1
            ]
        );
        let mut reports = Vec::new();
        for send in &handover {
            assert_eq!(send.target.slot.number(), 3);
            assert_eq!(send.at_ms, 6_560);
            assert!(matches!(
                send.valid,
                openut_runtime::Validity::Connection {
                    host: Some(_),
                    wifi: Some(_),
                    ..
                }
            ));
            reports.extend(compile(&adapter, *send).expect("current synthetic handover"));
        }
        assert_eq!(
            reports.iter().map(payload).collect::<Vec<_>>(),
            [
                b"FW2".as_slice(),
                b"WS",
                b"WcJP",
                b"Wf5975",
                b"WsPQRSTUVWXYZab",
                b"Wtcd",
                b"Wpnew-test-key",
                b"FW1"
            ]
        );
        assert!(reports.iter().all(|report| {
            report.as_bytes_for_transport()[4..9] == [0xa3, 0, 0, 0, 3]
                && format!("{report:?}") == "Report(<redacted>)"
        }));
        let diagnostics = format!("{output:?} {handover:?}");
        assert!(!diagnostics.contains("PQRSTUVWXYZabcd"));
        assert!(!diagnostics.contains("new-test-key"));
        assert!(!diagnostics.contains("old-test-key"));
        adapter.report(&text(6_600, 1, 2, b"WHPQRSTUVWXYZabcd,next-test-key,5975"));
        assert!(
            handover
                .iter()
                .all(|send| compile(&adapter, *send).is_none())
        );
    }

    #[test]
    fn trial_builds_ordered_wifi_reports_from_three_fields_and_discards_stale_credentials() {
        let mut adapter = TrackerEvents::trial();
        start_host(&mut adapter);
        adapter.report(&text(1_060, 2, 1, b"WHtest-net,test-pass,5975"));
        adapter.report(&pair(1_100, 1, 2, false));
        let client = sends(adapter.report(&text(1_120, 1, 2, b"NAZZ")))
            .find(|send| send.kind == SendKind::StartClient)
            .expect("client start");
        assert_eq!(
            payload(&compile(&adapter, client).expect("client mode")[0]),
            b"ATM11"
        );
        let wifi = |adapter: &mut TrackerEvents, at_ms, fields: &[u8]| {
            adapter.report(&text(at_ms, 2, 1, fields));
            sends(adapter.report(&text(at_ms + 1, 1, 2, b"WS")))
                .find(|send| send.kind == SendKind::ShareWifi)
                .expect("Wi-Fi assignment intent")
        };
        let invalid = wifi(&mut adapter, 1_200, b"WHtest-net,test-pass,5975");
        // Short names have no verified continuation policy, so they remain unsent.
        assert!(compile(&adapter, invalid).is_none());
        let stale = wifi(&mut adapter, 1_210, b"WHABCDEFGHIJKLMNO,test-pass,5975");
        let reports = compile(&adapter, stale).expect("three synthetic Wi-Fi fields");
        assert_eq!(
            reports.iter().map(payload).collect::<Vec<_>>(),
            [
                b"Wf5975".as_slice(),
                b"WsABCDEFGHIJKLM",
                b"WtNO",
                b"Wptest-pass",
            ]
        );
        assert!(
            reports
                .iter()
                .all(|report| format!("{report:?}") == "Report(<redacted>)")
        );

        let malformed = wifi(&mut adapter, 1_220, b"WHABCDEFGHIJKLMNO,test-pass,5975,07");
        assert!(compile(&adapter, stale).is_none());
        assert!(compile(&adapter, malformed).is_none());
        assert!(
            adapter
                .runtime
                .host_wifi()
                .expect("Wi-Fi observation")
                .0
                .borrow()
                .is_some()
        );
        adapter.downgrade();
        assert!(
            adapter
                .runtime
                .host_wifi()
                .expect("Wi-Fi observation")
                .0
                .borrow()
                .is_none()
        );
    }

    #[test]
    fn early_trial_wifi_is_used_after_a_coarse_tick_past_both_retry_deadlines() {
        let setup = || {
            let config = Config {
                host_pick_ms: 100,
                host_wifi_wait_ms: 200,
                restart_wait_ms: 300,
                ..Config::default()
            };
            let mut adapter = TrackerEvents::trial_with_config(config);
            adapter.start(0);
            adapter.report(&pair(10, 1, 1, false));
            adapter.report(&text(20, 1, 1, b"NAZZ"));
            adapter.report(&pair(30, 2, 2, false));
            adapter.report(&text(40, 2, 2, b"NAZZ"));
            adapter.report(&text(90, 2, 2, b"WHABCDEFGHIJKLMNO,test-pass,5975"));
            adapter
        };

        let mut coarse = setup();
        let mut fine = setup();
        let output = coarse.advance_to(1_000);
        let precise: Vec<_> = [121, 321, 621, 1_000]
            .into_iter()
            .flat_map(|at_ms| fine.advance_to(at_ms))
            .collect();
        assert_eq!(output, precise);
        assert_eq!(
            output
                .iter()
                .filter_map(|item| match item {
                    Output::Event(event) => Some(event),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [
                &Event::HostAssigned {
                    tracker: TrackerKey(2)
                },
                &Event::HostWifiObtained {
                    host: Some(TrackerKey(2))
                },
            ],
        );

        let send = sends(coarse.report(&text(1_001, 1, 1, b"WS")))
            .find(|send| send.kind == SendKind::ShareWifi)
            .expect("client Wi-Fi assignment intent");
        let reports = compile(&coarse, send).expect("cached synthetic Wi-Fi can be assembled");
        assert_eq!(
            reports.iter().map(payload).collect::<Vec<_>>(),
            [
                b"Wf5975".as_slice(),
                b"WsABCDEFGHIJKLM",
                b"WtNO",
                b"Wptest-pass"
            ],
        );
    }

    #[test]
    fn downgrade_drops_pending_private_wifi_while_preserving_its_observation() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(10, 2, 1, false));
        adapter.report(&text(20, 2, 1, b"NAZZ"));
        adapter.report(&text(25, 2, 1, b"WHABCDEFGHIJKLMNO,test-pass,5975"));
        adapter.downgrade();

        let output = adapter.advance_to(1_021);
        assert!(output.iter().any(|item| matches!(
            item,
            Output::Event(openut_core::event::Event::HostWifiObtained { .. })
        )));
        assert!(
            adapter
                .runtime
                .host_wifi()
                .expect("Wi-Fi observation")
                .0
                .borrow()
                .is_none()
        );
        assert!(sends(output).all(|send| compile(&adapter, send).is_none()));
    }
}
