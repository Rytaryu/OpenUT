//! Console state and guidance derived from the same model as the Hub watcher.

use openut_core::display::{self, DeviceRow, HubLive, UserState, WatchHealth};
use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::Timed;
use openut_core::notice::Notice;
use openut_core::rules::{R5Config, RuleId};
use openut_core::state::{Connection, Snapshot};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::{Serial, TrackerLabel};
use openut_runtime::Output;

use crate::notify::notice_line;

pub(super) mod input;

#[cfg(test)]
mod replay_tests;

const WAITING: &str = "待機中です。トラッカーの電源を入れ直してください。";

pub(super) struct TrackingDisplay {
    engine: Engine,
}

impl TrackingDisplay {
    pub(super) fn new() -> Self {
        Self {
            engine: Engine::new(EngineConfig::default()),
        }
    }

    pub(super) fn apply(
        &mut self,
        at_ms: u64,
        outputs: impl IntoIterator<Item = Output>,
    ) -> Vec<String> {
        let at = LogTime(i64::try_from(at_ms).unwrap_or(i64::MAX));
        for output in outputs {
            if let Output::Event(event) = output {
                self.engine.apply(Timed {
                    event,
                    at,
                    offset: UtcOffset(0),
                });
            }
        }
        self.engine.advance_to(at);
        self.engine
            .drain()
            .into_iter()
            .filter_map(|output| match output {
                EngineOutput::Notice(notice) => self.advice(notice),
                _ => None,
            })
            .collect()
    }

    fn display_model(&self, snapshot: &Snapshot) -> display::DisplayModel {
        display::view(
            snapshot,
            &self.engine.live_notices(),
            WatchHealth::Ok,
            HubLive::Running,
            false,
        )
    }

    #[cfg(all(windows, feature = "unverified-commands"))]
    pub(super) fn model(&self) -> display::DisplayModel {
        self.display_model(&self.engine.snapshot())
    }

    pub(super) fn lines(&self) -> Vec<String> {
        let snapshot = self.engine.snapshot();
        let model = self.display_model(&snapshot);
        let mut lines = Vec::new();
        if model
            .devices
            .iter()
            .all(|tracker| tracker.connection == Connection::Disconnected)
        {
            lines.push(WAITING.to_owned());
        }
        lines.extend(model.devices.iter().map(|row| device_line(row, &snapshot)));
        lines
    }

    fn advice(&self, mut notice: Notice) -> Option<String> {
        // Disconnect advice is for the console status only and has no push route.
        if !(notice.rule == RuleId::R4
            || notice.push && matches!(notice.rule, RuleId::R1 | RuleId::R2 | RuleId::R3))
        {
            return None;
        }
        let snapshot = self.engine.snapshot();
        sanitize_label(&mut notice.target, &snapshot, notice.serial.as_ref());
        if let Some(host) = &mut notice.host {
            sanitize_label(
                host,
                &snapshot,
                snapshot.host.as_ref().and_then(|host| host.serial.as_ref()),
            );
        }
        notice_line(&notice, R5Config::default().wait_s)
    }
}

fn device_line(tracker: &DeviceRow, snapshot: &Snapshot) -> String {
    let star = if tracker.host { "★ " } else { "" };
    let status = match (tracker.connection, tracker.state) {
        (Connection::Disconnected, _) => "未接続",
        (_, Some(UserState::Fault)) => "異常",
        (_, Some(UserState::Waiting) | None) => "同期中",
        (Connection::Dongle, Some(UserState::Ok)) => "接続済み",
        (Connection::Usb, Some(UserState::Ok)) => "USB接続",
    };
    let tail = safe_tail(
        tracker.label.serial_tail.as_deref(),
        tracker.serial.as_ref(),
        snapshot,
    );
    match tail {
        Some(tail) => format!("{star}VIVE Ultimate Tracker（…{tail}） {status}"),
        None => format!("{star}VIVE Ultimate Tracker {status}"),
    }
}

fn sanitize_label(label: &mut TrackerLabel, snapshot: &Snapshot, serial: Option<&Serial>) {
    label.hub_number = None;
    if safe_tail(label.serial_tail.as_deref(), serial, snapshot).is_none() {
        label.serial_tail = None;
    }
}

fn safe_tail<'a>(
    tail: Option<&'a str>,
    serial: Option<&Serial>,
    snapshot: &Snapshot,
) -> Option<&'a str> {
    tail.filter(|tail| {
        // The model can use the full value when every shorter tail collides.
        !tail.is_empty()
            && !tail.chars().any(char::is_control)
            && !serial
                .into_iter()
                .chain(snapshot.roster.iter().map(|identity| &identity.serial))
                .any(|serial| !serial.0.is_empty() && tail.contains(&serial.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openut_core::event::{Event, PoseStatus};
    use openut_core::tracker::{HubNumber, TrackerKey};

    const HOST: TrackerKey = TrackerKey(2);
    const CLIENT: TrackerKey = TrackerKey(1);
    const HOST_SERIAL: &str = "SYNTHETIC_HOST_0001";
    const CLIENT_SERIAL: &str = "SYNTHETIC_CLIENT_0002";

    fn apply(
        display: &mut TrackingDisplay,
        at_ms: u64,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<String> {
        display.apply(at_ms, events.into_iter().map(Output::Event))
    }

    fn connect(tracker: TrackerKey, serial: &str) -> [Event; 2] {
        [
            Event::TrackerAdded {
                tracker,
                usb: false,
            },
            Event::SerialKnown {
                tracker,
                serial: Serial(serial.to_owned()),
                hub_number: Some(HubNumber(8)),
                firmware: None,
            },
        ]
    }

    fn start_host(display: &mut TrackingDisplay, serial: &str) {
        apply(display, 0, [Event::ServerStarted]);
        apply(display, 1, connect(HOST, serial));
        apply(display, 2, [Event::HostAssigned { tracker: HOST }]);
    }

    #[test]
    fn rows_follow_tracker_state_without_exposing_the_serial_or_hub_number() {
        let mut display = TrackingDisplay::new();
        assert_eq!(display.lines(), [WAITING]);
        start_host(&mut display, HOST_SERIAL);
        assert_eq!(display.lines(), ["★ VIVE Ultimate Tracker（…0001） 同期中"]);
        apply(
            &mut display,
            3,
            [
                Event::HostWifiObtained { host: Some(HOST) },
                Event::Pose {
                    tracker: HOST,
                    status: PoseStatus::Ok,
                },
            ],
        );
        assert_eq!(
            display.lines(),
            ["★ VIVE Ultimate Tracker（…0001） 接続済み"]
        );
        apply(
            &mut display,
            4,
            [Event::TrackerRemoved {
                tracker: HOST,
                usb: false,
            }],
        );
        assert_eq!(
            display.lines(),
            [WAITING, "VIVE Ultimate Tracker（…0001） 未接続"]
        );
    }

    #[test]
    fn host_wifi_timeout_uses_the_m1_advice_with_only_the_host_suffix() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, [Event::HostWifiQueried { host: HOST }]);
        let advice = apply(&mut display, 4, [Event::HostWifiTimedOut { host: HOST }]);
        assert_eq!(
            advice,
            [
                "トラッキングが始まりません。トラッカー（…0001）の電源だけを入れ直してください。ほかのトラッカーとドングルは、そのままにしてください。"
            ],
        );
        assert_eq!(display.lines(), ["★ VIVE Ultimate Tracker（…0001） 異常"]);
        assert!(display.apply(5, []).is_empty());
    }

    #[test]
    fn safe_labels_omit_a_tail_when_it_would_reveal_a_complete_serial() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, "0002");
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        let advice = apply(&mut display, 4, [Event::HostWifiTimedOut { host: HOST }]);
        assert_eq!(
            advice,
            [
                "トラッキングが始まりません。★マークのトラッカーの電源だけを入れ直してください。ほかのトラッカーとドングルは、そのままにしてください。"
            ],
        );
        assert_eq!(
            display.lines(),
            [
                "★ VIVE Ultimate Tracker 異常",
                "VIVE Ultimate Tracker 同期中"
            ],
        );
    }

    #[test]
    fn console_shows_m1_wait_and_alignment_advice_from_engine_timers() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            4,
            [Event::ClientLink {
                tracker: CLIENT,
                connected: true,
            }],
        );
        assert_eq!(
            display.apply(30_005, []),
            [
                "トラッカー（…0002）の準備に時間がかかっています。トラッカー（…0001）の近くに置いて、待ってください。"
            ],
        );
        assert_eq!(
            display.apply(60_003, []),
            [
                "トラッカー（…0001）のトラッキングが始まりません。カメラを外向きにして、胸の前に持ってください。"
            ],
        );
    }

    #[test]
    fn disconnect_and_reconnect_advice_is_available_as_console_status() {
        let mut display = TrackingDisplay::new();
        apply(&mut display, 0, [Event::ServerStarted]);
        apply(&mut display, 1, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            40_000,
            [Event::TrackerRemoved {
                tracker: CLIENT,
                usb: false,
            }],
        );
        assert_eq!(
            display.apply(45_001, []),
            ["トラッカー（…0002）の接続が切れました。電源が入っているか確かめてください。"],
        );
        assert_eq!(
            apply(&mut display, 46_000, connect(CLIENT, CLIENT_SERIAL)),
            ["トラッカー（…0002）がつながりました。"],
        );
    }
}
