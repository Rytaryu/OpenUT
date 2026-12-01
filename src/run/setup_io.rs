//! Adapts the opt-in setup state machine to the run loop.

use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use openut_command::Report;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::{
    Failure, Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput, SetupSend,
    SetupView, Stage, StartSent,
};
use openut_runtime::{DropReason, Output, SendOutcome, SendSeq, Slot};

use super::display::input::TrackerEvents;
use super::k4::SetupSender;

pub(super) const CONSOLE_GUIDE: &str = "セットアップの操作: start（開始）、select <表示された枠の番号>（ホストを選ぶ）、center（中心を決める）、cancel（取り消す）。ホストを選ぶと、現在のトラッカーマップが消えます。";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Control {
    Start,
    Select(Slot),
    Center,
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
        ["cancel"] => Control::Cancel,
        _ => Control::Help,
    }
}

pub(super) struct SetupRuntime {
    flow: Setup,
    console: Receiver<Control>,
    gate: Option<SetupGate>,
    connections: [Option<SetupConnection>; Slot::COUNT],
    host: Option<SetupConnection>,
    pending_host: Option<SetupConnection>,
    sends: Vec<SetupSend>,
    effects: Vec<SetupOutput>,
    next_display_ms: u64,
    show_help: bool,
    show_pending_start: bool,
}

impl SetupRuntime {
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
        Ok(Self {
            flow: Setup::new(config),
            console,
            gate: None,
            connections: [None; Slot::COUNT],
            host: None,
            pending_host: None,
            sends: Vec::new(),
            effects: Vec::new(),
            next_display_ms: 0,
            show_help: true,
            show_pending_start: false,
        })
    }

    pub(super) fn flow(&self) -> &Setup {
        &self.flow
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
        for output in self.flow.apply(at_ms, input) {
            match output {
                SetupOutput::Send(send) => self.sends.push(send),
                // poll_control reserves the selection before any setup sends.
                SetupOutput::ChangeHost(_) => {}
                _ => self.effects.push(output),
            }
        }
    }

    pub(super) fn update_connections(&mut self, at_ms: u64, tracking: &TrackerEvents) {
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

    /// Reads explicit console actions until the physical button report is verified.
    /// Returns the connection selected as creation host on the first button action.
    pub(super) fn poll_control(&mut self, at_ms: u64) -> Option<SetupConnection> {
        let Ok(control) = self.console.try_recv() else {
            return None;
        };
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
            _ => self.show_help = true,
        }
        None
    }

    pub(super) fn reconcile_host(
        &mut self,
        at_ms: u64,
        tracking: &mut TrackerEvents,
    ) -> Vec<Output> {
        let Some(host) = self.pending_host else {
            return Vec::new();
        };
        match self.flow.view().start_sent {
            StartSent::Pending => Vec::new(),
            StartSent::Maybe => {
                self.pending_host = None;
                tracking.setup_select_host(at_ms, host)
            }
            StartSent::No | StartSent::NotYet => {
                self.pending_host = None;
                tracking.setup_release_host(at_ms)
            }
        }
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
        }
        if std::mem::take(&mut self.show_pending_start) {
            writeln!(out, "前回のセットアップの送信結果を確認しています。")?;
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
            Failure::HubRunning => "VIVE Hub が動いています",
            Failure::DongleRemoved => "ドングルが接続されていません",
            Failure::HostDisconnected => "ホストとの接続が切れました",
            Failure::NotTracking => "トラッカーが位置を出せませんでした",
            Failure::TimedOut => "時間内に完了できませんでした",
            Failure::SaveFailed => "トラッカーマップを保存できませんでした",
            Failure::SendingDisabled => "ドングルへの送信が停止しています",
            Failure::NoTrackers => "つながっているトラッカーがありません",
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
        Stage::SaveUnconfirmed => "トラッカーマップの保存を確かめています",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_controls_require_explicit_operations() {
        assert_eq!(parse_control("start"), Control::Start);
        assert_eq!(
            parse_control("select 4"),
            Control::Select(Slot::new(4).unwrap())
        );
        assert_eq!(parse_control("center"), Control::Center);
        assert_eq!(parse_control("cancel"), Control::Cancel);
        for command in ["", "setup", "select", "select 5", "select 0 1", "center 1"] {
            assert_eq!(parse_control(command), Control::Help, "{command}");
        }
    }
}
