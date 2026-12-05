//! Adapts the opt-in setup state machine to the run loop.

use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use openut_command::Report;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::scan::ProgressMode;
use openut_runtime::setup::{
    Failure, Saving, Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput,
    SetupSend, SetupView, Stage, StartSent,
};
use openut_runtime::{DropReason, Output, SendOutcome, SendSeq, Slot};

use super::display::input::TrackerEvents;
use super::k4::SetupSender;

#[cfg(test)]
mod button_tests;
#[cfg(test)]
mod calibration_tests;
#[path = "../ui/operation_reason.rs"]
mod operation_reason;
#[cfg(any(windows, test))]
mod readiness;
#[cfg(any(windows, test))]
mod ui;

#[cfg(windows)]
use super::setup_cue::{SetupCue, SetupCues};
#[cfg(windows)]
pub(super) use readiness::probe_source;
#[cfg(windows)]
pub(in crate::run) use ui::SetupUiRuntime;
#[cfg(any(windows, test))]
pub use ui::{SetupAction, SetupSnapshot};
#[cfg(any(windows, test))]
pub(in crate::run) use ui::{SetupUiControl, channel};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupStartError {
    Blocked(Failure),
    RestartRequired(Failure),
    AwaitingOutcome,
}

pub(super) fn start_error(reason: openut_runtime::operations::BlockReason) -> SetupStartError {
    use openut_runtime::operations::BlockReason;
    let failure = super::send_safety::setup_block(reason);
    if matches!(reason, BlockReason::HubRunning | BlockReason::Stopped(_)) {
        SetupStartError::RestartRequired(failure)
    } else {
        SetupStartError::Blocked(failure)
    }
}

pub(super) const CONSOLE_GUIDE: &str = "セットアップの操作: start（開始）、select <表示された枠の番号>（ホストを選ぶ）、center（中心を決める）、cancel（取り消す）。ホストを選ぶと、現在のトラッカーマップが消えます。";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Control {
    Start,
    Select(Slot),
    Center,
    FinishArea,
    Cancel,
    Help,
}

fn parse_control(line: &str) -> Control {
    match line.split_ascii_whitespace().collect::<Vec<_>>().as_slice() {
        ["start"] => Control::Start,
        ["select", number] => number
            .parse()
            .ok()
            .and_then(Slot::new)
            .map_or(Control::Help, Control::Select),
        ["center"] => Control::Center,
        ["finish-area"] => Control::FinishArea,
        ["cancel"] => Control::Cancel,
        _ => Control::Help,
    }
}

pub(super) struct SetupRuntime {
    flow: Setup,
    console: Receiver<Control>,
    button_progress: bool,
    gate: Option<SetupGate>,
    connections: [Option<SetupConnection>; Slot::COUNT],
    host: Option<SetupConnection>,
    pending_host: Option<SetupConnection>,
    sends: Vec<SetupSend>,
    effects: Vec<SetupOutput>,
    next_display_ms: u64,
    show_help: bool,
    show_pending_start: bool,
    start_blocked: Option<Failure>,
    #[cfg(windows)]
    cue_sender: Option<mpsc::SyncSender<SetupCue>>,
    #[cfg(windows)]
    cues: SetupCues,
}

impl SetupRuntime {
    pub(in crate::run) fn new(config: SetupConfig) -> Self {
        let (_sender, console) = mpsc::channel();
        Self::with_console(config, console)
    }

    pub(super) fn open(config: SetupConfig) -> io::Result<Self> {
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let (sender, console) = mpsc::sync_channel(8);
        thread::Builder::new()
            .name("openut-setup-console".into())
            .spawn(move || {
                for line in stdin.lock().lines().map_while(Result::ok) {
                    if sender.send(parse_control(&line)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self::with_console(config, console))
    }

    fn with_console(config: SetupConfig, console: Receiver<Control>) -> Self {
        Self {
            flow: Setup::new(config),
            console,
            button_progress: config.scan.progress_mode() == ProgressMode::Button,
            gate: None,
            connections: [None; Slot::COUNT],
            host: None,
            pending_host: None,
            sends: Vec::new(),
            effects: Vec::new(),
            next_display_ms: 0,
            show_help: true,
            show_pending_start: false,
            start_blocked: None,
            #[cfg(windows)]
            cue_sender: None,
            #[cfg(windows)]
            cues: SetupCues::default(),
        }
    }

    pub(super) fn flow(&self) -> &Setup {
        &self.flow
    }

    /// Setup owns physical presses throughout its stages, including its result screens.
    pub(super) fn reserves_buttons(&self) -> bool {
        self.flow.view().stage != Stage::Idle
    }

    pub(super) fn observe_button(
        &mut self,
        at_ms: u64,
        input: SetupInput,
    ) -> Option<SetupConnection> {
        let previous = self.flow.view().stage;
        self.apply(at_ms, input);
        if previous == Stage::Identify && self.flow.view().stage == Stage::Starting {
            let host = self.connection_by_label(self.flow.view().host)?;
            self.pending_host = Some(host);
            Some(host)
        } else {
            None
        }
    }

    pub(super) fn blocks_calibration(&self) -> bool {
        let view = self.flow.view();
        view.failure.is_none()
            && !view.cancelled
            && matches!(
                view.stage,
                Stage::Starting
                    | Stage::Center
                    | Stage::LowIntro
                    | Stage::LowScan
                    | Stage::HighIntro
                    | Stage::HighScan
                    | Stage::Refining
                    | Stage::Result
                    | Stage::Saving
            )
    }

    pub(super) fn apply(&mut self, at_ms: u64, input: SetupInput) {
        #[cfg(windows)]
        let previous = self.cue_sender.as_ref().map(|_| self.flow.view());
        for output in self.flow.apply(at_ms, input) {
            match output {
                SetupOutput::Send(send) => self.sends.push(send),
                // poll_control reserves the selection before any setup sends.
                SetupOutput::ChangeHost(_) => {}
                _ => self.effects.push(output),
            }
        }
        #[cfg(windows)]
        if let Some((sender, previous)) = self.cue_sender.as_ref().zip(previous) {
            self.cues.emit(at_ms, previous, self.flow.view(), |cue| {
                let _ = sender.try_send(cue);
            });
        }
    }

    pub(super) fn update_connections(&mut self, at_ms: u64, tracking: &TrackerEvents) {
        self.apply(at_ms, SetupInput::AttachedTrackers(tracking.has_attached()));
        let connections = tracking.setup_connections();
        for (previous, new) in self.connections.into_iter().zip(connections) {
            if previous == new {
                continue;
            }
            if let Some(connection) = previous {
                self.apply(at_ms, SetupInput::Disconnected(connection));
            }
            if let Some(connection) = new {
                self.apply(at_ms, SetupInput::Connected(connection));
            }
        }
        self.connections = connections;
        let host = tracking.setup_current_host();
        if self.host != host {
            self.host = host;
            self.apply(at_ms, SetupInput::CurrentHost(host));
        }
    }

    pub(super) fn set_gate(&mut self, at_ms: u64, gate: SetupGate) {
        if self.gate != Some(gate) {
            self.gate = Some(gate);
            self.apply(at_ms, SetupInput::Gate(gate));
        }
    }

    /// Reads the console alternative to a physical button press.
    /// Returns the connection selected as creation host on the first button action.
    #[cfg(test)]
    pub(super) fn poll_control(&mut self, at_ms: u64) -> Option<SetupConnection> {
        let Ok(control) = self.console.try_recv() else {
            return None;
        };
        self.control(at_ms, control)
    }

    pub(super) fn poll_control_checked(
        &mut self,
        at_ms: u64,
        operations: openut_runtime::operations::Operations,
        gate: impl FnOnce() -> openut_runtime::operations::Gate,
    ) -> Option<SetupConnection> {
        let Ok(control) = self.console.try_recv() else {
            return None;
        };
        if control == Control::Start {
            match self.start_checked(at_ms, operations, gate()) {
                Ok(()) => {}
                Err(SetupStartError::AwaitingOutcome) => self.show_pending_start = true,
                Err(
                    SetupStartError::Blocked(reason) | SetupStartError::RestartRequired(reason),
                ) => {
                    self.start_blocked = Some(reason);
                }
            }
            None
        } else {
            self.control(at_ms, control)
        }
    }

    fn control(&mut self, at_ms: u64, control: Control) -> Option<SetupConnection> {
        let view = self.flow.view();
        match control {
            Control::Start if self.pending_host.is_none() => self.apply(at_ms, SetupInput::Start),
            Control::Start => self.show_pending_start = true,
            Control::Cancel => self.apply(at_ms, SetupInput::Cancel),
            Control::Select(slot) if view.stage == Stage::Identify => {
                if let Some(connection) = self.connections[slot.index()] {
                    self.apply(at_ms, SetupInput::Button(connection));
                    if self.flow.view().stage == Stage::Starting {
                        self.pending_host = Some(connection);
                        return Some(connection);
                    }
                }
            }
            Control::Center if view.stage == Stage::Center => {
                if let Some(connection) = self.connection_by_label(view.host) {
                    self.apply(at_ms, SetupInput::Button(connection));
                }
            }
            Control::FinishArea
                if self.button_progress
                    && matches!(view.stage, Stage::LowScan | Stage::HighScan)
                    && view.area.is_some()
                    && !view.area_done
                    && view.failure.is_none()
                    && !view.cancelled =>
            {
                if let Some(connection) = self.connection_by_label(view.host) {
                    self.apply(at_ms, SetupInput::Button(connection));
                }
            }
            _ => self.show_help = true,
        }
        None
    }

    #[cfg(windows)]
    pub(super) fn attach_ui(&mut self, ui: &SetupUiRuntime) {
        self.cue_sender = Some(ui.cue_sender());
    }

    pub(super) fn start_from_ui(&mut self, at_ms: u64) -> Result<(), SetupStartError> {
        if let Some(reason) = self.flow.start_block() {
            return Err(SetupStartError::Blocked(reason));
        }
        if self.pending_host.is_some() {
            return Err(SetupStartError::AwaitingOutcome);
        }
        self.apply(at_ms, SetupInput::Start);
        Ok(())
    }

    pub(super) fn start_checked(
        &mut self,
        at_ms: u64,
        operations: openut_runtime::operations::Operations,
        gate: openut_runtime::operations::Gate,
    ) -> Result<(), SetupStartError> {
        use openut_runtime::operations::{Decision, Operation};
        match operations.decide(Operation::Setup, gate) {
            Decision::Allow => self.start_from_ui(at_ms),
            Decision::Ignore => Ok(()),
            Decision::Block(reason) => Err(start_error(reason)),
        }
    }

    #[cfg(windows)]
    pub(super) fn host_slot(&self) -> Option<Slot> {
        self.connection_by_label(self.flow.view().host)
            .map(|connection| connection.target.slot)
    }

    /// Checks persistent storage before handing the staged start to transport.
    pub(super) fn prepare_selected_host(
        &mut self,
        at_ms: u64,
        persist: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        if let Err(error) = persist() {
            // None of these intents have left the adapter. Resolve the start
            // inside the state machine and keep the previous host reserved.
            for send in std::mem::take(&mut self.sends) {
                self.outcome(at_ms, send.seq, SendOutcome::Dropped(DropReason::Stopped));
            }
            self.pending_host = None;
            self.apply(at_ms, SetupInput::CurrentHost(self.host));
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn reconcile_host(
        &mut self,
        at_ms: u64,
        tracking: &mut TrackerEvents,
    ) -> Vec<Output> {
        let controlled = self
            .flow
            .operation_active()
            .then(|| self.connection_by_label(self.flow.view().host))
            .flatten();
        let mut outputs = tracking.setup_control(at_ms, controlled);
        let Some(host) = self.pending_host else {
            return outputs;
        };
        outputs.extend(match self.flow.view().start_sent {
            StartSent::Pending => Vec::new(),
            StartSent::Maybe => {
                self.pending_host = None;
                tracking.setup_select_host(at_ms, host)
            }
            StartSent::No | StartSent::NotYet => {
                self.pending_host = None;
                tracking.setup_release_host(at_ms)
            }
        });
        outputs
    }

    fn connection_by_label(&self, label: Option<TrackerLabel>) -> Option<SetupConnection> {
        self.connections
            .iter()
            .flatten()
            .find(|connection| Some(connection.target.label) == label)
            .copied()
    }

    pub(super) fn take_effects(&mut self) -> Vec<SetupOutput> {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn print(&mut self, at_ms: u64, out: &mut impl Write) -> io::Result<()> {
        if std::mem::take(&mut self.show_help) {
            writeln!(out, "{CONSOLE_GUIDE}")?;
            if self.button_progress {
                writeln!(
                    out,
                    "いまのエリアを終えるには finish-area を入力してください。"
                )?;
            }
        }
        if std::mem::take(&mut self.show_pending_start) {
            writeln!(out, "前回のセットアップの送信結果を確認しています。")?;
        }
        if let Some(reason) = self.start_blocked.take() {
            let mut view = self.flow.view();
            view.failure = Some(reason);
            writeln!(out, "セットアップ 手順 {}: {}", view.step, status(view))?;
        }
        if at_ms < self.next_display_ms {
            return Ok(());
        }
        self.next_display_ms = at_ms.saturating_add(1_000);
        let view = self.flow.view();
        if view.stage == Stage::Identify {
            write!(out, "枠の番号:")?;
            for connection in self.connections.iter().flatten() {
                write!(out, " {}", connection.target.slot.number())?;
            }
            writeln!(out)?;
        }
        if view.stage != Stage::Idle || view.failure.is_some() || view.cancelled {
            writeln!(out, "セットアップ 手順 {}: {}", view.step, status(view))?;
        }
        if let Some(area) = view.area {
            writeln!(
                out,
                "エリア {} / 8、印 {:?} / 3",
                area.index + 1,
                view.marks
            )?;
        }
        Ok(())
    }
}

impl SetupSender for SetupRuntime {
    fn blocks_rewake(&self) -> bool {
        self.flow.operation_active()
    }

    fn take_sends(&mut self) -> Vec<SetupSend> {
        std::mem::take(&mut self.sends)
    }

    fn assemble(
        &self,
        send: SetupSend,
        tracker: &TrackerEvents,
        country: [u8; 2],
    ) -> Result<Vec<Report>, DropReason> {
        if !self.is_current(send) {
            return Err(DropReason::Stopped);
        }
        let address = tracker
            .setup_address(send.connection)
            .ok_or(DropReason::Disconnected)?;
        send.build(address, country)
            .and_then(Result::ok)
            .ok_or(DropReason::Stopped)
    }

    fn is_current(&self, send: SetupSend) -> bool {
        self.flow.is_current(send)
    }

    fn outcome(&mut self, at_ms: u64, seq: SendSeq, outcome: SendOutcome) {
        self.apply(at_ms, SetupInput::SendResult { seq, outcome });
    }
}

fn status(view: SetupView) -> &'static str {
    if let Some(failure) = view.failure {
        return match failure {
            Failure::Conflict(reason) => operation_reason::conflict(reason).0,
            Failure::DongleStopped => operation_reason::DONGLE_STOPPED.0,
            Failure::HubRunning | Failure::HubAppeared => "VIVE Hub が動いています",
            Failure::DongleRemoved => "ドングルが接続されていません",
            Failure::HostDisconnected => "ホストとの接続が切れました",
            Failure::NotTracking | Failure::TrackingNotRecovered => {
                "トラッカーが位置を出せませんでした"
            }
            Failure::TimedOut => "時間内に完了できませんでした",
            Failure::SaveFailed => "トラッカーマップを保存できませんでした",
            Failure::SendingDisabled => "セットアップを開始できませんでした",
            Failure::CaptureOverflow => "ドングルへの送信が停止しています",
            Failure::NoTrackers => "つながっているトラッカーがありません",
            Failure::AttachedTrackers => "OpenUTの起動前につながったトラッカーがあります",
        };
    }
    if view.cancelled {
        return "取り消しました";
    }
    match view.stage {
        Stage::Idle => "開始を待っています",
        Stage::Identify => "トラッカーを選んでください",
        Stage::Starting => "トラッカーが位置を出すまで待っています",
        Stage::Center => "トラッカーを水平に持って中心を決めてください",
        Stage::LowIntro => "しゃがんでください",
        Stage::LowScan => "低い位置で周囲をスキャンしてください",
        Stage::HighIntro => "立ってください",
        Stage::HighScan => "高い位置で周囲をスキャンしてください",
        Stage::Refining => "トラッカーマップを仕上げています",
        Stage::Result => "スキャンの結果が出ました",
        Stage::Saving => "トラッカーマップを保存しています",
        Stage::Done => "トラッカーマップを保存しました",
        Stage::SaveUnconfirmed if view.saving == Some(Saving::Unknown) => {
            "トラッカーマップの保存を確かめられませんでした。トラッキングできればそのまま使えます。できなければ、もう一度セットアップしてください。"
        }
        Stage::SaveUnconfirmed => "トラッカーマップの保存を確かめています",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::SyncSender;
    use std::time::Duration;

    use openut_core::display::{CalibrationView, MapView};
    use openut_core::event::PoseStatus;
    use openut_runtime::setup::scan::{ScanConfig, ScanSettings};
    use openut_runtime::setup::{AreaOutcome, MapReport, SetupSendKind};
    use openut_runtime::{ConnId, Target};
    use openut_space::Quat;

    use super::*;

    #[test]
    fn attached_connections_block_the_real_console_start_until_all_request_wifi() {
        use openut_dongle::record::RawReport;

        let mut tracking = TrackerEvents::trial();
        tracking.start(0);
        let mut bytes = vec![0x28, 0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
        let mut pose = [0; 37];
        pose[36] = 2;
        bytes.extend_from_slice(&pose);
        let mut second = bytes.clone();
        second[4] = 0xa1;
        second[8] = 2;
        tracking.report(&RawReport {
            mono_us: 1_000,
            wall_ms: 0,
            bytes,
        });
        tracking.report(&RawReport {
            mono_us: 1_000,
            wall_ms: 0,
            bytes: second,
        });
        assert!(tracking.has_attached());
        fn console_start(
            setup: &mut SetupRuntime,
            tracking: &TrackerEvents,
            sender: &SyncSender<Control>,
            at_ms: u64,
        ) {
            let operations = crate::run::send_safety::operation_state(tracking, Some(setup), None);
            let gate = crate::run::send_safety::operation_gate(
                crate::run::operation_scope(openut_command::FeatureSet::all().restricted_to(&[
                    openut_command::Operation::Tracking,
                    openut_command::Operation::Setup,
                ])),
                None,
                false,
                true,
                setup.flow().has_trackers(),
                tracking.has_attached(),
            );
            sender.send(Control::Start).unwrap();
            assert_eq!(setup.poll_control_checked(at_ms, operations, || gate), None);
        }
        let (sender, console) = mpsc::sync_channel(1);
        let mut setup = SetupRuntime::with_console(SetupConfig::default(), console);
        setup.set_gate(
            1,
            SetupGate {
                feature_enabled: true,
                dongle_present: true,
                hub_running: false,
            },
        );
        setup.update_connections(1, &tracking);
        let connection = setup.connections[0].unwrap();
        setup.apply(
            1,
            SetupInput::Pose {
                connection,
                status: PoseStatus::Ok,
                orientation: Some(Quat::IDENTITY),
            },
        );
        assert_eq!(setup.flow.start_block(), Some(Failure::AttachedTrackers));
        console_start(&mut setup, &tracking, &sender, 2);
        assert_eq!(setup.flow.view().stage, Stage::Idle);
        assert!(setup.sends.is_empty());

        // One WS leaves the other tracker in Attached, so setup is still blocked.
        let bytes = vec![0x28, 0, 0, 0, 0xa0, 0, 0, 0, 1, 1, 1, 2, b'W', b'S'];
        tracking.report(&RawReport {
            mono_us: 3_000,
            wall_ms: 0,
            bytes,
        });
        setup.update_connections(3, &tracking);
        assert_eq!(setup.flow.start_block(), Some(Failure::AttachedTrackers));
        console_start(&mut setup, &tracking, &sender, 4);
        assert!(setup.sends.is_empty());

        // All adoption has ended after the second WS, without replacing either epoch.
        let bytes = vec![0x28, 0, 0, 0, 0xa1, 0, 0, 0, 2, 1, 1, 2, b'W', b'S'];
        tracking.report(&RawReport {
            mono_us: 5_000,
            wall_ms: 0,
            bytes,
        });
        setup.update_connections(5, &tracking);
        assert!(!tracking.has_attached());
        assert_eq!(setup.connections[0], Some(connection));
        assert_eq!(setup.flow.start_block(), None);
        console_start(&mut setup, &tracking, &sender, 6);
        assert_eq!(setup.flow.view().stage, Stage::Identify);
    }

    pub(super) fn start_scan(
        progress: ProgressMode,
    ) -> (SetupRuntime, SyncSender<Control>, SetupConnection) {
        let config = SetupConfig {
            scan: ScanConfig::try_from(ScanSettings {
                progress,
                area_timer: Duration::from_millis(10),
                turn_hold: Duration::ZERO,
                ..ScanSettings::default()
            })
            .unwrap(),
            settle_ms: 0,
            intro_ms: 1,
            refine_wait_ms: 1,
            save_delay_ms: 1,
            save_wait_ms: 10,
            ..SetupConfig::default()
        };
        let (sender, console) = mpsc::sync_channel(1);
        let mut setup = SetupRuntime::with_console(config, console);
        let connection = SetupConnection {
            target: Target {
                slot: Slot::new(0).unwrap(),
                label: TrackerLabel('A'),
            },
            conn: ConnId(1),
        };
        setup.connections[0] = Some(connection);
        setup.set_gate(
            0,
            SetupGate {
                feature_enabled: true,
                dongle_present: true,
                hub_running: false,
            },
        );
        setup.apply(0, SetupInput::Connected(connection));
        let pose = SetupInput::Pose {
            connection,
            status: PoseStatus::Ok,
            orientation: Some(Quat::new(
                std::f64::consts::FRAC_1_SQRT_2,
                -std::f64::consts::FRAC_1_SQRT_2,
                0.0,
                0.0,
            )),
        };
        setup.apply(0, pose);
        setup.apply(1, SetupInput::Start);
        setup.take_sends();
        sender
            .send(Control::Select(connection.target.slot))
            .unwrap();
        assert_eq!(setup.poll_control(2), Some(connection));
        let start = setup.take_sends();
        assert_eq!(start.len(), 3);
        for send in start {
            setup.outcome(3, send.seq, SendOutcome::Sent);
        }
        setup.apply(
            4,
            SetupInput::Map {
                connection,
                report: MapReport::Status(2),
            },
        );
        setup.apply(5, pose);
        assert_eq!(setup.flow().view().stage, Stage::Center);
        sender.send(parse_control("finish-area")).unwrap();
        assert_eq!(setup.poll_control(5), None);
        assert_eq!(setup.flow().view().stage, Stage::Center);
        sender.send(Control::Center).unwrap();
        assert_eq!(setup.poll_control(6), None);
        setup.apply(7, SetupInput::Tick);
        assert_eq!(setup.flow().view().stage, Stage::LowScan);
        (setup, sender, connection)
    }

    #[test]
    fn setup_log_effects_reach_the_application_queue_once_without_private_values() {
        use openut_runtime::setup::{SetupLog, SetupLogKind};

        let (mut setup, _sender, connection) = start_scan(ProgressMode::Pose);
        setup.take_effects();
        setup.take_sends();
        for (at_ms, kind, digits, token) in
            [(8, 83, 2, "p83"), (9, 83, 3, "p083"), (10, 0, 2, "p00")]
        {
            setup.apply(
                at_ms,
                SetupInput::UnknownNotice {
                    connection,
                    kind,
                    digits,
                },
            );
            let effects = setup.take_effects();
            assert_eq!(
                effects,
                vec![SetupOutput::Log(Box::new(SetupLog {
                    at_ms,
                    elapsed_ms: at_ms - 1,
                    host: Some(connection.target),
                    kind: SetupLogKind::UnknownNotice { kind, digits },
                }))],
            );
            let SetupOutput::Log(line) = &effects[0] else {
                panic!("expected a setup log effect");
            };
            assert_eq!(
                line.to_string(),
                format!(
                    "setup: at_ms={at_ms} elapsed_ms={} host=A slot=0 unknown_notice={token}",
                    at_ms - 1
                )
            );
            assert!(setup.take_effects().is_empty());
            assert!(setup.take_sends().is_empty());
        }
    }

    #[test]
    fn setup_controls_require_explicit_operations() {
        assert_eq!(parse_control("start"), Control::Start);
        assert_eq!(
            parse_control("select 4"),
            Control::Select(Slot::new(4).unwrap())
        );
        assert_eq!(parse_control("center"), Control::Center);
        assert_eq!(parse_control("finish-area"), Control::FinishArea);
        assert_eq!(parse_control("cancel"), Control::Cancel);
        for command in [
            "",
            "setup",
            "select",
            "select 5",
            "select 0 1",
            "center 1",
            "finish-area 1",
        ] {
            assert_eq!(parse_control(command), Control::Help, "{command}");
        }
    }

    #[test]
    fn finish_area_completes_only_active_scans_in_button_mode() {
        for progress in [
            ProgressMode::Pose,
            ProgressMode::Timer,
            ProgressMode::Button,
        ] {
            let (mut setup, console, _) = start_scan(progress);
            let mut output = Vec::new();
            setup.print(7, &mut output).unwrap();
            let output = String::from_utf8(output).unwrap();
            assert_eq!(
                output.contains("finish-area"),
                progress == ProgressMode::Button
            );

            console.send(parse_control("finish-area")).unwrap();
            assert_eq!(setup.poll_control(8), None);
            assert_eq!(
                setup.flow().view().areas[0],
                if progress == ProgressMode::Button {
                    AreaOutcome::Done
                } else {
                    AreaOutcome::Todo
                }
            );
            if progress != ProgressMode::Button {
                continue;
            }

            // A second command while the completed area is still displayed
            // must not also complete the next area.
            console.send(parse_control("finish-area")).unwrap();
            setup.poll_control(9);
            assert_eq!(setup.flow().view().areas[1], AreaOutcome::Todo);
            for index in 1..=4 {
                let at_ms = 10 + 2 * index as u64;
                setup.apply(at_ms, SetupInput::Tick);
                assert_eq!(setup.flow().view().area.unwrap().index as usize, index);
                if index == 4 {
                    assert_eq!(setup.flow().view().stage, Stage::HighScan);
                }
                console.send(parse_control("finish-area")).unwrap();
                assert_eq!(setup.poll_control(at_ms + 1), None);
                assert_eq!(setup.flow().view().areas[index], AreaOutcome::Done);
            }
        }
    }

    #[test]
    fn console_distinguishes_waiting_for_save_from_an_unknown_result() {
        let (mut setup, _, host) = start_scan(ProgressMode::Timer);
        let save = (8..=100)
            .find_map(|at_ms| {
                setup.apply(at_ms, SetupInput::Tick);
                setup
                    .take_sends()
                    .into_iter()
                    .find(|send| send.kind == SetupSendKind::SaveMap)
            })
            .expect("synthetic scan reached the saving step");
        setup.outcome(save.at_ms + 1, save.seq, SendOutcome::Sent);
        let deadline = save.at_ms + 10;
        setup.apply(deadline, SetupInput::Tick);

        for (at_ms, expected, message) in [
            (
                deadline,
                Saving::Unconfirmed,
                "トラッカーマップの保存を確かめています",
            ),
            (
                deadline + 1_000,
                Saving::Unknown,
                "トラッカーマップの保存を確かめられませんでした",
            ),
        ] {
            if expected == Saving::Unknown {
                setup.apply(deadline + 1, SetupInput::Disconnected(host));
            }
            let view = setup.flow().view();
            assert_eq!(view.stage, Stage::SaveUnconfirmed);
            assert_eq!(view.saving, Some(expected));
            assert_eq!(
                setup.flow().display(MapView::Ready, CalibrationView::Done),
                (MapView::Unconfirmed, CalibrationView::Needed)
            );
            let mut output = Vec::new();
            setup.print(at_ms, &mut output).unwrap();
            let output = String::from_utf8(output).unwrap();
            assert!(output.contains(message), "{output}");
            if expected == Saving::Unknown {
                assert!(output.contains("トラッキングできればそのまま使えます"));
                assert!(output.contains("もう一度セットアップしてください"));
                assert!(!output.contains("保存を確かめています"));
            }
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use openut_runtime::operations::{Conflict, Gate, Operations, Scope, StopReason};

    fn gate() -> Gate {
        Gate {
            scope: Scope {
                setup: true,
                ..Scope::default()
            },
            dongle_present: true,
            has_trackers: true,
            ..Gate::default()
        }
    }

    #[test]
    fn console_and_ui_start_share_reason_priority_without_mutating_the_attempt() {
        let (sender, console) = mpsc::sync_channel(1);
        let mut setup = SetupRuntime::with_console(SetupConfig::default(), console);
        let initial = setup.flow().view();
        let busy = Operations {
            pairing: true,
            ..Operations::default()
        };
        assert_eq!(
            setup.start_checked(1, busy, gate()),
            Err(SetupStartError::Blocked(Failure::Conflict(
                Conflict::Pairing
            )))
        );
        sender.send(Control::Start).unwrap();
        assert!(setup.poll_control_checked(2, busy, gate).is_none());
        assert_eq!(
            setup.start_blocked,
            Some(Failure::Conflict(Conflict::Pairing))
        );
        assert_eq!(setup.flow().view(), initial);
        assert!(setup.take_sends().is_empty());

        let stopped = Gate {
            stopped: Some(StopReason::DongleRemoved),
            dongle_present: false,
            ..gate()
        };
        assert_eq!(
            setup.start_checked(3, busy, stopped),
            Err(SetupStartError::RestartRequired(Failure::DongleStopped))
        );
        assert_eq!(setup.flow().view(), initial);
        assert!(setup.take_sends().is_empty());
        let attached = Gate {
            has_attached: true,
            ..gate()
        };
        assert_eq!(
            setup.start_checked(4, Operations::default(), attached),
            Err(SetupStartError::Blocked(Failure::AttachedTrackers))
        );
    }

    #[test]
    fn repeated_start_is_ignored_and_cancel_releases_setup_occupation() {
        let (mut setup, _sender, _) = super::tests::start_scan(ProgressMode::Button);
        assert!(setup.flow().operation_active());
        setup.take_sends();
        let view = setup.flow().view();
        let operations = Operations {
            setup: setup.flow().operation_active(),
            ..Operations::default()
        };
        assert_eq!(setup.start_checked(100, operations, gate()), Ok(()));
        assert_eq!(setup.flow().view(), view);
        assert!(setup.take_sends().is_empty());
        setup.apply(101, SetupInput::Cancel);
        assert!(!setup.flow().operation_active());
    }
}
