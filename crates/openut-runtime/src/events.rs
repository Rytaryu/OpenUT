//! Inputs and outputs of tracker coordination. Output commands hold intent, never payloads.

use std::fmt;

use openut_command::{CommandId, SetupIntent};
use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::Serial;

use crate::pairing::PairingSend;
use crate::power::PowerSend;
use crate::validity::{DropReason, Slot, Target, Validity};
use crate::wake::WakeSend;

#[derive(Clone, Eq, PartialEq)]
pub enum Input<W = ()> {
    DongleAdded,
    DongleRemoved,
    Stopped,
    Connected(Target),
    Attached(Target),
    Disconnected(Slot),
    /// One accepted NA-prefixed device-information field, without its private value.
    IdentityField(Slot),
    IdentityComplete(Slot),
    Serial {
        slot: Slot,
        serial: Serial,
    },
    Firmware {
        slot: Slot,
        firmware: String,
    },
    HostClaim {
        slot: Slot,
        host: bool,
    },
    MapReady {
        slot: Slot,
        ready: bool,
    },
    HostWifi(Slot, W),
    WifiRequest(Slot),
    WifiConnected {
        slot: Slot,
        connected: bool,
    },
    Pose {
        slot: Slot,
        status: PoseStatus,
    },
    /// The decoder discards other trackers' subject identifiers before this input.
    TrackerStatus {
        slot: Slot,
        own: bool,
        code: u16,
    },
    PowerOff(Slot),
    Reset(Slot),
}

impl<W> fmt::Debug for Input<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Input")
            .field(&std::mem::discriminant(self))
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SendSeq(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendKind {
    AssignNumber,
    Atw,
    CameraRate,
    SyncClock,
    WifiCountry,
    Fw2,
    StartHost,
    StartClient,
    DisableAutoSleep,
    ShareWifi,
    WifiHandover,
    QueryHostWifi,
    Fw1,
    Pairing(PairingSend),
    Setup(SetupIntent),
    Power(PowerSend),
    Wake(WakeSend),
}

impl SendKind {
    pub const fn id(self) -> CommandId {
        match self {
            Self::AssignNumber => CommandId::Tc05,
            Self::Atw => CommandId::Tc08,
            Self::CameraRate => CommandId::Tc07,
            Self::SyncClock => CommandId::Tc06,
            Self::WifiCountry => CommandId::Tc11,
            Self::Fw2 | Self::Fw1 => CommandId::Tc09,
            Self::StartHost | Self::StartClient => CommandId::Tc02,
            Self::DisableAutoSleep => CommandId::Tc10,
            Self::ShareWifi => CommandId::Tc12,
            Self::WifiHandover => CommandId::Tc14,
            Self::QueryHostWifi => CommandId::Tc22,
            Self::Pairing(send) => send.id,
            Self::Setup(intent) => intent.id(),
            Self::Power(send) => send.id(),
            Self::Wake(send) => send.id(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendReason {
    Initialize,
    HostSelected,
    HostChanged,
    HostRestarted,
    HostWifiQuery,
    ClientRelinked,
    WifiRequested,
    WifiHandover,
    RoleRevalidated,
    StandbyRestart,
    UserPairing,
    UserPower,
    Setup,
    StartupWake,
    ReconnectWake,
    DepartureWake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Send {
    pub seq: SendSeq,
    pub kind: SendKind,
    pub reason: SendReason,
    pub target: Target,
    pub valid: Validity,
    pub at_ms: u64,
}

impl From<WakeSend> for Send {
    fn from(intent: WakeSend) -> Self {
        Self {
            seq: intent.seq(),
            kind: SendKind::Wake(intent),
            reason: if intent.departure().is_some() {
                SendReason::DepartureWake
            } else if intent.is_rewake() {
                SendReason::ReconnectWake
            } else {
                SendReason::StartupWake
            },
            target: Target {
                slot: intent.departure().map_or(Slot::FIRST, |(slot, _)| slot),
                label: openut_dongle::record::TrackerLabel('?'),
            },
            valid: if let Some((_, conn)) = intent.departure() {
                Validity::DepartureSlot { conn }
            } else if intent.id() == CommandId::Dc04w {
                Validity::Dongle
            } else {
                Validity::VacantSlots(intent.selected())
            },
            at_ms: intent.at_ms(),
        }
    }
}

impl Send {
    pub const fn id(self) -> CommandId {
        self.kind.id()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendOutcome {
    Sent,
    Failed,
    Dropped(DropReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogKind {
    Attached,
    AttachedWifiRequested,
    IdentifyCompleted {
        reason: IdentifyCompletion,
        elapsed_ms: u64,
    },
    IdentifyStalled {
        field_count: u64,
        since_last_field_ms: Option<u64>,
    },
    HostWifiUnavailable,
    HostRestarted,
    HostQueryStarted,
    HostQueryAnswered {
        elapsed_ms: u64,
    },
    HostQueryTimedOut,
    HostQueryUnavailable {
        reason: HostQueryUnavailable,
    },
    ClientRelinked {
        attempt: u8,
    },
    ClientWifiFailed,
    ClientWifiDisconnected,
    ClientWifiRequestPending,
    Standby,
    TrackerStatus {
        own: bool,
        code: TrackerStatusCode,
    },
    Departing,
    DepartureTimedOut,
    DepartureTimedOutWake {
        outcome: Option<SendOutcome>,
    },
    DepartureEnded,
    ClientWifiHandover,
    ClientWifiHandoverTimedOut,
    StandbyRestarted {
        host: bool,
        attempt: u8,
    },
    StandbyRestartResult {
        end: StandbyRestartEnd,
        elapsed_ms: u64,
        longest_pause_ms: u64,
        /// The first state after that pause, unless no pose followed it.
        status_after_pause: Option<PoseStatus>,
        lost_notice: bool,
    },
    SendFailed,
}

/// Why the observation of a tracker after repeated start commands ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StandbyRestartEnd {
    Recovered,
    Standby,
    Disconnected,
    /// Still connected when standby should have followed without an effect.
    Connected,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentifyCompletion {
    EndMarker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostQueryUnavailable {
    Disabled,
    Unavailable,
    SendFailed,
}

/// Only researched status values may enter diagnostics; other values are discarded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackerStatusCode {
    Lost,
    Recovered,
    Standby,
    Unknown,
}

impl TrackerStatusCode {
    pub const fn from_raw(code: u16) -> Self {
        match code {
            0 => Self::Lost,
            8 => Self::Recovered,
            11 => Self::Standby,
            _ => Self::Unknown,
        }
    }

    pub const fn diagnostic(self) -> &'static str {
        match self {
            Self::Lost => "0",
            Self::Recovered => "8",
            Self::Standby => "11",
            Self::Unknown => "不明",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeLog {
    pub at_ms: u64,
    pub target: Option<Target>,
    pub kind: LogKind,
}

impl fmt::Display for RuntimeLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self.kind {
            LogKind::Attached => {
                "起動前から接続されていたトラッカーを引き継ぎました。命令は送りません"
            }
            LogKind::AttachedWifiRequested => {
                "引き継いだトラッカーの要求で、Wi-Fi 情報を待つ状態に移りました"
            }
            LogKind::IdentifyCompleted { .. } => "トラッカーの名乗りを確認しました",
            LogKind::IdentifyStalled { .. } => {
                "トラッカーの名乗りが届きません。準備が終わるのを待っています"
            }
            LogKind::HostWifiUnavailable => "ホストの Wi-Fi 情報が届きませんでした",
            LogKind::HostRestarted => "ホストの開始をやり直します",
            LogKind::HostQueryStarted => "ホストに Wi-Fi 情報を問い合わせます",
            LogKind::HostQueryAnswered { .. } => "ホストへの問い合わせで Wi-Fi 情報を受信しました",
            LogKind::HostQueryTimedOut => "ホストへの Wi-Fi 情報の問い合わせがタイムアウトしました",
            LogKind::HostQueryUnavailable { .. } => "ホストへの Wi-Fi 情報の問い合わせを使えません",
            LogKind::ClientRelinked { .. } => "クライアントの開始をやり直します",
            LogKind::ClientWifiFailed => "クライアントが Wi-Fi につながりませんでした",
            LogKind::ClientWifiDisconnected => "Wi-Fi の接続失敗の知らせを受けました",
            LogKind::ClientWifiRequestPending => "ホストの Wi-Fi 情報を待っています",
            LogKind::Standby => "長いあいだ位置を見失ったため、トラッカーがスタンバイに入ります",
            LogKind::TrackerStatus { .. } => "トラッカーの状態の通知を受信しました",
            LogKind::Departing => "電源を切る知らせを受けたため、この接続への命令を止めました",
            LogKind::DepartureTimedOut => "電源を切る知らせのあと、切れた知らせが届きません",
            LogKind::DepartureTimedOutWake { .. } => {
                "電源を切る知らせのあと、切れた知らせが届きません"
            }
            LogKind::DepartureEnded => "電源を切る知らせを受けた接続が終わりました",
            LogKind::ClientWifiHandover => "新しいホストの Wi-Fi 情報を渡します",
            LogKind::ClientWifiHandoverTimedOut => "新しいホストの Wi-Fi につながりません",
            LogKind::StandbyRestarted { .. } => {
                "トラッキングの喪失が続いているため、開始の命令を送り直します"
            }
            LogKind::StandbyRestartResult { .. } => "開始の命令を送り直した結果です",
            LogKind::SendFailed => "命令を送れませんでした",
        };
        write!(f, "{} ms", self.at_ms)?;
        if let Some(target) = self.target {
            if matches!(
                self.kind,
                LogKind::AttachedWifiRequested | LogKind::IdentifyStalled { .. }
            ) {
                write!(f, " 枠 {}", target.slot.number())?;
            } else {
                write!(f, " 枠 {}（{}）", target.slot.number(), target.label.0)?;
            }
        }
        write!(f, " {message}")?;
        if let LogKind::DepartureTimedOutWake { outcome } = self.kind {
            let result = match outcome {
                Some(SendOutcome::Sent) => "送信済み",
                Some(SendOutcome::Failed) => "送信失敗",
                Some(SendOutcome::Dropped(_)) => "送信前に取り消し",
                None => "結果未確認",
            };
            write!(f, "（DC-03p: {result}）")?;
        }
        if let LogKind::ClientRelinked { attempt } = self.kind {
            write!(f, "（{attempt} 回目）")?;
        }
        if let LogKind::IdentifyCompleted { reason, elapsed_ms } = self.kind {
            let reason = match reason {
                IdentifyCompletion::EndMarker => "NAZZ",
            };
            write!(f, "（理由: {reason}、接続から {elapsed_ms} ms）")?;
        }
        if let LogKind::IdentifyStalled {
            field_count,
            since_last_field_ms,
        } = self.kind
        {
            write!(f, "（名乗りの項目: {field_count} 件、")?;
            if let Some(elapsed_ms) = since_last_field_ms {
                write!(f, "最後の項目から {elapsed_ms} ms）")?;
            } else {
                write!(f, "最後の項目なし）")?;
            }
        }
        if let LogKind::HostQueryAnswered { elapsed_ms } = self.kind {
            write!(f, "（問い合わせから {elapsed_ms} ms）")?;
        }
        if let LogKind::HostQueryUnavailable { reason } = self.kind {
            let reason = match reason {
                HostQueryUnavailable::Disabled => "設定で無効",
                HostQueryUnavailable::Unavailable => "機能または送信を利用できない",
                HostQueryUnavailable::SendFailed => "送信できない",
            };
            write!(f, "（理由: {reason}）")?;
        }
        if let LogKind::TrackerStatus { own, code } = self.kind {
            let subject = if own {
                "自身"
            } else {
                "ほかのトラッカー"
            };
            write!(f, "（p83、対象: {subject}、状態: {}）", code.diagnostic())?;
        }
        if let LogKind::StandbyRestarted { host, attempt } = self.kind {
            let role = if host {
                "ホスト"
            } else {
                "クライアント"
            };
            write!(f, "（{role}、{attempt} 回目）")?;
        }
        if let LogKind::StandbyRestartResult {
            end,
            elapsed_ms,
            longest_pause_ms,
            status_after_pause,
            lost_notice,
        } = self.kind
        {
            let presence = |present| if present { "あり" } else { "なし" };
            write!(
                f,
                "（{}、送信から {:.1} 秒、姿勢の最長の途切れ {:.2} 秒、",
                end.diagnostic(),
                elapsed_ms as f64 / 1_000.0,
                longest_pause_ms as f64 / 1_000.0,
            )?;
            match status_after_pause {
                Some(status) => write!(f, "途切れた直後の状態 {}、", raw_status(status))?,
                None => write!(f, "途切れたあとの姿勢なし、")?,
            }
            write!(
                f,
                "自身の p83:0:0 {}、p83:0:11 {}）",
                presence(lost_notice),
                presence(end == StandbyRestartEnd::Standby),
            )?;
        }
        Ok(())
    }
}

impl StandbyRestartEnd {
    const fn diagnostic(self) -> &'static str {
        match self {
            Self::Recovered => "トラッキングに復帰",
            Self::Standby => "スタンバイに移行",
            Self::Disconnected => "切断",
            Self::Connected => "スタンバイに入らず接続を継続",
            Self::Shutdown => "OpenUT の終了",
        }
    }
}

/// The dongle's number of a tracking state.
const fn raw_status(status: PoseStatus) -> i64 {
    match status {
        PoseStatus::Ok => 2,
        PoseStatus::Lost => 3,
        PoseStatus::RecentlyLost => 4,
        PoseStatus::Other(value) => value,
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum Output {
    Send(Send),
    Event(Event),
    Log(RuntimeLog),
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Send(send) => f.debug_tuple("Send").field(send).finish(),
            // SerialKnown carries the full serial for the state engine. The debug path
            // never prints event fields, including those of other event variants.
            Self::Event(event) => f
                .debug_tuple("Event")
                .field(&std::mem::discriminant(event))
                .finish(),
            Self::Log(row) => f.debug_tuple("Log").field(row).finish(),
        }
    }
}
