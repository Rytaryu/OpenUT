use std::cell::RefCell;

use openut_command::{
    CameraRate, FwStage, Report, TrackerAddress, TrackerCommand, TrackingRole,
    WifiSecret as CommandWifi, tracker_builder,
};
use openut_dongle::decode::WifiSecret;
use openut_runtime::{Config, Send, SendKind, Slot};

use super::TrackerEvents;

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
    #[cfg(test)]
    pub(crate) fn trial() -> Self {
        Self::trial_with_config(Config::default())
    }

    pub(crate) fn trial_with_config(config: Config) -> Self {
        let mut adapter = Self::with_config(config);
        adapter.trial = true;
        adapter
    }

    pub(crate) fn downgrade(&mut self) {
        self.trial = false;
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
        if self.trial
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

    /// Builds reports just before handing them to the guarded sender.
    pub(crate) fn assemble(
        &self,
        send: Send,
        unix_s: u64,
        camera_rate: CameraRate,
        wifi_country: [u8; 2],
    ) -> Option<Vec<Report>> {
        if let SendKind::Pairing(intent) = send.kind {
            return (self.pairing_send_allowed() && self.runtime.pairing().is_current(&intent))
                .then(|| intent.build())
                .flatten()
                .map(|report| vec![report]);
        }
        if !self.trial || !self.runtime.is_current(&send) {
            return None;
        }
        let target = send.target;
        let observation = self.slots[target.slot.index()].as_ref()?;
        if observation.label != target.label {
            return None;
        }
        let target_address = TrackerAddress::from_bytes(*observation.address?.as_bytes());
        let builder = tracker_builder(send.id())?;
        let command = match send.kind {
            SendKind::Pairing(_) => return None,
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
            SendKind::ShareWifi => {
                let source = self.runtime.host_wifi()?.0.borrow();
                let wifi = explicit_wifi_fields(source.as_ref()?)?;
                return builder
                    .build(target_address, TrackerCommand::Wifi(&wifi))
                    .ok();
            }
        };
        builder.build(target_address, command).ok()
    }
}

fn explicit_wifi_fields(source: &WifiSecret) -> Option<CommandWifi<'_>> {
    let mut fields = source.fields();
    let network = fields.next()?;
    let password = fields.next()?;
    let frequency = fields.next()?;
    // U-23 is unresolved on hardware. A three-field WH has no explicit Wt.
    // Accept only the trial shape with a separate two-digit fourth field.
    let auxiliary = fields.next()?;
    if fields.next().is_some()
        || network.is_empty()
        || password.is_empty()
        || !frequency.bytes().all(|byte| byte.is_ascii_digit())
        || auxiliary.len() != 2
        || !auxiliary.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let frequency = frequency.parse().ok()?;
    Some(CommandWifi::new(frequency, network, auxiliary, password))
}

#[cfg(test)]
mod tests {
    use openut_core::event::Event;
    use openut_core::tracker::TrackerKey;
    use openut_runtime::Output;

    use super::super::tests::{pair, text};
    use super::*;

    fn compile(input: &TrackerEvents, send: Send) -> Option<Vec<Report>> {
        input.assemble(send, 1_800_000_000, CameraRate::Hz60, *b"JP")
    }

    fn payload(report: &Report) -> &[u8] {
        let bytes = report.as_bytes_for_transport();
        &bytes[12..12 + usize::from(bytes[11])]
    }

    fn sends(outputs: Vec<Output>) -> impl Iterator<Item = Send> {
        outputs.into_iter().filter_map(|output| match output {
            Output::Send(send) => Some(send),
            _ => None,
        })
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
    fn trial_builds_ordered_wifi_reports_only_with_an_explicit_auxiliary_field() {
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
        // Refuse the three-field wire shape rather than reusing frequency digits for Wt.
        assert!(compile(&adapter, invalid).is_none());
        let stale = wifi(&mut adapter, 1_210, b"WHtest-net,test-pass,5975,07");
        let reports = compile(&adapter, stale).expect("fully specified synthetic credentials");
        assert_eq!(
            reports.iter().map(payload).collect::<Vec<_>>(),
            [b"Wf5975".as_slice(), b"Wstest-net", b"Wt07", b"Wptest-pass",]
        );
        assert!(
            reports
                .iter()
                .all(|report| format!("{report:?}") == "Report(<redacted>)")
        );

        let malformed = wifi(&mut adapter, 1_220, b"WHtest-net,test-pass,5975,0x");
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
            adapter.report(&text(90, 2, 2, b"WHtest-net,test-pass,5975,07"));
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
            [b"Wf5975".as_slice(), b"Wstest-net", b"Wt07", b"Wptest-pass"],
        );
    }

    #[test]
    fn downgrade_drops_pending_private_wifi_while_preserving_its_observation() {
        let mut adapter = TrackerEvents::trial();
        adapter.start(0);
        adapter.report(&pair(10, 2, 1, false));
        adapter.report(&text(20, 2, 1, b"NAZZ"));
        adapter.report(&text(25, 2, 1, b"WHtest-net,test-pass,5975,07"));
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
