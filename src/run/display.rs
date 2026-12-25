//! Console state and guidance derived from the same model as the Hub watcher.

use openut_core::display::{
    self, CalibrationView, DeviceRow, DisplayModel, HubLive, MapView, UserState, WatchHealth,
};
use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::{Battery, Event, PoseStatus, Timed};
use openut_core::notice::{Notice, NoticeConfig};
use openut_core::rules::{R5Config, RuleId, Step};
use openut_core::state::{Connection, Snapshot};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::{Serial, TrackerKey, TrackerLabel, serial_tail_length_for_serials};
use openut_runtime::pairing::PairingView;
use openut_runtime::setup::Setup;
use openut_runtime::{LogKind, Output, RuntimeLog, Slot};

use crate::calib_flow::devices::TrackerRow;
use crate::language::Language;
use crate::notify::notice_line;
use crate::text;
use std::collections::{BTreeMap, BTreeSet};

mod connection;
pub(super) mod input;
mod rf_status;

#[cfg(test)]
mod battery_tests;
#[cfg(test)]
mod estimate_tests;
#[cfg(test)]
mod replay_tests;

const WAITING: &str = "待機中です。";
const LOSS_HINT_MS: u64 = 60_000;

struct TrackingLoss {
    conn: openut_core::state::ConnId,
    since_ms: u64,
}

pub(super) struct TrackingDisplay {
    engine: Engine,
    map: MapView,
    calibration: CalibrationView,
    connection: connection::ConnectionGuidance,
    advice: Vec<String>,
    batteries: [Option<Battery>; Slot::COUNT],
    outlet_notices: Vec<Notice>,
    /// The app log's name for the tracker that last went to standby in each slot.
    /// Its notice may come out when the slot is already empty.
    standby_labels: [Option<openut_dongle::record::TrackerLabel>; Slot::COUNT],
    client_wifi_failures: BTreeSet<TrackerKey>,
    pending_client_wifi_failures: Vec<TrackerKey>,
    inherited_host: Option<Slot>,
    startup_wake: openut_runtime::wake::StartupWakeOutcome,
    recorded_slots: Option<bool>,
    identify_stalled: [bool; Slot::COUNT],
    position_estimated: [bool; Slot::COUNT],
    runaway: [bool; Slot::COUNT],
    #[cfg(test)]
    estimation_probe: Option<Box<dyn FnMut()>>,
    tracking_losses: BTreeMap<TrackerKey, TrackingLoss>,
    /// Setup holds map advice, so its losses do not start the row hint's timer.
    sync_suppressed: bool,
    now_ms: u64,
}

impl TrackingDisplay {
    pub(super) fn new() -> Self {
        let NoticeConfig {
            battery_low_percent,
            vr_show_s,
            ..
        } = NoticeConfig::default();
        Self::with_notices(battery_low_percent, vr_show_s)
    }

    pub(super) fn with_notices(battery_low_percent: u8, vr_show_s: u64) -> Self {
        Self {
            engine: Engine::new(EngineConfig {
                notice: NoticeConfig {
                    battery_low_percent,
                    vr_show_s,
                    // R1 to R3 stay on the console and in the main window.
                    battery_only_outlets: true,
                    ..NoticeConfig::default()
                },
                ..EngineConfig::default()
            }),
            map: MapView::Unknown,
            calibration: CalibrationView::Unknown,
            connection: connection::ConnectionGuidance::new(30_000, false),
            advice: Vec::new(),
            batteries: [None; Slot::COUNT],
            outlet_notices: Vec::new(),
            standby_labels: [None; Slot::COUNT],
            client_wifi_failures: BTreeSet::new(),
            pending_client_wifi_failures: Vec::new(),
            inherited_host: None,
            startup_wake: openut_runtime::wake::StartupWakeOutcome::Unavailable,
            recorded_slots: None,
            identify_stalled: [false; Slot::COUNT],
            position_estimated: [false; Slot::COUNT],
            runaway: [false; Slot::COUNT],
            #[cfg(test)]
            estimation_probe: None,
            tracking_losses: BTreeMap::new(),
            sync_suppressed: false,
            now_ms: 0,
        }
    }

    pub(super) fn configure_connection_advice(&mut self, delay_ms: u64, pairing: bool) {
        self.connection = connection::ConnectionGuidance::new(delay_ms, pairing);
    }

    pub(super) fn update_connection_runtime(&mut self, view: openut_runtime::RuntimeView) {
        self.startup_wake = view.startup_wake;
        self.recorded_slots = view.recorded_slots;
        self.identify_stalled = view.identify_stalled;
    }

    /// Copy bounded runtime facts without changing the engine or its notices.
    pub(super) fn update_estimation(
        &mut self,
        slots: impl IntoIterator<Item = u8>,
        runaway_slots: impl IntoIterator<Item = u8>,
    ) {
        #[cfg(test)]
        if let Some(probe) = &mut self.estimation_probe {
            probe();
        }
        self.position_estimated.fill(false);
        for slot in slots.into_iter().filter_map(Slot::new) {
            self.position_estimated[slot.index()] = true;
        }
        self.runaway.fill(false);
        for slot in runaway_slots.into_iter().filter_map(Slot::new) {
            self.runaway[slot.index()] = true;
        }
    }

    /// Copy the battery values shown in the device rows. `take_outlet_notices`
    /// gives the same values to the engine, once it has the connection events.
    pub(super) fn update_batteries(&mut self, tracking: &input::TrackerEvents) {
        self.batteries = tracking.batteries();
        self.inherited_host = tracking.inherited_host();
    }

    /// Choose where the battery notices that come out from now on are shown.
    pub(super) fn set_steamvr_running(&mut self, on: bool) {
        self.engine.set_steamvr_running(on);
    }

    /// Whether a tracker that switches itself off after a long loss is announced.
    /// Set it before applying events; a tracker that goes off meanwhile stays silent.
    pub(super) fn set_standby_notices(&mut self, on: bool) {
        self.engine.set_standby_notices(on);
    }

    /// The app log's name for the tracker a notice from `take_outlet_notices` is about.
    pub(super) fn notice_label(
        &self,
        notice: &Notice,
        tracking: &input::TrackerEvents,
    ) -> Option<openut_dongle::record::TrackerLabel> {
        let slot = Slot::new(u8::try_from(notice.tracker?.0).ok()?)?;
        if notice.rule == RuleId::N2 {
            self.standby_labels[slot.index()]
        } else {
            tracking.log_label(slot)
        }
    }

    /// Judge the values of the last `update_batteries` and take all notices that
    /// are due. Call it after applying the events that came with those values, so
    /// that a value never reaches the previous or the next connection of its slot.
    pub(super) fn take_outlet_notices(&mut self) -> Vec<Notice> {
        for (slot, battery) in (0..).zip(self.batteries) {
            self.engine.observe_battery(TrackerKey(slot), battery);
        }
        self.drain_engine();
        std::mem::take(&mut self.outlet_notices)
    }

    fn snapshot(&self) -> Snapshot {
        let mut snapshot = self.engine.snapshot();
        for device in &mut snapshot.devices {
            if !device.standby
                && self.inherited_host.is_some_and(|slot| {
                    device.key == Some(openut_core::tracker::TrackerKey(u16::from(slot.number())))
                })
            {
                device.host = true;
            }
            device.battery = device
                .key
                .and_then(|key| u8::try_from(key.0).ok())
                .and_then(Slot::new)
                .and_then(|slot| self.batteries[slot.index()]);
        }
        snapshot
    }

    pub(super) fn update_connection_advice(
        &mut self,
        at_ms: u64,
        hub_running: bool,
        connected: bool,
        unknown_host_wifi: bool,
    ) {
        self.connection.update(
            at_ms,
            connection::ConnectionFacts {
                dongle_present: self.engine.snapshot().dongle
                    == openut_core::state::DongleState::Connected,
                hub_running,
                connected,
                unknown_host_wifi,
                startup_wake: self.startup_wake,
                recorded_slots: self.recorded_slots,
            },
        );
    }

    pub(super) fn apply(
        &mut self,
        at_ms: u64,
        outputs: impl IntoIterator<Item = Output>,
    ) -> Vec<String> {
        self.apply_events(at_ms, outputs);
        self.drain_advice()
    }

    pub(super) fn apply_with_connection_advice(
        &mut self,
        at_ms: u64,
        outputs: impl IntoIterator<Item = Output>,
        hub_running: bool,
        connected: bool,
        unknown_host_wifi: bool,
    ) -> Vec<String> {
        self.apply_events(at_ms, outputs);
        self.update_connection_advice(at_ms, hub_running, connected, unknown_host_wifi);
        self.drain_advice()
    }

    fn apply_events(&mut self, at_ms: u64, outputs: impl IntoIterator<Item = Output>) {
        self.now_ms = self.now_ms.max(at_ms);
        let at = LogTime(i64::try_from(at_ms).unwrap_or(i64::MAX));
        for output in outputs {
            if let Output::Log(RuntimeLog {
                target: Some(target),
                kind: LogKind::Standby,
                ..
            }) = &output
            {
                self.standby_labels[target.slot.index()] = Some(target.label);
            }
            if let Output::Event(event) = output {
                // Preparation guidance belongs to this live projection only.
                // In particular, it must not create an M1 notice or episode.
                if matches!(event, Event::IdentifyStalled { .. }) {
                    continue;
                }
                match event {
                    Event::ClientWifiFailed { tracker } => {
                        if self.client_wifi_failures.insert(tracker) {
                            self.pending_client_wifi_failures.push(tracker);
                        }
                    }
                    Event::ClientLink {
                        tracker,
                        connected: true,
                    }
                    | Event::TrackerAdded { tracker, .. }
                    | Event::TrackerRemoved { tracker, .. }
                    | Event::Standby { tracker } => {
                        self.client_wifi_failures.remove(&tracker);
                    }
                    Event::DongleRemoved | Event::ServerStarted | Event::ServerStopped => {
                        self.client_wifi_failures.clear();
                    }
                    _ => {}
                }
                self.engine.apply(Timed {
                    event: event.clone(),
                    at,
                    offset: UtcOffset(0),
                });
                self.observe_tracking_loss(at_ms, &event);
            }
        }
        self.engine.advance_to(at);
    }

    fn observe_tracking_loss(&mut self, at_ms: u64, event: &Event) {
        let snapshot = self.engine.snapshot();
        self.tracking_losses.retain(|key, loss| {
            snapshot.trackers.iter().any(|tracker| {
                tracker.key == *key
                    && tracker.conn == loss.conn
                    && tracker.phase != openut_core::state::Phase::Disconnected
                    && !tracker.standby
            })
        });
        if matches!(
            event,
            Event::ServerStarted | Event::ServerStopped | Event::DongleRemoved
        ) {
            self.tracking_losses.clear();
            return;
        }
        if let Event::Standby { tracker } = event {
            self.tracking_losses.remove(tracker);
            return;
        }
        let Event::Pose { tracker, status } = event else {
            return;
        };
        if !matches!(status, PoseStatus::Lost | PoseStatus::RecentlyLost) {
            self.tracking_losses.remove(tracker);
            return;
        }
        if self.sync_suppressed {
            return;
        }
        let Some(source) = snapshot.trackers.iter().find(|source| {
            source.key == *tracker
                && source.tracked_since_connect
                && source.phase != openut_core::state::Phase::Disconnected
                && !source.standby
        }) else {
            return;
        };
        self.tracking_losses
            .entry(*tracker)
            .or_insert(TrackingLoss {
                conn: source.conn,
                since_ms: at_ms,
            });
    }

    /// Separate the notices for the outlets from the console advice.
    fn drain_engine(&mut self) {
        for output in self.engine.drain() {
            let EngineOutput::Notice(mut notice) = output else {
                continue;
            };
            if matches!(notice.rule, RuleId::B1 | RuleId::N2) {
                if notice.push {
                    let snapshot = self.engine.snapshot();
                    sanitize_label(&mut notice.target, &snapshot, notice.serial.as_ref());
                    self.outlet_notices.push(notice);
                }
            } else {
                let line = self.advice(notice);
                self.advice.extend(line);
            }
        }
    }

    fn drain_advice(&mut self) -> Vec<String> {
        self.drain_engine();
        let mut advice = std::mem::take(&mut self.advice);
        let snapshot = self.snapshot();
        advice.extend(
            std::mem::take(&mut self.pending_client_wifi_failures)
                .into_iter()
                .map(|tracker| client_wifi_line(&client_wifi_label(&snapshot, tracker))),
        );
        advice
    }

    /// The mark describes the original disconnect but is processed when its receipt arrives.
    pub(super) fn apply_power_mark(&mut self, mark: openut_runtime::power::PowerOffMark) {
        let at = LogTime(i64::try_from(mark.at_ms).unwrap_or(i64::MAX));
        let order = LogTime(i64::try_from(mark.ordered_at_ms).unwrap_or(i64::MAX));
        self.engine.apply_ordered(
            Timed {
                event: mark.event(),
                at,
                offset: UtcOffset(0),
            },
            order,
        );
    }

    #[cfg(test)]
    pub(super) fn stats(&self) -> &openut_core::engine::EngineStats {
        self.engine.stats()
    }

    #[cfg(test)]
    pub(super) fn summaries(&self) -> Vec<openut_core::summary::Summary> {
        self.engine.open_summaries()
    }

    /// Project the current runtime inputs. Setup owns the transient overrides.
    pub(super) fn update_map_and_calibration(
        &mut self,
        host_map: MapView,
        calibration_usable: bool,
        calibrating: bool,
        setup: Option<&Setup>,
    ) {
        let calibration = match (host_map, calibrating, calibration_usable) {
            (MapView::Needed, _, _) => CalibrationView::NeedsMap,
            (_, true, _) => CalibrationView::Calibrating,
            (_, false, true) => CalibrationView::Done,
            (_, false, false) => CalibrationView::Needed,
        };
        (self.map, self.calibration) = setup.map_or((host_map, calibration), |setup| {
            setup.display(host_map, calibration)
        });
    }

    fn display_model(&self, snapshot: &Snapshot) -> DisplayModel {
        let connection_advice = self.connection_advice(snapshot);
        let mut notices = self.engine.live_notices();
        if connection_advice == Some(display::ConnectionAdvice::UnknownHost) {
            notices.retain(|notice| notice.rule != RuleId::R1);
        }
        let mut model = display::view(snapshot, &notices, WatchHealth::Ok, HubLive::Running, false);
        model.map = self.map;
        model.calibration = self.calibration;
        model.connection_advice = connection_advice;
        // Match the watcher's row ordering by identity, including unnamed devices.
        // Runtime guidance must not change the notice engine's rules or episodes.
        let sources = ordered_devices(snapshot);
        for (source, row) in sources.iter().zip(&mut model.devices) {
            row.tracking_loss_ms = source.key.and_then(|key| {
                let loss = self.tracking_losses.get(&key)?;
                (source.conn == Some(loss.conn)
                    && source.connection != Connection::Disconnected
                    && !source.standby)
                    .then(|| self.now_ms.saturating_sub(loss.since_ms))
                    .filter(|elapsed| *elapsed >= LOSS_HINT_MS)
            });
            row.identify_stalled = source
                .key
                .and_then(|key| u8::try_from(key.0).ok())
                .and_then(Slot::new)
                .is_some_and(|slot| self.identify_stalled[slot.index()])
                && source.connection != Connection::Disconnected
                && !source.standby;
            if row.identify_stalled {
                row.state = Some(UserState::Waiting);
            }
            if let Some(tracker) = source.key
                && self.client_wifi_failures.contains(&tracker)
                && source.connection != Connection::Disconnected
                && !source.standby
            {
                row.state = Some(UserState::Fault);
                model
                    .client_wifi_failures
                    .push(client_wifi_label(snapshot, tracker));
            }
            let slot = source
                .key
                .and_then(|key| u8::try_from(key.0).ok())
                .and_then(Slot::new);
            row.update_estimation(
                slot.is_some_and(|slot| self.position_estimated[slot.index()]),
                slot.is_some_and(|slot| self.runaway[slot.index()]),
            );
        }
        if !model.client_wifi_failures.is_empty() {
            model.overall = display::Overall::Fault;
        } else if model.overall != display::Overall::Fault
            && model
                .devices
                .iter()
                .any(|row| row.identify_stalled || row.state == Some(UserState::Waiting))
        {
            model.overall = display::Overall::Waiting;
        }
        model
    }

    pub(super) fn calibration_rows(&self, pairing: &PairingView) -> Vec<TrackerRow> {
        let snapshot = self.snapshot();
        let model = self.display_model(&snapshot);
        ordered_devices(&snapshot)
            .into_iter()
            .zip(model.devices)
            .filter(|(_, row)| pairing_row_visible(row, pairing))
            .map(|(source, row)| TrackerRow {
                serial: row.serial,
                slot: source.key.and_then(|key| u8::try_from(key.0).ok()),
                connection: row.connection,
                standby: row.standby,
                state: row.state,
            })
            .collect()
    }

    fn connection_advice(&self, snapshot: &Snapshot) -> Option<display::ConnectionAdvice> {
        (snapshot.dongle == openut_core::state::DongleState::Connected)
            .then_some(self.connection.advice)
            .flatten()
    }

    #[cfg(any(test, windows))]
    pub(super) fn model(&self) -> DisplayModel {
        let snapshot = self.snapshot();
        let mut model = self.display_model(&snapshot);
        let sanitize_fault = |row: &mut display::FaultRow| {
            sanitize_tail(&mut row.target, &snapshot, None);
            if let Some(host) = &mut row.host {
                sanitize_tail(host, &snapshot, None);
            }
        };
        if let Some(display::Line::Fault(row)) = &mut model.line {
            sanitize_fault(row);
        }
        for row in &mut model.faults {
            sanitize_fault(row);
        }
        model
    }

    #[cfg(windows)]
    pub(super) fn device_in_slot(
        &self,
        model: &DisplayModel,
        slot: openut_runtime::Slot,
    ) -> Option<display::DeviceRow> {
        let key = openut_core::tracker::TrackerKey(u16::from(slot.number()));
        let snapshot = self.engine.snapshot();
        let serial = snapshot
            .devices
            .iter()
            .find(|device| device.key == Some(key))?
            .serial
            .as_ref()?;
        model
            .devices
            .iter()
            .find(|row| row.serial.as_ref() == Some(serial))
            .cloned()
    }

    pub(super) fn lines(&self) -> Vec<String> {
        let snapshot = self.snapshot();
        let model = self.display_model(&snapshot);
        let mut lines = Vec::new();
        if model
            .devices
            .iter()
            .all(|tracker| tracker.connection == Connection::Disconnected)
        {
            lines.push(WAITING.to_owned());
        }
        lines.extend(model.connection_advice.map(advice_line));
        lines.extend(model.devices.iter().map(|row| device_line(row, &snapshot)));
        lines.extend(map_line(model.map).map(str::to_owned));
        lines.extend(calibration_line(model.calibration).map(str::to_owned));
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
        if notice.rule == RuleId::R1
            && matches!(notice.step, Step::Raised | Step::Escalated)
            && self.connection_advice(&snapshot) == Some(display::ConnectionAdvice::UnknownHost)
        {
            return None;
        }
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

    /// Also stops the row hint's loss timer; it restarts from a later loss report.
    pub(super) fn set_sync_suppressed(&mut self, at_ms: u64, on: bool) {
        let at = LogTime(i64::try_from(at_ms).unwrap_or(i64::MAX));
        self.engine.set_sync_suppressed(at, on);
        self.sync_suppressed = on;
        if on {
            self.tracking_losses.clear();
        }
    }
}

fn ordered_devices(snapshot: &Snapshot) -> Vec<&openut_core::state::DeviceView> {
    let mut devices: Vec<_> = snapshot.devices.iter().collect();
    devices.sort_by_key(|device| (device.serial.is_none(), device.serial.as_ref(), device.key));
    devices
}

pub(in crate::run) fn pairing_row_visible(row: &DeviceRow, pairing: &PairingView) -> bool {
    row.connection != Connection::Disconnected
        || row.standby
        || row.serial.as_ref().is_some_and(|serial| {
            pairing.row_unpair_action(serial).is_some() || pairing.row_unpair_busy(serial)
        })
}

fn client_wifi_label(snapshot: &Snapshot, tracker: TrackerKey) -> TrackerLabel {
    let serial = snapshot
        .devices
        .iter()
        .find(|device| device.key == Some(tracker))
        .and_then(|device| device.serial.as_ref());
    let width = serial_tail_length_for_serials(snapshot.roster.iter().map(|row| &row.serial));
    let mut label = TrackerLabel {
        serial_tail: serial.map(|serial| {
            serial
                .0
                .chars()
                .skip(serial.0.chars().count().saturating_sub(width))
                .collect()
        }),
        ..TrackerLabel::default()
    };
    sanitize_label(&mut label, snapshot, serial);
    label
}

fn client_wifi_line(target: &TrackerLabel) -> String {
    let (headline, action) = text::tracker_not_linked(Language::Ja, target.serial_tail.as_deref());
    window_text_line(&headline, action)
}

fn advice_line(advice: display::ConnectionAdvice) -> String {
    let (headline, action) = text::connection_advice(Language::Ja, advice);
    window_text_line(headline, action)
}

/// One console line from a Japanese text of the main window.
fn window_text_line(headline: &str, action: &str) -> String {
    format!("{headline}。{action}").replace(['|', '\n'], "")
}

fn map_line(map: MapView) -> Option<&'static str> {
    Some(match map {
        MapView::Ready => "トラッカーマップ　準備完了",
        MapView::Needed => "セットアップが必要です。",
        MapView::Creating => "セットアップ中です。",
        MapView::Unconfirmed => "トラッカーマップを確認しています。",
        MapView::Unknown => return None,
    })
}

fn calibration_line(calibration: CalibrationView) -> Option<&'static str> {
    Some(match calibration {
        CalibrationView::Done => "キャリブレーション　校正完了",
        CalibrationView::Calibrating => "キャリブレーション　校正中",
        CalibrationView::Needed => "キャリブレーションが必要です。",
        CalibrationView::NeedsMap => "キャリブレーションにはトラッカーマップが必要です。",
        CalibrationView::Unknown => return None,
    })
}

fn device_line(tracker: &DeviceRow, snapshot: &Snapshot) -> String {
    let star = if tracker.host { "★ " } else { "" };
    let status = match (tracker.connection, tracker.state) {
        _ if tracker.standby => "スタンバイ",
        (Connection::Disconnected, _) => "未接続",
        _ if tracker.identify_stalled => "準備中",
        (_, Some(UserState::Fault)) => "異常",
        (_, Some(UserState::Waiting)) if tracker.position_estimated => "位置を推定中",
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
    sanitize_tail(label, snapshot, serial);
}

fn sanitize_tail(label: &mut TrackerLabel, snapshot: &Snapshot, serial: Option<&Serial>) {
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
    use openut_dongle::record::TrackerLabel as DongleLabel;
    use openut_runtime::setup::{SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput};
    use openut_runtime::{ConnId, DropReason, SendOutcome, Slot, Target};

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

    fn map_and_calibration(display: &TrackingDisplay) -> (MapView, CalibrationView) {
        let model = display.model();
        (model.map, model.calibration)
    }

    fn client_row(display: &TrackingDisplay) -> DeviceRow {
        display
            .model()
            .devices
            .into_iter()
            .find(|row| {
                row.serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == CLIENT_SERIAL)
            })
            .unwrap()
    }

    #[test]
    fn console_guidance_joins_the_window_texts_without_their_breaks() {
        use display::ConnectionAdvice::*;
        for (advice, line) in [
            (
                PowerOn,
                "ペアリング済みのトラッカーを待っています。使うトラッカーの電源を入れてください",
            ),
            (
                Retry,
                "トラッカーがつながっていません。電源を入れ直してください。それでもつながらないときは、新規ペアリングを開いてください",
            ),
            (
                Reconnect,
                "トラッカーがつながっていません。トラッカーの電源を入れ直してください",
            ),
            (
                Pair,
                "トラッカーがつながっていません。新規ペアリングを開いてから、トラッカーの電源ボタンを2秒長押ししてください",
            ),
            (
                FirstPair,
                "ペアリング済みのトラッカーがありません。新規ペアリングを開いてから、トラッカーの電源ボタンを2秒長押ししてください",
            ),
            (
                FirstPairHub,
                "ペアリング済みのトラッカーがありません。VIVE Hubでペアリングしてから、OpenUTを起動し直してください",
            ),
            (
                UnknownHost,
                "OpenUTの起動前につながったトラッカーがあります。すべてのトラッカーの電源を入れ直してください",
            ),
        ] {
            assert_eq!(advice_line(advice), line);
        }
        assert_eq!(
            client_wifi_line(&TrackerLabel::default()),
            "トラッカーがほかのトラッカーとつながりません。電源を入れ直してください"
        );
    }

    #[test]
    fn estimation_projection_targets_only_valid_slots_and_replaces_old_values() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        assert!(!client_row(&display).position_estimated);
        display.update_estimation([u8::MAX, 5, CLIENT.0 as u8], []);
        assert!(client_row(&display).position_estimated);
        assert!(
            !display
                .model()
                .devices
                .iter()
                .find(|row| row.host)
                .unwrap()
                .position_estimated
        );
        display.update_estimation([], []);
        assert!(!client_row(&display).position_estimated);
    }

    #[test]
    fn estimated_rows_keep_the_loss_clock_and_recovery_hint_boundaries() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(
            &mut display,
            3,
            [Event::Pose {
                tracker: HOST,
                status: PoseStatus::Ok,
            }],
        );
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            4,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Ok,
            }],
        );
        apply(
            &mut display,
            10,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Lost,
            }],
        );
        display.update_estimation([CLIENT.0 as u8], []);
        for (at, hint) in [
            (60_009, None),
            (60_010, Some(60_000)),
            (60_011, Some(60_001)),
        ] {
            assert!(display.apply(at, []).is_empty());
            let row = client_row(&display);
            assert!(row.position_estimated);
            assert_eq!(row.state, Some(UserState::Waiting));
            assert_eq!(row.tracking_loss_ms, hint);
            assert_eq!(display.model().overall, display::Overall::Waiting);
        }
        // Returning to raw tracking overrides even a stale true publication.
        apply(
            &mut display,
            60_012,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Ok,
            }],
        );
        let row = client_row(&display);
        assert!(!row.position_estimated);
        assert_eq!(row.tracking_loss_ms, None);
        assert_eq!(row.state, Some(UserState::Ok));
    }

    #[test]
    fn active_r5_and_live_preparation_override_an_estimator_publication() {
        let mut display = TrackingDisplay::new();
        let mut config = EngineConfig::default();
        config.rules.r5.enabled = true;
        config.rules.r5.wait_s = 1;
        display.engine = Engine::new(config);
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            4,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Ok,
            }],
        );
        apply(
            &mut display,
            10,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Lost,
            }],
        );
        display.update_estimation([CLIENT.0 as u8], []);
        assert!(client_row(&display).position_estimated);
        display.apply(1_011, []);
        assert_eq!(client_row(&display).state, Some(UserState::Fault));
        assert!(!client_row(&display).position_estimated);
        assert!(
            display
                .model()
                .faults
                .iter()
                .any(|fault| fault.rule == RuleId::R5)
        );

        let mut view =
            openut_runtime::Runtime::<()>::new(openut_runtime::Config::default()).snapshot();
        view.identify_stalled[usize::from(CLIENT.0)] = true;
        display.update_connection_runtime(view);
        let row = client_row(&display);
        assert!(row.identify_stalled);
        assert!(!row.position_estimated);
        assert!(display.lines().iter().any(|line| line.contains("準備中")));
    }

    #[test]
    fn tracking_loss_hint_uses_its_own_clock_only_after_this_connection_tracked() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(
            &mut display,
            3,
            [Event::Pose {
                tracker: HOST,
                status: PoseStatus::Ok,
            }],
        );
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            4,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Lost,
            }],
        );
        assert!(display.apply(100_000, []).is_empty());
        assert_eq!(client_row(&display).tracking_loss_ms, None);

        apply(
            &mut display,
            100_001,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Ok,
            }],
        );
        apply(
            &mut display,
            100_010,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Lost,
            }],
        );
        assert!(display.apply(160_009, []).is_empty());
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        assert!(display.apply(160_010, []).is_empty());
        assert_eq!(client_row(&display).tracking_loss_ms, Some(60_000));
        assert!(
            apply(
                &mut display,
                160_011,
                [Event::Pose {
                    tracker: CLIENT,
                    status: PoseStatus::RecentlyLost
                }]
            )
            .is_empty()
        );
        assert_eq!(client_row(&display).tracking_loss_ms, Some(60_001));
        assert!(
            display
                .model()
                .faults
                .iter()
                .all(|fault| fault.rule != RuleId::R5)
        );
        assert!(
            display
                .lines()
                .iter()
                .all(|line| !line.contains("止まっています") && !line.contains("スタンバイに"))
        );

        apply(
            &mut display,
            160_012,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Ok,
            }],
        );
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        apply(
            &mut display,
            160_013,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::RecentlyLost,
            }],
        );
        display.apply(220_013, []);
        assert_eq!(client_row(&display).tracking_loss_ms, Some(60_000));
        apply(
            &mut display,
            220_014,
            [Event::Pose {
                tracker: CLIENT,
                status: PoseStatus::Other(42),
            }],
        );
        assert_eq!(client_row(&display).tracking_loss_ms, None);
    }

    fn client_pose(display: &mut TrackingDisplay, at_ms: u64, status: PoseStatus) {
        apply(
            display,
            at_ms,
            [Event::Pose {
                tracker: CLIENT,
                status,
            }],
        );
    }

    fn tracked_client() -> TrackingDisplay {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        client_pose(&mut display, 4, PoseStatus::Ok);
        display
    }

    #[test]
    fn setup_hides_the_loss_hint_and_restarts_its_clock_afterwards() {
        let mut display = tracked_client();
        client_pose(&mut display, 1_000, PoseStatus::Lost);
        display.apply(91_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, Some(90_000));

        // Entering setup removes a hint that is already visible.
        display.set_sync_suppressed(91_000, true);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        for second in 92..=291 {
            client_pose(&mut display, second * 1_000, PoseStatus::Lost);
            assert_eq!(client_row(&display).tracking_loss_ms, None);
        }
        display.set_sync_suppressed(291_500, false);
        assert_eq!(client_row(&display).tracking_loss_ms, None);

        client_pose(&mut display, 292_000, PoseStatus::RecentlyLost);
        display.apply(351_999, []);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        display.apply(352_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, Some(60_000));
        // A repeated release must not restart a clock that is running again.
        display.set_sync_suppressed(352_001, false);
        display.apply(353_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, Some(61_000));
        client_pose(&mut display, 353_001, PoseStatus::Ok);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
    }

    #[test]
    fn short_losses_before_and_after_setup_do_not_add_up_to_a_hint() {
        let mut display = tracked_client();
        client_pose(&mut display, 1_000, PoseStatus::Lost);
        display.apply(51_000, []);
        display.set_sync_suppressed(51_000, true);
        display.set_sync_suppressed(52_000, false);
        client_pose(&mut display, 53_000, PoseStatus::Lost);
        display.apply(112_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        client_pose(&mut display, 112_000, PoseStatus::Ok);
        display.apply(200_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
    }

    #[test]
    fn a_tracker_that_connects_during_setup_gets_no_hint_until_setup_ends() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        display.set_sync_suppressed(3, true);
        apply(&mut display, 4, connect(CLIENT, CLIENT_SERIAL));
        client_pose(&mut display, 5, PoseStatus::Ok);
        client_pose(&mut display, 1_000, PoseStatus::Lost);
        display.apply(200_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, None);
        display.set_sync_suppressed(200_000, false);
        client_pose(&mut display, 201_000, PoseStatus::Lost);
        display.apply(261_000, []);
        assert_eq!(client_row(&display).tracking_loss_ms, Some(60_000));
    }

    #[test]
    fn loss_clock_clears_on_disconnect_reconnect_standby_and_server_stop() {
        for ending in [
            Event::TrackerRemoved {
                tracker: CLIENT,
                usb: false,
            },
            Event::Standby { tracker: CLIENT },
            Event::ServerStopped,
            Event::DongleRemoved,
        ] {
            let mut display = TrackingDisplay::new();
            start_host(&mut display, HOST_SERIAL);
            apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
            apply(
                &mut display,
                4,
                [Event::Pose {
                    tracker: CLIENT,
                    status: PoseStatus::Ok,
                }],
            );
            apply(
                &mut display,
                5,
                [Event::Pose {
                    tracker: CLIENT,
                    status: PoseStatus::Lost,
                }],
            );
            display.apply(60_005, []);
            assert_eq!(client_row(&display).tracking_loss_ms, Some(60_000));
            apply(&mut display, 60_006, [ending]);
            assert!(display.tracking_losses.is_empty());
            assert!(
                display
                    .model()
                    .devices
                    .iter()
                    .all(|row| row.tracking_loss_ms.is_none())
            );
            apply(&mut display, 60_007, [Event::ServerStarted]);
            apply(&mut display, 60_008, connect(CLIENT, CLIENT_SERIAL));
            apply(
                &mut display,
                60_009,
                [Event::Pose {
                    tracker: CLIENT,
                    status: PoseStatus::Lost,
                }],
            );
            display.apply(120_009, []);
            assert_eq!(client_row(&display).tracking_loss_ms, None);
        }
    }

    #[test]
    fn standby_row_stays_after_disconnect_and_does_not_inherit_local_failure_or_preparation() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        apply(
            &mut display,
            4,
            [Event::ClientWifiFailed { tracker: CLIENT }],
        );
        let mut runtime =
            openut_runtime::Runtime::<()>::new(openut_runtime::Config::default()).snapshot();
        runtime.identify_stalled[usize::from(CLIENT.0)] = true;
        display.update_connection_runtime(runtime);
        assert!(apply(&mut display, 5, [Event::Standby { tracker: CLIENT }]).is_empty());
        let row = client_row(&display);
        assert!(row.standby);
        assert!(!row.identify_stalled);
        assert_eq!(row.state, None);
        assert!(display.model().client_wifi_failures.is_empty());
        assert!(
            display
                .lines()
                .iter()
                .any(|line| line.contains("0002") && line.contains("スタンバイ"))
        );
        apply(
            &mut display,
            6,
            [Event::TrackerRemoved {
                tracker: CLIENT,
                usb: false,
            }],
        );
        assert!(client_row(&display).standby);
        assert!(
            display
                .lines()
                .iter()
                .any(|line| line.contains("0002") && line.contains("スタンバイ"))
        );
        assert!(
            display
                .lines()
                .iter()
                .all(|line| !line.contains("電源ボタン") && !line.contains("入れ直してください"))
        );
        apply(&mut display, 7, connect(TrackerKey(3), CLIENT_SERIAL));
        assert!(!client_row(&display).standby);
    }

    #[test]
    fn client_wifi_failure_is_per_tracker_once_and_does_not_change_m1_rules() {
        let mut display = TrackingDisplay::new();
        let mut baseline = TrackingDisplay::new();
        for current in [&mut display, &mut baseline] {
            start_host(current, HOST_SERIAL);
            apply(current, 3, connect(CLIENT, CLIENT_SERIAL));
        }
        let failure = Event::ClientWifiFailed { tracker: CLIENT };
        let advice = apply(&mut display, 4, [failure.clone()]);
        baseline.apply(4, []);
        assert_eq!(
            advice,
            ["トラッカー（…0002）がほかのトラッカーとつながりません。電源を入れ直してください"]
        );
        assert_eq!(
            display.engine.live_notices(),
            baseline.engine.live_notices()
        );
        assert_eq!(display.model().faults, baseline.model().faults);
        assert_eq!(display.model().client_wifi_failures.len(), 1);
        assert_eq!(display.model().overall, display::Overall::Fault);
        assert_eq!(
            display
                .model()
                .devices
                .iter()
                .find(|row| row
                    .serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == CLIENT_SERIAL))
                .unwrap()
                .state,
            Some(UserState::Fault)
        );
        assert!(
            !display
                .lines()
                .iter()
                .any(|line| line.contains("ほかのトラッカーと")),
            "the one-shot guidance must not repeat in periodic console status"
        );
        assert!(
            advice
                .iter()
                .all(|line| !line.contains(CLIENT_SERIAL) && !line.contains("トラッカー8"))
        );
        assert!(
            apply(
                &mut display,
                5,
                [
                    failure.clone(),
                    Event::HostAssigned { tracker: HOST },
                    failure.clone()
                ]
            )
            .is_empty()
        );
        assert_eq!(display.model().client_wifi_failures.len(), 1);

        let second = TrackerKey(3);
        apply(&mut display, 6, connect(second, "SYNTHETIC_CLIENT_0003"));
        assert_eq!(
            apply(
                &mut display,
                7,
                [Event::ClientWifiFailed { tracker: second }]
            )
            .len(),
            1
        );
        assert_eq!(display.model().client_wifi_failures.len(), 2);
        apply(
            &mut display,
            8,
            [Event::ClientLink {
                tracker: CLIENT,
                connected: true,
            }],
        );
        let remaining = display.model().client_wifi_failures;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].serial_tail.as_deref(), Some("0003"));
        assert_ne!(
            display
                .model()
                .devices
                .iter()
                .find(|row| row
                    .serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == CLIENT_SERIAL))
                .unwrap()
                .state,
            Some(UserState::Fault)
        );
        apply(
            &mut display,
            9,
            [Event::TrackerRemoved {
                tracker: second,
                usb: false,
            }],
        );
        assert!(display.model().client_wifi_failures.is_empty());
        assert_eq!(apply(&mut display, 10, [failure]).len(), 1);
        apply(&mut display, 11, [Event::DongleRemoved]);
        assert!(display.model().client_wifi_failures.is_empty());
    }

    #[test]
    fn identity_preparation_guidance_is_local_and_clears_from_the_same_runtime_snapshot() {
        let mut display = TrackingDisplay::new();
        let mut baseline = TrackingDisplay::new();
        for current in [&mut display, &mut baseline] {
            start_host(current, HOST_SERIAL);
            apply(current, 3, connect(CLIENT, CLIENT_SERIAL));
        }
        let mut view =
            openut_runtime::Runtime::<()>::new(openut_runtime::Config::default()).snapshot();
        view.identify_stalled[usize::from(CLIENT.0)] = true;
        display.update_connection_runtime(view);
        let notices = apply(
            &mut display,
            4,
            [Event::IdentifyStalled { tracker: CLIENT }],
        );
        baseline.apply(4, []);
        assert!(notices.is_empty());
        assert_eq!(
            display.engine.live_notices(),
            baseline.engine.live_notices()
        );
        assert_eq!(display.model().faults, baseline.model().faults);
        let model = display.model();
        let client = model
            .devices
            .iter()
            .find(|row| {
                row.serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == CLIENT_SERIAL)
            })
            .unwrap();
        assert!(client.identify_stalled);
        assert_eq!(client.state, Some(UserState::Waiting));
        assert!(
            model
                .devices
                .iter()
                .filter(|row| row.identify_stalled)
                .count()
                == 1
        );
        let lines = display.lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("0002") && line.contains("準備中"))
        );
        assert!(
            lines
                .iter()
                .all(|line| !line.contains("電源を入れ直してください"))
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("0001") && line.contains("準備中"))
        );

        // A late NAZZ clears the runtime flag before host selection completes.
        view.identify_stalled.fill(false);
        display.update_connection_runtime(view);
        assert!(display.apply(5, []).is_empty());
        assert!(
            display
                .model()
                .devices
                .iter()
                .all(|row| !row.identify_stalled)
        );
        assert!(display.lines().iter().all(|line| !line.contains("準備中")));

        apply(
            &mut display,
            6,
            [Event::TrackerRemoved {
                tracker: CLIENT,
                usb: false,
            }],
        );
        assert!(
            display
                .model()
                .devices
                .iter()
                .all(|row| !row.identify_stalled)
        );
    }

    #[test]
    fn unnamed_client_failure_marks_only_its_own_row_until_disconnect() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        for (at, tracker) in [(3, TrackerKey(1)), (4, TrackerKey(3))] {
            apply(
                &mut display,
                at,
                [Event::TrackerAdded {
                    tracker,
                    usb: false,
                }],
            );
        }
        apply(
            &mut display,
            5,
            [Event::ClientWifiFailed {
                tracker: TrackerKey(3),
            }],
        );
        let model = display.model();
        let unnamed = model
            .devices
            .iter()
            .filter(|row| row.serial.is_none())
            .collect::<Vec<_>>();
        assert_eq!(unnamed.len(), 2);
        assert_eq!(unnamed[0].state, Some(UserState::Waiting));
        assert_eq!(unnamed[1].state, Some(UserState::Fault));
        apply(
            &mut display,
            6,
            [Event::TrackerRemoved {
                tracker: TrackerKey(3),
                usb: false,
            }],
        );
        assert!(display.model().client_wifi_failures.is_empty());
        assert_ne!(display.model().overall, display::Overall::Fault);
    }

    #[test]
    fn client_wifi_guidance_never_shows_a_complete_or_control_serial() {
        for serial in ["A", "ABCD", "SYNTHETIC\n0002"] {
            let mut display = TrackingDisplay::new();
            start_host(&mut display, HOST_SERIAL);
            apply(&mut display, 3, connect(CLIENT, serial));
            let advice = apply(
                &mut display,
                4,
                [Event::ClientWifiFailed { tracker: CLIENT }],
            );
            assert!(!advice[0].contains(serial));
            assert!(!advice[0].contains('\n'));
            assert!(display.model().client_wifi_failures[0].hub_number.is_none());
        }
    }

    #[test]
    fn failed_slot_reuse_and_session_boundaries_clear_only_current_guidance() {
        for clear in [
            Event::TrackerAdded {
                tracker: CLIENT,
                usb: false,
            },
            Event::ServerStarted,
            Event::ServerStopped,
        ] {
            let mut display = TrackingDisplay::new();
            start_host(&mut display, HOST_SERIAL);
            apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
            let failure = Event::ClientWifiFailed { tracker: CLIENT };
            apply(&mut display, 4, [failure.clone()]);
            apply(&mut display, 5, [clear]);
            assert!(display.model().client_wifi_failures.is_empty());
            assert_eq!(apply(&mut display, 6, [failure]).len(), 1);
        }
    }

    #[test]
    fn current_map_and_saved_record_fill_the_display_model_and_console() {
        let mut display = TrackingDisplay::new();
        for (map, usable, expected) in [
            (MapView::Ready, true, CalibrationView::Done),
            (MapView::Ready, false, CalibrationView::Needed),
            (MapView::Needed, true, CalibrationView::NeedsMap),
            (MapView::Needed, false, CalibrationView::NeedsMap),
            (MapView::Unknown, true, CalibrationView::Done),
            (MapView::Unknown, false, CalibrationView::Needed),
        ] {
            display.update_map_and_calibration(map, usable, false, None);
            assert_eq!(map_and_calibration(&display), (map, expected));
        }
        display.update_map_and_calibration(MapView::Ready, true, false, None);
        assert_eq!(
            display.lines(),
            [
                WAITING,
                "トラッカーマップ　準備完了",
                "キャリブレーション　校正完了"
            ]
        );
    }

    #[test]
    fn calibration_activity_changes_only_the_status_field_and_console() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        for (map, usable, expected) in [
            (MapView::Ready, true, CalibrationView::Calibrating),
            (MapView::Ready, false, CalibrationView::Calibrating),
            (MapView::Unknown, true, CalibrationView::Calibrating),
            (MapView::Unknown, false, CalibrationView::Calibrating),
            (MapView::Needed, true, CalibrationView::NeedsMap),
            (MapView::Needed, false, CalibrationView::NeedsMap),
        ] {
            display.update_map_and_calibration(map, usable, false, None);
            let before = display.model();
            let notices = display.engine.live_notices();
            display.update_map_and_calibration(map, usable, true, None);
            let mut during = display.model();
            assert_eq!(during.calibration, expected);
            during.calibration = before.calibration;
            assert_eq!(during, before);
            assert_eq!(display.engine.live_notices(), notices);
            if expected == CalibrationView::Calibrating {
                assert!(
                    display
                        .lines()
                        .contains(&"キャリブレーション　校正中".to_owned())
                );
            }

            display.update_map_and_calibration(map, usable, false, None);
            assert_eq!(display.model(), before);
        }
    }

    #[test]
    fn setup_overrides_host_reports_until_start_outcomes_are_known() {
        for (sent, calibrating) in [(false, false), (false, true), (true, false), (true, true)] {
            let usable_status = if calibrating {
                CalibrationView::Calibrating
            } else {
                CalibrationView::Done
            };
            let mut display = TrackingDisplay::new();
            let mut setup = Setup::new(SetupConfig::default());
            let connection = SetupConnection {
                target: Target {
                    slot: Slot::new(0).expect("synthetic slot"),
                    label: DongleLabel('A'),
                },
                conn: ConnId(1),
            };
            setup.apply(
                0,
                SetupInput::Gate(SetupGate {
                    feature_enabled: true,
                    dongle_present: true,
                    hub_running: false,
                }),
            );
            setup.apply(1, SetupInput::Connected(connection));
            setup.apply(
                2,
                SetupInput::Pose {
                    connection,
                    status: PoseStatus::Ok,
                    orientation: None,
                },
            );
            setup.apply(3, SetupInput::Start);
            display.update_map_and_calibration(MapView::Ready, true, calibrating, Some(&setup));
            assert_eq!(
                map_and_calibration(&display),
                (MapView::Ready, usable_status)
            );

            let start = setup.apply(4, SetupInput::Button(connection));
            display.update_map_and_calibration(MapView::Ready, true, calibrating, Some(&setup));
            assert_eq!(
                map_and_calibration(&display),
                (MapView::Creating, CalibrationView::NeedsMap)
            );
            setup.apply(5, SetupInput::Cancel);
            display.update_map_and_calibration(MapView::Needed, true, calibrating, Some(&setup));
            assert_eq!(
                map_and_calibration(&display),
                (MapView::Unconfirmed, CalibrationView::Unknown)
            );

            let outcome = if sent {
                SendOutcome::Sent
            } else {
                SendOutcome::Dropped(DropReason::Stopped)
            };
            for output in start {
                if let SetupOutput::Send(send) = output {
                    setup.apply(
                        6,
                        SetupInput::SendResult {
                            seq: send.seq,
                            outcome,
                        },
                    );
                }
            }
            display.update_map_and_calibration(MapView::Ready, true, calibrating, Some(&setup));
            assert_eq!(
                map_and_calibration(&display),
                if sent {
                    (MapView::Needed, CalibrationView::NeedsMap)
                } else {
                    (MapView::Ready, usable_status)
                }
            );
            let restarted = Setup::new(SetupConfig::default());
            display.update_map_and_calibration(
                MapView::Ready,
                !sent,
                calibrating,
                Some(&restarted),
            );
            assert_eq!(
                map_and_calibration(&display),
                (
                    MapView::Ready,
                    if calibrating {
                        CalibrationView::Calibrating
                    } else if sent {
                        CalibrationView::Needed
                    } else {
                        CalibrationView::Done
                    }
                )
            );
        }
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
            ["トラッキングが始まりません。トラッカー（…0001）の電源だけを入れ直してください。"],
        );
        assert_eq!(display.lines(), ["★ VIVE Ultimate Tracker（…0001） 異常"]);
        assert!(display.apply(5, []).is_empty());
    }

    #[test]
    fn current_connection_facts_hide_a_same_batch_r1_raise_and_track_dongle_changes() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, HOST_SERIAL);
        let advice = display.apply_with_connection_advice(
            4,
            [Event::DongleAdded, Event::HostWifiTimedOut { host: HOST }]
                .into_iter()
                .map(Output::Event),
            false,
            true,
            true,
        );
        assert!(advice.is_empty());
        let model = display.model();
        assert_eq!(
            model.connection_advice,
            Some(display::ConnectionAdvice::UnknownHost)
        );
        assert!(model.faults.is_empty());
        assert!(
            display
                .engine
                .live_notices()
                .iter()
                .any(|notice| notice.rule == RuleId::R1)
        );

        display.apply_with_connection_advice(
            5,
            [Output::Event(Event::DongleRemoved)],
            false,
            true,
            true,
        );
        assert_eq!(display.model().connection_advice, None);
    }

    #[test]
    fn local_rows_keep_full_width_tails_but_notices_and_debug_stay_private() {
        let mut display = TrackingDisplay::new();
        start_host(&mut display, "0002");
        apply(&mut display, 3, connect(CLIENT, CLIENT_SERIAL));
        let advice = apply(&mut display, 4, [Event::HostWifiTimedOut { host: HOST }]);
        assert_eq!(
            advice,
            ["トラッキングが始まりません。★マークのトラッカーの電源だけを入れ直してください。"],
        );
        assert_eq!(
            display.lines(),
            [
                "★ VIVE Ultimate Tracker 異常",
                "VIVE Ultimate Tracker 同期中"
            ],
        );
        let model = display.model();
        assert_eq!(model.devices.len(), 2);
        assert!(
            model
                .devices
                .iter()
                .all(|row| row.label.serial_tail.is_some())
        );
        for private in ["0002", CLIENT_SERIAL] {
            assert!(
                !format!("{model:?}").contains(private),
                "display debug exposed a serial"
            );
        }
        assert!(model.devices.iter().any(|row| {
            row.serial.as_ref().is_some_and(|serial| serial.0 == "0002")
                && row.label.serial_tail.as_deref() == Some("0002")
        }));
        let Some(display::Line::Fault(fault)) = model.line else {
            panic!("expected a fault in the public display");
        };
        assert!(fault.target.serial_tail.is_none());
        assert!(
            model
                .faults
                .iter()
                .all(|row| row.target.serial_tail.is_none())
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
